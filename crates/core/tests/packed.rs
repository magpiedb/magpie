//! The packed postings and positions files (stage 2 of the disk plan; `src/packed.rs`, D-s2-1 to D-s2-9, schema 14).
//!
//! Every `.idx` and `.pos` file of a store is read here by a reader of this file, written from the layout in
//! `crates/core/docs/agent-storage.md` ("Packed index files"), not by the store's code: the head, the table, the
//! tail and their checksums, every block unpacked and checked, and then the logical bytes must be a whole Tantivy
//! file (its own footer and checksum). The store must give the same answers as the data says, through every way to
//! open it, after merges and after a replay of the write log. Damage is an error, never another answer and never a
//! panic. A store of schema 13 (plain files: `main` since D282) is refused by the door and not changed.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::{Durability, Filter, Options, Result, Span, Store, Text};
use tantivy::directory::MmapDirectory;

mod folder;
use folder::{changes, copy_dir, files};

/// A new folder with a name no other run has (made at once; a name that exists fails the test).
fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("magpie-packed-{tag}-{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
    std::fs::create_dir(&d).unwrap();
    d
}

fn opts() -> Options {
    // A read-only open waits up to this long for both indexes at one commit, and tries again on an error of a
    // file (Follow::open): a damaged file needs no 10 s here.
    magpiedb::testing::READ_WAIT_MS.store(300, Relaxed);
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

const T0: i64 = 1_764_000_000_000;

/// A made-up word of 4 letters for each number (no digit: the tokenizer cuts letters from digits).
fn word(k: usize) -> String {
    let l = b"bcdfghjklmnpqrstvwxz";
    [k % 20, k / 20 % 20, k / 400 % 20, 3].iter().map(|&i| l[i] as char).collect::<String>() + "a"
}

/// The words of span `i`: 30 to 60 of 600 words, some much more often than others.
fn words_of(i: usize) -> Vec<usize> {
    let mut x = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let n = 30 + (i % 31);
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let r = (x % 1000) as usize;
            if r < 300 { r % 20 } else { r % 600 }
        })
        .collect()
}

fn span_of(i: usize) -> Span {
    let mut s = Span::new(format!("t{}", i / 7), format!("s{i}"), "model_generation", T0 + (i as i64) * 1000);
    s.input = words_of(i).iter().map(|&k| word(k)).collect::<Vec<_>>().join(" ");
    s.output = format!("{} {}", word(600 + i % 50), word(700));
    s.ended_at = Some(s.started_at + 10);
    s
}

const SPANS: usize = 6000;

/// Writes `SPANS` spans in 12 commits (in time order, so the merge rule merges them).
fn fill(st: &Store) -> Result<()> {
    for c in 0..12 {
        st.write((c * SPANS / 12..(c + 1) * SPANS / 12).map(span_of).collect::<Vec<_>>())?;
        st.commit()?;
    }
    Ok(())
}

/// The partner of word `k` in a query of two words: the count of spans with both depends on WHICH spans each list
/// holds, not only on how many (a count of one word is the number in the word list, and reads no list).
fn partner(k: usize) -> usize {
    (k * 13 + 5) % 600
}

/// What the data says: (query, spans that match), for the words alone, the words with their partner, and phrases.
fn truth(n: usize) -> (Vec<(String, u64)>, Vec<(String, u64)>) {
    let mut words = vec![0u64; 600];
    let mut both = vec![0u64; 600];
    let mut pairs = std::collections::BTreeMap::new();
    for i in 0..n {
        let w = words_of(i);
        let mut seen = vec![false; 600];
        for &k in &w {
            seen[k] = true;
        }
        for (k, s) in seen.iter().enumerate() {
            words[k] += u64::from(*s);
            both[k] += u64::from(*s && seen[partner(k)]);
        }
        let mut ps = std::collections::BTreeSet::new();
        for p in w.windows(2) {
            ps.insert((p[0], p[1]));
        }
        for p in ps {
            *pairs.entry(p).or_insert(0u64) += 1;
        }
    }
    // Every word, alone and with its partner: every postings list of the input field is read.
    let words = (0..600).map(|k| (word(k), words[k])).chain((0..600).filter(|&k| partner(k) != k).map(|k| (format!("{} {}", word(k), word(partner(k))), both[k]))).collect();
    let phrases = [(0, 1), (3, 3), (19, 7), (5, 250), (300, 2)]
        .iter()
        .map(|&(a, b)| (format!("{} {}", word(a), word(b)), pairs.get(&(a, b)).copied().unwrap_or(0)))
        .collect();
    (words, phrases)
}

/// The answers of the store to the queries of `truth`, as (query, count).
fn answers(st: &Store, n: usize) -> Result<Vec<(String, u64)>> {
    let (words, phrases) = truth(n);
    let mut out = Vec::new();
    for (w, _) in &words {
        out.push((w.clone(), st.count(&Filter { text: Some(Text::words(w.clone())), ..Default::default() })?));
    }
    for (p, _) in &phrases {
        out.push((p.clone(), st.count(&Filter { text: Some(Text::phrase(p.clone())), ..Default::default() })?));
    }
    Ok(out)
}

fn want(n: usize) -> Vec<(String, u64)> {
    let (w, p) = truth(n);
    w.into_iter().chain(p).collect()
}

// ------------------------------------------------------------------------------------------------- the reader

/// One packed file, read by the layout: (logical bytes, raw blocks, zstd blocks). An error says what is wrong.
fn unpack(b: &[u8]) -> std::result::Result<(Vec<u8>, usize, usize), String> {
    let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let n = b.len();
    if n < 16 + 52 {
        return Err(format!("{n} bytes"));
    }
    if &b[..8] != b"MAGPIEPK" || u32_at(8) != 1 {
        return Err("head".into());
    }
    let bsize = u32_at(12) as usize;
    let t = n - 52;
    if &b[t + 44..] != b"MAGPIEPE" || crc32fast::hash(&b[t..t + 40]) != u32_at(t + 40) || u32_at(t + 36) != 1 || u32_at(t + 28) as usize != bsize {
        return Err("tail".into());
    }
    let (logical, blocks, data) = (u64_at(t) as usize, u64_at(t + 8) as usize, u64_at(t + 16) as usize);
    if blocks != logical.div_ceil(bsize) || 16 + data + 12 * blocks + 52 != n {
        return Err("lengths".into());
    }
    let table = &b[16 + data..16 + data + 12 * blocks];
    if crc32fast::hash(table) != u32_at(t + 24) {
        return Err("table checksum".into());
    }
    let (mut out, mut raw, mut zstd, mut off) = (Vec::with_capacity(logical), 0, 0, 16);
    for i in 0..blocks {
        let e = &table[i * 12..i * 12 + 12];
        let (kind, stored, crc) = (u32::from_le_bytes(e[..4].try_into().unwrap()), u32::from_le_bytes(e[4..8].try_into().unwrap()) as usize, u32::from_le_bytes(e[8..].try_into().unwrap()));
        let len = bsize.min(logical - i * bsize);
        let chunk = &b[off..off + stored];
        let block = match kind {
            0 if stored == len => {
                raw += 1;
                chunk.to_vec()
            }
            1 if stored < len => {
                zstd += 1;
                zstd::bulk::decompress(chunk, len).map_err(|e| format!("block {i}: {e}"))?
            }
            _ => return Err(format!("block {i}: kind {kind}, {stored} of {len}")),
        };
        if block.len() != len || crc32fast::hash(&block) != crc {
            return Err(format!("block {i}: checksum"));
        }
        out.extend_from_slice(&block);
        off += stored;
    }
    if off != 16 + data {
        return Err("blocks".into());
    }
    // A whole Tantivy file: <body> <JSON footer with the CRC-32 of the body> <its length u32> <1337 u32>.
    let m = out.len();
    let flen = u32::from_le_bytes(out[m - 8..m - 4].try_into().unwrap()) as usize;
    if u32::from_le_bytes(out[m - 4..].try_into().unwrap()) != 1337 {
        return Err("no Tantivy footer in the logical bytes".into());
    }
    let footer: serde_json::Value = serde_json::from_slice(&out[m - 8 - flen..m - 8]).map_err(|e| format!("Tantivy footer: {e}"))?;
    if footer["crc"].as_u64() != Some(u64::from(crc32fast::hash(&out[..m - 8 - flen]))) {
        return Err("the Tantivy checksum of the logical bytes is wrong".into());
    }
    Ok((out, raw, zstd))
}

/// The `.idx` and `.pos` files of both indexes of a store folder.
fn packed_files(d: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for sub in [magpiedb::testing::live(&magpiedb::testing::live(&d)), magpiedb::testing::live(&d).join("traces")] {
        for e in std::fs::read_dir(magpiedb::testing::live(&sub)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "idx" || x == "pos") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Every `.idx` and `.pos` file of the folder is read by the layout. Returns (files, raw blocks, zstd blocks,
/// files of 3 blocks or more with a short last block, logical bytes, bytes on disk).
fn check_folder(d: &Path) -> (usize, usize, usize, usize, u64, u64) {
    let files = packed_files(d);
    assert!(!files.is_empty(), "{}: no postings file", d.display());
    let (mut raw, mut zstd, mut long, mut logical, mut stored) = (0, 0, 0, 0u64, 0u64);
    for f in &files {
        let b = std::fs::read(f).unwrap();
        let (bytes, r, z) = unpack(&b).unwrap_or_else(|e| panic!("{}: not a packed file of the layout: {e}", f.display()));
        (raw, zstd, logical, stored) = (raw + r, zstd + z, logical + bytes.len() as u64, stored + b.len() as u64);
        long += usize::from(r + z >= 3 && bytes.len() % (16 << 10) != 0);
    }
    (files.len(), raw, zstd, long, logical, stored)
}

// ------------------------------------------------------------------------------------------------- the tests

/// Every `.idx` and `.pos` file of a store, after merges, is in the layout, and its logical bytes are a whole
/// Tantivy file; the store gives the answers of the data through a writer, a read-only open and `open_on`.
#[test]
fn every_postings_file_is_packed_and_reads_back() -> Result<()> {
    let d = dir("files");
    let st = Store::open(&d, opts())?;
    fill(&st)?;
    st.write_scores(vec![magpiedb::Score::new("t1", "quality", 0.5, T0)])?;
    st.commit()?;
    assert_eq!(answers(&st, SPANS)?, want(SPANS), "the writer");
    // The merges run next to the commits: on a fast disk the first one can still run after the last commit. The readers
    // of the store follow a merge at a commit only, and a commit with nothing new is none: so a score each time.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while st.segment_count() >= 12 && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(50));
        st.write_scores(vec![magpiedb::Score::new("t1", "quality", 0.5, T0)])?;
        st.commit()?;
    }
    let segments = st.segment_count();
    // The merges of the merge rule ran on Tantivy's merge threads, which keep no block in the cache (packed.rs
    // `on_merge_thread`): a Tantivy that names its merge threads otherwise fails here.
    let c = magpiedb::testing::packed_counts(&st);
    assert!(c.merge_reads > 0, "no read on a merge thread after merges: {c:?}");
    st.close()?;
    assert!(segments < 12, "{segments} segments after 12 commits: no merge ran, so the test says nothing about a merge");
    let (n, raw, zstd, long, logical, stored) = check_folder(&d);
    assert!(raw > 0 && zstd > 0, "the test needs raw and zstd blocks: {raw} raw, {zstd} zstd in {n} files");
    assert!(long > 0, "the test needs a file of 3 blocks or more with a short last block");
    assert!(stored < logical, "{stored} bytes on disk for {logical} logical bytes");
    let ro = Store::open(&d, Options { read_only: true, ..opts() })?;
    assert_eq!(answers(&ro, SPANS)?, want(SPANS), "a read-only open");
    drop(ro);
    let folder = |p: PathBuf| MmapDirectory::open(p).unwrap();
    let on = Store::open_on(folder(magpiedb::testing::live(&d)), folder(magpiedb::testing::live(&d).join("traces")))?;
    assert_eq!(answers(&on, SPANS)?, want(SPANS), "open_on");
    // `disk_bytes` of `open_on` counts the files of its commit by their length on disk: at most the bytes of every
    // segment file and both `meta.json` in the folders (a packed file counted by its logical length is more).
    let on_disk: u64 = [magpiedb::testing::live(&magpiedb::testing::live(&d)), magpiedb::testing::live(&d).join("traces")]
        .iter()
        .flat_map(|sub| std::fs::read_dir(magpiedb::testing::live(&sub)).unwrap().map(|e| e.unwrap()))
        .filter(|e| e.file_type().unwrap().is_file())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.split('.').next().unwrap();
            name == "meta.json" || (stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .map(|e| e.metadata().unwrap().len())
        .sum();
    assert!(on.disk_bytes()? <= on_disk, "disk_bytes of open_on {} > {on_disk} bytes on disk: it counts logical bytes ({logical} logical, {stored} stored)", on.disk_bytes()?);
    drop(on);
    let st = Store::open(&d, opts())?;
    assert_eq!(answers(&st, SPANS)?, want(SPANS), "a writer again");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A crash: the spans that are only in the write log are applied again at the next open, and the segment of that
/// commit is packed too.
#[test]
fn a_replay_writes_packed_files() -> Result<()> {
    let d = dir("replay");
    let st = Store::open(&d, opts())?;
    fill(&st)?;
    let extra: Vec<Span> = (SPANS..SPANS + 600).map(span_of).collect();
    st.write(extra)?;
    let before = packed_files(&d);
    let copy = dir("replay-copy");
    std::fs::remove_dir(&copy)?;
    copy_dir(&d, &copy); // the folder as a crash leaves it: the last write in the log, in no commit
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    let st = Store::open(&copy, opts())?;
    assert_eq!(answers(&st, SPANS + 600)?, want(SPANS + 600), "after the replay");
    st.close()?;
    let after = packed_files(&copy);
    let names = |v: &[PathBuf]| v.iter().map(|p| p.file_name().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
    assert!(names(&after).difference(&names(&before)).count() > 0, "the replay made no new segment");
    check_folder(&copy);
    std::fs::remove_dir_all(&copy)?;
    Ok(())
}

/// A merge by a tool of this repo (the bench's `merge_to_one`) through `internals::open_index`, under the writer
/// lock: the merged segment is packed, and the store opens with one span segment and the same answers.
#[test]
fn a_merge_through_open_index_writes_packed_files() -> Result<()> {
    let d = dir("tool-merge");
    let st = Store::open(&d, opts())?;
    fill(&st)?;
    st.close()?;
    {
        let _lock = magpiedb::internals::writer_lock(&d)?;
        for path in [d.clone(), d.join("traces")] {
            let index = magpiedb::internals::open_index(&path)?;
            let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 64 << 20)?;
            w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
            let ids = index.searchable_segment_ids()?;
            assert!(path != d || ids.len() > 1, "one span segment before the merge: the test says nothing");
            if ids.len() > 1 {
                w.merge(&ids).wait()?;
            }
            w.wait_merging_threads()?;
        }
    }
    check_folder(&d);
    let st = Store::open(&d, opts())?;
    assert_eq!(st.segment_count(), 1);
    assert_eq!(answers(&st, SPANS)?, want(SPANS));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// One bit of a packed file changed, at places all over it: an open or a query is an error that names a file, or
/// the answer of the data (a block that no query reads). Never another answer, never a panic. At least one of the
/// damages is seen by the queries.
#[test]
fn damage_is_an_error_never_another_answer() -> Result<()> {
    let d = dir("damage");
    let st = Store::open(&d, opts())?;
    fill(&st)?;
    st.close()?;
    let good = files(&d);
    let target = packed_files(&d).into_iter().filter(|p| p.extension().unwrap() == "idx" && !p.starts_with(magpiedb::testing::live(&d).join("traces"))).max_by_key(|p| std::fs::metadata(p).unwrap().len()).unwrap();
    let len = std::fs::metadata(&target).unwrap().len() as usize;
    let truth = want(SPANS);
    let mut seen = 0;
    let mut problems = vec![];
    for share in [0.0, 0.05, 0.2, 0.35, 0.5, 0.65, 0.8, 0.95, 1.0] {
        let at = ((len - 1) as f64 * share) as usize;
        let copy = dir("damage-case");
        std::fs::remove_dir(&copy)?;
        copy_dir(&d, &copy);
        let f = copy.join(target.strip_prefix(&d).unwrap());
        let mut b = std::fs::read(&f)?;
        b[at] ^= 0x04;
        std::fs::write(&f, &b)?;
        for read_only in [true, false] {
            let r = std::panic::catch_unwind(AssertUnwindSafe(|| -> Result<Vec<(String, u64)>> {
                let st = Store::open(&copy, Options { read_only, ..opts() })?;
                let a = answers(&st, SPANS);
                if !read_only {
                    let _ = st.close();
                }
                a
            }));
            match r {
                Err(_) => problems.push(format!("byte {at} of {len}, read_only {read_only}: a panic")),
                Ok(Ok(a)) if a != truth => problems.push(format!("byte {at} of {len}, read_only {read_only}: another answer")),
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    seen += 1;
                    if !e.to_string().contains(".idx") {
                        problems.push(format!("byte {at}: the error does not name the file: {e}"));
                    }
                }
            }
        }
        std::fs::remove_dir_all(&copy)?;
    }
    // A file cut by one byte.
    let copy = dir("damage-cut");
    std::fs::remove_dir(&copy)?;
    copy_dir(&d, &copy);
    let f = copy.join(target.strip_prefix(&d).unwrap());
    let b = std::fs::read(&f)?;
    std::fs::write(&f, &b[..b.len() - 1])?;
    match std::panic::catch_unwind(AssertUnwindSafe(|| Store::open(&copy, Options { read_only: true, ..opts() }).and_then(|st| answers(&st, SPANS)))) {
        Err(_) => problems.push("cut: a panic".into()),
        Ok(Ok(_)) => problems.push("cut: no error".into()),
        Ok(Err(_)) => seen += 1,
    }
    std::fs::remove_dir_all(&copy)?;
    assert_eq!(files(&d), good, "the test changed the store it copies");
    std::fs::remove_dir_all(&d)?;
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(seen >= 6, "only {seen} damages were seen as errors");
    Ok(())
}

/// The `.idx` and `.pos` files of a folder, unpacked to the bytes Tantivy wrote: what a build before schema 14
/// writes.
fn unpack_folder(d: &Path) {
    for f in packed_files(d) {
        let (bytes, _, _) = unpack(&std::fs::read(&f).unwrap()).unwrap();
        std::fs::write(&f, bytes).unwrap();
    }
}

/// A store as the build of schema 13 leaves it (the same schema, plain `.idx` and `.pos` files, 13 in its record and
/// in both payloads): every way to open it refuses it with both numbers, and not one byte of the folder changes.
/// And a store whose record and payloads say 14 but whose files are plain: refused with an error that names a file.
#[test]
fn a_store_of_schema_13_is_refused_and_not_changed() -> Result<()> {
    let d = dir("v13");
    let st = Store::open(&d, opts())?;
    st.write((0..300).map(span_of).collect::<Vec<_>>())?;
    st.commit()?;
    st.close()?;
    unpack_folder(&d);
    // Plain files and the number 14: the door lets it in, and the packed reader refuses the files.
    let plain = dir("plain");
    std::fs::remove_dir(&plain)?;
    copy_dir(&d, &plain);
    for read_only in [true, false] {
        let r = Store::open(&plain, Options { read_only, ..opts() }).and_then(|st| answers(&st, 300));
        let e = r.err().unwrap_or_else(|| panic!("a store with plain postings files opened and answered (read_only {read_only})"));
        assert!(e.to_string().contains("packed index file") && (e.to_string().contains(".idx") || e.to_string().contains(".pos")), "{e}");
    }
    std::fs::remove_dir_all(&plain)?;
    // Schema 13.
    let to13 = |p: &Path| {
        let s = std::fs::read_to_string(p).unwrap();
        let this = magpiedb::internals::SCHEMA_VERSION;
        let t = s.replace(&format!(r#""compat":{this}"#), r#""compat":13"#).replace(&format!(r#"\"schema_version\":{this}"#), r#"\"schema_version\":13"#);
        assert_ne!(s, t, "{}: no {this} in it", p.display());
        std::fs::write(p, t).unwrap();
    };
    for p in [d.join("store.json"), magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")] {
        to13(&p);
    }
    let before = files(&d);
    let folder = |p: PathBuf| MmapDirectory::open(p).unwrap();
    // `internals::open_index` too: the way of the tools of this repo (a merge of the bench) into an index folder.
    let ways: [(&str, Box<dyn Fn() -> Result<()>>); 5] = [
        ("a writer", Box::new(|| Store::open(&d, opts()).map(drop))),
        ("a read-only open", Box::new(|| Store::open(&d, Options { read_only: true, ..opts() }).map(drop))),
        ("open_on", Box::new(|| Store::open_on(folder(magpiedb::testing::live(&d)), folder(magpiedb::testing::live(&d).join("traces"))).map(drop))),
        ("open_index of the store folder", Box::new(|| magpiedb::internals::open_index(&d).map(drop))),
        ("open_index of traces/", Box::new(|| magpiedb::internals::open_index(d.join("traces")).map(drop))),
    ];
    for (how, open) in ways {
        let e = open().err().unwrap_or_else(|| panic!("{how} opened a store of schema 13"));
        assert!(e.to_string().contains(&format!("format version 13, and this build of magpiedb reads format version {}", magpiedb::internals::SCHEMA_VERSION)), "{how}: {e}");
        assert_eq!(changes(&before, &files(&d)), Vec::<String>::new(), "{how} changed the folder");
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A crash between the two changes of the length at the end of a segment file (`dir.rs` `release_slack`, D-s2-10)
/// leaves a file one byte longer that no commit names. A read-only open never reads it (it opens the files that a
/// `meta.json` names), and the next writer open deletes it (`store::remove_unfinished`); the answers are the answers
/// of the data. Here every kind of segment file in that state, next to a store.
#[test]
fn a_file_left_one_byte_longer_by_a_crash_is_never_read_and_goes() -> Result<()> {
    let d = dir("one-byte-longer");
    let st = Store::open(&d, opts())?;
    st.write((0..300).map(span_of).collect::<Vec<_>>())?;
    st.commit()?;
    st.close()?;
    let mut stray = vec![];
    for e in std::fs::read_dir(magpiedb::testing::live(&d))? {
        let p = e?.path();
        let ext = p.extension().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
        if ["idx", "pos", "term", "fast", "store", "fieldnorm"].contains(&ext.as_str()) && !stray.iter().any(|s: &PathBuf| s.extension() == p.extension()) {
            let to = magpiedb::testing::live(&d).join(format!("{}.{ext}", "f".repeat(32)));
            let mut b = std::fs::read(&p)?;
            b.push(0);
            std::fs::write(&to, b)?;
            stray.push(to);
        }
    }
    assert_eq!(stray.len(), 6, "{stray:?}");
    let ro = Store::open(&d, Options { read_only: true, ..opts() })?;
    assert_eq!(answers(&ro, 300)?, want(300), "a read-only open");
    drop(ro);
    assert!(stray.iter().all(|p| p.exists()), "a read-only open changed the folder");
    let st = Store::open(&d, opts())?;
    assert_eq!(answers(&st, 300)?, want(300), "the writer");
    st.close()?;
    let left: Vec<_> = stray.iter().filter(|p| p.exists()).collect();
    assert!(left.is_empty(), "the writer open left {left:?}");
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The cache of unpacked blocks of a store holds at most its budget, and a query asked again unpacks nothing new.
#[test]
fn the_cache_of_a_store_keeps_its_budget() -> Result<()> {
    let d = dir("cache");
    let st = Store::open(&d, opts())?;
    fill(&st)?;
    st.close()?;
    let st = Store::open(&d, Options { read_only: true, ..opts() })?;
    assert_eq!(answers(&st, SPANS)?, want(SPANS));
    let first = magpiedb::testing::packed_counts(&st);
    assert!(first.unpacked > 0, "{first:?}");
    assert!(first.peak <= magpiedb::testing::PACKED_CACHE_BYTES as u64 && first.held <= first.peak, "{first:?}");
    assert_eq!(answers(&st, SPANS)?, want(SPANS));
    let again = magpiedb::testing::packed_counts(&st);
    assert_eq!(again.unpacked, first.unpacked, "the same queries again unpacked blocks: {again:?}");
    assert!(again.hits > first.hits, "{again:?}");
    drop(st);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
