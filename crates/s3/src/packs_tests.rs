//! The packs of a store in a bucket in memory (gate 9b; docs/agent-pack-bucket.md). They need the test format:
//!
//! `cargo test --release -p magpie-s3 --features magpiedb/test-next-format --target-dir target/test-feature-test-next-format`
//!
//! In a normal build only the test of the names says something; the others print NOT RUN,
//! and fail with `PACK_TESTS=require`. Texts are made up.
//! `PACK_S3_COUNTS=<file>`: where `a_question_reads_a_pack_with_the_same_requests_in_every_run` writes its counts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use magpiedb::{testing, Durability, Options, Span, Store};

use crate::testing::Faulty;
use crate::{packs, prepare, restore, sync, Ack, Bucket, Manifest, Reader, ReaderOptions, SyncError, SyncOptions, Uploader, WriterOptions};

include!("../../core/tests/pack_purge_support/scan.rs");

/// True: this build has no packs, and the test says so. With PACK_TESTS=require (the CI step with the test format) that is
/// a failure: a test that did not run must not pass there.
fn no_packs(test: &str) -> bool {
    if !testing::NEXT_FORMAT {
        assert!(std::env::var("PACK_TESTS").as_deref() != Ok("require"), "{test}: PACK_TESTS=require, and this build makes no packs (--features magpiedb/test-next-format)");
        println!("{test}: NOT RUN: this build makes no packs (--features magpiedb/test-next-format)");
    }
    !testing::NEXT_FORMAT
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("magpie-s3-packs-{}-{}-{nanos:x}", std::process::id(), N.fetch_add(1, Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Folder(d)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Made-up words, the same in every run.
fn words(seed: u64, n: usize) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            (x ^= x << 13, x ^= x >> 7, x ^= x << 17);
            format!("w{:x} ", x % 50_000)
        })
        .collect()
}

/// A run: each step sends its whole chat again. `planted`: a word in its first input, so in every later one too.
fn run(trace: &str, steps: usize, planted: Option<&str>) -> Vec<Span> {
    let seed = trace.bytes().fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
    let mut chat = format!("system {} {} ", planted.unwrap_or("nothing"), words(seed, 60));
    (0..steps)
        .map(|i| {
            let said = format!("answer {i} {}", words(seed + 1 + i as u64, 40));
            let mut s = Span::new(trace, format!("s{i}"), "agent_run", 1_700_000_000_000 + i as i64);
            (s.input, s.output) = (chat.clone(), said.clone());
            chat.push_str(&said);
            s
        })
        .collect()
}

/// A store with packs whose commits go to a bucket in memory, and its control: the same writes, no packs, no bucket.
struct Rig {
    s3: Arc<Faulty>,
    bucket: Arc<Bucket>,
    store: Option<Store>,
    up: Option<Uploader>,
    control: Store,
    traces: BTreeSet<String>,
    dir: Folder,
}

fn options() -> Options {
    // (Small frames for the packs that a purge makes again. Its thread never comes to a job of its own.)
    Options { durability: Durability::Os, commit_interval: None, ..Default::default() }.packs_for_a_test(Duration::from_secs(1 << 32), Duration::from_secs(1 << 20))
}

fn quick() -> WriterOptions {
    WriterOptions { take_over: true, linger: Duration::from_millis(5), upload_interval: Duration::from_millis(10), ..Default::default() }
}

impl Rig {
    fn new(opts: WriterOptions) -> Rig {
        let (s3, bucket) = Faulty::bucket();
        let dir = Folder::new();
        let (store, up) = prepare(&bucket, &dir.join("store"), opts).unwrap().open(options()).unwrap();
        let control = Store::open(&dir.join("control"), Options { durability: Durability::None, commit_interval: None, ..Default::default() }).unwrap();
        Rig { s3, bucket, store: Some(store), up: Some(up), control, traces: BTreeSet::new(), dir }
    }
    fn store(&self) -> &Store {
        self.store.as_ref().unwrap()
    }
    fn write(&mut self, spans: Vec<Span>) {
        self.traces.extend(spans.iter().map(|s| s.trace_id.clone()));
        self.store().write(spans.clone()).unwrap();
        self.control.write(spans).unwrap();
    }
    fn commit(&self) {
        self.store().commit().unwrap();
        self.control.commit().unwrap();
    }
    /// Writes these runs and packs them. Returns the packs of the store.
    fn pack(&mut self, traces: &[&str], steps: usize) -> Vec<(u64, u32, String, u64)> {
        for t in traces {
            self.write(run(t, steps, None));
        }
        self.pack_written(traces)
    }
    fn pack_written(&self, traces: &[&str]) -> Vec<(u64, u32, String, u64)> {
        self.commit();
        self.store().pack_for_a_test(&traces.iter().map(|t| t.to_string()).collect::<Vec<_>>()).unwrap()
    }
    fn delete(&mut self, trace: &str) {
        self.store().delete_trace(trace).unwrap();
        self.control.delete_trace(trace).unwrap();
        self.traces.remove(trace);
        self.commit();
    }
    fn purge(&self) {
        self.store().purge_deleted().unwrap();
    }
    fn uploaded(&self) -> Manifest {
        self.up.as_ref().unwrap().wait_uploaded(Duration::from_secs(60)).unwrap();
        self.bucket.newest().unwrap().unwrap().0
    }
    /// Every text of `st` is the text of the control.
    fn same(&self, st: &Store, when: &str) {
        same(st, &texts(&self.control), when);
    }
    /// The process of the writer is gone, with its folder.
    fn lose_the_disk(&mut self) {
        self.s3.refuse(|_| true);
        let _ = self.store.take().unwrap().close();
        let _ = self.up.take().unwrap().finish();
        self.s3.refuse(|_| false);
        std::fs::remove_dir_all(self.dir.join("store")).unwrap();
    }
    fn keys(&self) -> BTreeMap<String, u64> {
        self.bucket.list("").unwrap().into_iter().map(|o| (o.key, o.size)).collect()
    }
    /// Every object of the bucket as a file under a new folder.
    fn dump(&self, name: &str) -> PathBuf {
        let to = self.dir.join(name);
        for key in self.keys().keys() {
            // (An object that the cleanup deletes meanwhile is gone.)
            let Some(bytes) = self.s3.bytes(key) else { continue };
            let file = to.join(key);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        to
    }
}

/// Every span with both texts, by trace and span.
fn texts(st: &Store) -> BTreeMap<(String, String), (String, String)> {
    let all = st.find_traces(&magpiedb::TraceQuery { limit: 10_000, ..Default::default() }).unwrap();
    all.traces.iter().flat_map(|t| st.get_trace(&t.trace_id).unwrap()).map(|s| ((s.trace_id, s.span_id), (s.input, s.output))).collect()
}

fn same(st: &Store, want: &BTreeMap<(String, String), (String, String)>, when: &str) {
    let got = texts(st);
    assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "{when}: the spans");
    for (k, v) in want {
        assert!(!v.0.is_empty() && got[k] == *v, "{when}: the texts of {k:?} are not those of the control");
    }
}

fn pack_names(m: &Manifest) -> Vec<String> {
    m.files.keys().filter(|n| n.starts_with("packs/")).cloned().collect()
}

fn read_only(dir: &Path) -> Store {
    Store::open(dir, Options { read_only: true, ..Default::default() }).unwrap()
}

/// The files of `packs/` in the store folder `dir`.
fn in_folder(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir.join("packs")).map(|d| d.map(|e| format!("packs/{}", e.unwrap().file_name().to_string_lossy())).collect()).unwrap_or_default();
    out.sort();
    out
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < end, "waited 60 s for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const GOOD: [&str; 3] = ["packs/0-0-0123456789abcdef.pack", "packs/12-3-ffffffffffffffff.pack", "packs/18446744073709551615-4294967295-00000000000000aa.pack"];
const BAD: [&str; 31] = [
    "packs/../x",
    "packs/../meta.json",
    "packs/../0-0-0123456789abcdef.pack",
    "packs/./0-0-0123456789abcdef.pack",
    "packs//0-0-0123456789abcdef.pack",
    "packs/x/0-0-0123456789abcdef.pack",
    "packs/0-0-0123456789abcdef.pack/..",
    "packs/0-0-0123456789abcdef.pack/x",
    "packs\\0-0-0123456789abcdef.pack",
    "/packs/0-0-0123456789abcdef.pack",
    "../packs/0-0-0123456789abcdef.pack",
    "traces/packs/0-0-0123456789abcdef.pack",
    "packs/packs/0-0-0123456789abcdef.pack",
    "0-0-0123456789abcdef.pack",
    "packs/",
    "packs/.pack",
    "packs/0-0123456789abcdef.pack",
    "packs/0-0-0-0123456789abcdef.pack",
    "packs/00-0-0123456789abcdef.pack",
    "packs/+1-0-0123456789abcdef.pack",
    "packs/1-01-0123456789abcdef.pack",
    "packs/1-4294967296-0123456789abcdef.pack",
    "packs/18446744073709551616-0-0123456789abcdef.pack",
    "packs/0-0-0123456789ABCDEF.pack",
    "packs/0-0-0123456789abcde.pack",
    "packs/0-0-0123456789abcdef0.pack",
    "packs/0-0-0123456789abcdef.pack.source.tmp",
    "packs/0-0-0123456789abcdef.source.tmp",
    "packs/pack-0.tmp/part",
    "packs/pack-check-0.tmp",
    "packs/0-0-0123456789abcdef.pack\n",
];

/// Part 1: the names, asked of the one door (`Bucket::manifest`). A normal build has no packs and refuses each of them.
#[test]
fn a_manifest_names_a_pack_by_its_exact_form_alone() {
    let (_, bucket) = Faulty::bucket();
    let mut n = 0;
    let mut ask = |name: &str| {
        n += 1;
        let m = serde_json::json!({"format": crate::MANIFEST_FORMAT, "n": n, "writer_epoch": 1, "writer_id": "w", "made_at_ms": 1, "lease_ms": 1, "wal_seq": 7,
            "spans_meta": "{}", "traces_meta": "{}", "files": {name: {"key": "seg/w/x", "size": 1}}});
        assert!(bucket.put_manifest(&serde_json::from_value(m).unwrap()).unwrap());
        bucket.manifest(n).map_err(|e| e.to_string())
    };
    for name in GOOD {
        assert_eq!(ask(name).is_ok(), testing::NEXT_FORMAT, "{name:?}");
    }
    for name in BAD {
        let e = ask(name).err().unwrap_or_else(|| panic!("{name:?} was taken"));
        assert!(e.contains("that no store has") && e.contains("Nothing was downloaded"), "{name:?}: {e}");
    }
    ask("5f36c9703baa4212b2b3a58c989c7d04.idx").unwrap();
}

/// Parts 1 and 2: what goes up is what the commit names, and a new folder has every text.
#[test]
fn packs_go_up_and_come_down_and_files_in_work_do_not() {
    if no_packs("packs_go_up_and_come_down_and_files_in_work_do_not") {
        return;
    }
    for ack in [Ack::Disk, Ack::Bucket] {
        let mut r = Rig::new(WriterOptions { ack, ..quick() });
        r.pack(&["a", "b", "c"], 6);
        // What a job, a check and a round leave or hold there: none of it is of a commit.
        let work = r.dir.join("store/packs");
        for folder in ["pack-7.tmp", "pack-check-7.tmp"] {
            std::fs::create_dir(work.join(folder)).unwrap();
            std::fs::write(work.join(folder).join("part"), "text of a user").unwrap();
        }
        for file in ["9-0-00000000000000aa.pack", "9-0-00000000000000aa.pack.source.tmp", "0-7-00000000000000aa.pack"] {
            std::fs::write(work.join(file), "text of a user").unwrap();
        }
        r.pack(&["d", "e"], 6);
        r.write(run("live", 3, None));
        r.commit();
        let m = r.uploaded();
        let named: Vec<String> = testing::packs(r.store()).into_iter().map(|p| format!("packs/{}", p.2)).collect();
        assert_eq!((pack_names(&m), named.len()), (named.clone(), 2), "{ack:?}: the packs of the manifest and of the commit");
        for name in &named {
            let at = &m.files[name];
            assert_eq!(at.key, format!("seg/{}/{name}", m.writer_id));
            assert_eq!(r.s3.bytes(&at.key), std::fs::read(r.dir.join("store").join(name)).ok(), "{name}: other bytes in the bucket");
            assert!(at.end.is_some_and(|end| end > 0 && end < at.size), "{name}: {at:?}");
        }
        assert!(m.files.iter().all(|(n, at)| n.starts_with("packs/") || at.end.is_none()));
        let up: Vec<String> = r.keys().into_keys().filter(|k| k.contains("pack")).collect();
        assert_eq!(up, named.iter().map(|n| m.files[n].key.clone()).collect::<Vec<_>>(), "{ack:?}: a file that no commit names went up");
        // A write that no manifest has: with the log in the bucket it is there all the same.
        r.s3.refuse(|key| key.starts_with("manifest/"));
        if ack == Ack::Bucket {
            r.write(run("after", 2, None));
        }
        r.lose_the_disk();
        let to = r.dir.join("again");
        restore(&r.bucket, &to, &r.bucket.newest().unwrap().unwrap().0).unwrap();
        assert_eq!(in_folder(&to), named);
        let st = Store::open(&to, options()).unwrap();
        r.control.commit().unwrap();
        r.same(&st, &format!("{ack:?}: a restored folder"));
        assert!(testing::pack_rule(&st).unwrap().packed >= 30 && testing::pack_counts(&st)[2] >= 30, "the texts came from packs");
        // And a new writer on an empty folder goes on.
        st.close().unwrap();
        let (st, up) = prepare(&r.bucket, &r.dir.join("next"), WriterOptions { ack, ..quick() }).unwrap().open(options()).unwrap();
        r.same(&st, &format!("{ack:?}: the next writer"));
        st.write(run("f", 4, None)).unwrap();
        st.commit().unwrap();
        st.pack_for_a_test(&["f".into()]).unwrap();
        up.wait_uploaded(Duration::from_secs(60)).unwrap();
        let next = r.bucket.newest().unwrap().unwrap().0;
        assert_eq!(pack_names(&next).len(), 3);
        // The packs of the writer before stay under its key, and are not sent again.
        named.iter().for_each(|n| assert_eq!(next.files[n], m.files[n]));
    }
}

/// Part 3: the open of a pack is one request for its end, a frame is one for its blocks, and a question makes the same
/// requests in every run.
#[test]
fn a_question_reads_a_pack_with_the_same_requests_in_every_run() {
    if no_packs("a_question_reads_a_pack_with_the_same_requests_in_every_run") {
        return;
    }
    let mut r = Rig::new(quick());
    let names: Vec<String> = (0..60).map(|i| format!("t{i:02}")).collect();
    r.pack(&names[..40].iter().map(String::as_str).collect::<Vec<_>>(), 10);
    r.pack(&names[40..].iter().map(String::as_str).collect::<Vec<_>>(), 10);
    let m = r.uploaded();
    let packed = pack_names(&m);
    assert_eq!(packed.len(), 2);
    let mut out = Vec::new();
    for block_bytes in [1u64 << 10, 4 << 10, 256 << 10] {
        let opened = |run: usize| {
            let opts = ReaderOptions { block_bytes, cache_bytes: 1 << 30, refresh: None };
            let reader = Reader::open(&r.bucket, &r.dir.join(&format!("cache-{block_bytes}-{run}-{}", r.s3.take_gets().len())), opts).unwrap();
            let store = reader.store().unwrap();
            (reader, store)
        };
        let filter = |text: &str| -> magpiedb::Filter { serde_json::from_value(serde_json::json!({"text": {"words": text}})).unwrap() };
        type Ask<'a> = (&'a str, Box<dyn Fn(&Store) -> u64 + 'a>);
        let asks: [Ask; 4] = [
            ("the open of the store", Box::new(|_| 0)),
            ("one span by its ids", Box::new(|st| st.get_span("t05", "s3").unwrap().unwrap().input.len() as u64)),
            ("one trace", Box::new(|st| st.get_trace("t50").unwrap().len() as u64)),
            ("a count of a word", Box::new(move |st| st.count(&filter("answer")).unwrap())),
        ];
        for (i, (what, ask)) in asks.iter().enumerate() {
            let mut seen = Vec::new();
            for run in 0..3 {
                // Each run begins as a new process does: the searches of packs keep facts of a segment for the whole process
                // (gate 7), and a run that finds them makes fewer requests.
                magpiedb::testing::set_pack_memory(magpiedb::testing::PACK_MEMORY_LIMIT, magpiedb::testing::PACK_MEMORY_FLOOR);
                r.s3.take_gets();
                let (reader, store) = opened(i * 10 + run);
                let at_open = r.s3.take_gets();
                assert!(at_open.iter().all(|(k, _)| !k.ends_with(".pack")), "the open of a store reads a pack: {at_open:?}");
                let before = reader.counters().0;
                let answer = ask(&store);
                let gets = r.s3.take_gets();
                assert_eq!(gets.len() as u64, reader.counters().0 - before);
                same_answer(what, answer, ask(&r.control));
                // Warm: nothing is asked again.
                assert_eq!((ask(&store), r.s3.take_gets()), (answer, vec![]), "{what}: a warm question made a request");
                // Of each pack: the first request is the one for its end, and no byte comes twice.
                let mut kinds = BTreeMap::from([("ends", 0u64), ("frames and lists", 0), ("blocks of other files", 0)]);
                for name in &packed {
                    let at = &m.files[name];
                    let of: Vec<_> = gets.iter().filter(|(k, _)| *k == at.key).map(|g| g.1.clone()).collect();
                    let from = (at.size - at.end.unwrap()) / block_bytes * block_bytes;
                    if let Some(first) = of.first() {
                        assert_eq!(*first, from..at.size, "{what}, blocks of {block_bytes}: the open of a pack is one read of its end: {of:?}");
                        *kinds.get_mut("ends").unwrap() += 1;
                        *kinds.get_mut("frames and lists").unwrap() += of.len() as u64 - 1;
                    }
                    let mut blocks = BTreeSet::new();
                    of.iter().flat_map(|g| g.start / block_bytes..g.end.div_ceil(block_bytes)).for_each(|b| assert!(blocks.insert(b), "{what}: block {b} came twice: {of:?}"));
                }
                // Of the other files: the blocks. Since gate 7 the packs are asked on threads of their own, next to the live
                // part, and two threads that need one block of a column at the same moment both ask for it (finding 8 of the
                // review of gate 9b). So the count of those requests can be a few more in a run; what is read is the same.
                let others: BTreeSet<(&String, u64)> = gets.iter().filter(|(k, _)| !k.ends_with(".pack")).flat_map(|(k, g)| (g.start / block_bytes..g.end.div_ceil(block_bytes)).map(move |b| (k, b))).collect();
                *kinds.get_mut("blocks of other files").unwrap() = others.len() as u64;
                let bytes: u64 = gets.iter().filter(|(k, _)| k.ends_with(".pack")).map(|g| g.1.end - g.1.start).sum();
                seen.push((kinds, bytes));
            }
            assert!(seen.iter().all(|s| *s == seen[0]), "{what}, blocks of {block_bytes}: other requests in another run: {seen:?}");
            let (kinds, bytes) = &seen[0];
            // One span: the end of its pack, and its frame (which can lie in the blocks of the end).
            if i == 1 {
                assert!(kinds["ends"] == 1 && kinds["frames and lists"] <= 1, "{what}: {kinds:?}");
                assert!(block_bytes > 1 << 10 || kinds["frames and lists"] == 1, "{what}: {kinds:?}");
            }
            out.push(serde_json::json!({"question": what, "blockBytes": block_bytes, "runs": seen.len(), "requests": kinds, "bytesOfPacks": bytes}));
        }
    }
    let sizes: Vec<_> = packed.iter().map(|n| serde_json::json!({"bytes": m.files[n].size, "end": m.files[n].end})).collect();
    let out = serde_json::json!({"what": "requests of one question of a reader with an empty cache, a bucket in memory (crates/s3/src/packs_tests.rs)", "packs": sizes, "questions": out});
    println!("{out:#}");
    if let Some(file) = std::env::var_os("PACK_S3_COUNTS") {
        std::fs::write(file, format!("{out:#}\n")).unwrap();
    }
}

fn same_answer(what: &str, got: u64, want: u64) {
    assert_eq!(got, want, "{what}: the answer of the reader and of the control");
}

/// Part 4: an old generation stays for the wait of the cleanup, and a reader with the manifest before the purge reads from
/// it. After the wait no object of the bucket holds the planted text, and that reader moves on.
#[test]
fn the_cleanup_takes_an_old_generation_after_the_wait() {
    if no_packs("the_cleanup_takes_an_old_generation_after_the_wait") {
        return;
    }
    let shared = PLANTED[0];
    for ack in [Ack::Disk, Ack::Bucket] {
        let grace = Duration::from_secs(4);
        let mut r = Rig::new(WriterOptions { ack, lease: Duration::from_millis(600), gc_grace: grace, gc_interval: Duration::from_millis(100), ..quick() });
        r.write(run("gone", 6, Some(shared)));
        r.pack(&["a", "b"], 6);
        let packs = r.pack_written(&["gone", "a", "b"]);
        assert!(packs.len() == 2 && packs.iter().all(|p| p.1 == 0), "{packs:?}");
        let old = r.uploaded();
        let before = texts(&r.control);
        let reader = Reader::open(&r.bucket, &r.dir.join("cache"), ReaderOptions::default()).unwrap();
        let shown = reader.store().unwrap();
        // The look finds the text in the pack before the purge: a look that reads nothing would pass below.
        let (found_before, _) = found(&r.dump("before"), &[shared]);
        assert!(found_before.iter().any(|f| f.starts_with("a row of a pack") && f.contains("/packs/")), "{found_before:?}");

        // The pack is older than the wait when the purge comes: its age alone must not delete it.
        std::thread::sleep(grace);
        r.delete("gone");
        r.purge();
        let purged = Instant::now();
        let new = r.uploaded();
        let (was, is) = (pack_names(&old), pack_names(&new));
        let left: Vec<&String> = was.iter().filter(|n| !is.contains(n)).collect();
        assert!(!left.is_empty() && !is.is_empty(), "the purge made no pack again: {was:?}, {is:?}");
        // Within the wait: the old files are there, and the reader of the old manifest has every text of then.
        same(&shown, &before, "a reader with the manifest of before the purge");
        std::thread::sleep(Duration::from_secs(2)); // some runs of the cleanup
        let there = r.keys();
        if purged.elapsed() < grace {
            left.iter().for_each(|n| assert!(there.contains_key(&old.files[*n].key), "{n} went before the wait"));
        }
        assert_eq!(reader.not_found(), 0);
        // After it: every object of the old generation is gone, and the text with it.
        wait("the cleanup of the old generation", || left.iter().all(|n| !r.keys().contains_key(&old.files[*n].key)));
        assert!(purged.elapsed() >= grace, "the old generation went {:?} after the purge", purged.elapsed());
        wait("the cleanup of every object with the text", || {
            let to = r.dump(&format!("after-{}", purged.elapsed().as_millis()));
            let (left, looked) = found(&to, &[shared]);
            let _ = std::fs::remove_dir_all(to);
            assert!(looked.packs > 0 && looked.pack_rows > 0);
            left.is_empty()
        });
        let to = r.dir.join("clean");
        restore(&r.bucket, &to, &r.bucket.newest().unwrap().unwrap().0).unwrap();
        let (left, looked) = found(&to, &[shared]);
        assert!(left.is_empty() && looked.documents > 0, "{left:?}, {looked:?}");
        // A cold reader of the old manifest meets the missing file, takes the newest manifest and answers.
        assert_eq!(reader.query(&shown, |st| st.get_trace("gone")).unwrap().len(), if reader.not_found() == 0 { 6 } else { 0 });
        reader.refresh(&shown).unwrap();
        r.same(&shown, "the reader after a refresh");
        r.same(r.store(), "the writer");
    }
}

/// Part 4: a reader that never opened a pack of its manifest, when the pack is gone: one more try with the newest manifest.
#[test]
fn a_reader_whose_pack_is_gone_takes_the_newest_manifest() {
    if no_packs("a_reader_whose_pack_is_gone_takes_the_newest_manifest") {
        return;
    }
    let mut r = Rig::new(quick());
    r.pack(&["a", "b", "c"], 6);
    let old = r.uploaded();
    let reader = Reader::open(&r.bucket, &r.dir.join("cache"), ReaderOptions::default()).unwrap();
    let shown = reader.store().unwrap();
    r.delete("b");
    r.purge();
    r.uploaded();
    crate::testing::delete(&r.bucket, &old.files[&pack_names(&old)[0]].key).unwrap();
    let want = r.control.get_trace("a").unwrap();
    let got = reader.query(&shown, |st| st.get_trace("a")).unwrap();
    assert!(got.iter().zip(&want).all(|(a, b)| (&a.input, &a.output) == (&b.input, &b.output)) && got.len() == want.len());
    assert_eq!(reader.not_found(), 1);
    r.same(&shown, "after the retry");
}

/// The fifth integration: the old state of a folder has a list of packs that cannot be read (`CommitPoint::files` is an
/// error since the repairs of gate 9a). Nobody knows which files it uses, so none of them goes before the switch: with no
/// room for the new state the call is an error, and the folder is as it was.
#[test]
fn a_folder_whose_list_of_packs_cannot_be_read_loses_no_file_before_the_switch() {
    if no_packs("a_folder_whose_list_of_packs_cannot_be_read_loses_no_file_before_the_switch") {
        return;
    }
    let mut r = Rig::new(quick());
    r.pack(&["a", "b", "c"], 6);
    let old = r.uploaded();
    let to = r.dir.join("copy");
    restore(&r.bucket, &to, &old).unwrap();
    // The number and the place in the log stay readable: the door lets such a folder in.
    let meta = to.join("meta.json");
    let text = std::fs::read_to_string(&meta).unwrap();
    assert!(text.contains(".pack"));
    std::fs::write(&meta, text.replace(".pack", ".pakk")).unwrap();
    r.delete("b");
    r.pack(&["d"], 6);
    r.purge();
    let new = r.uploaded();
    let gone: Vec<&String> = old.files.keys().filter(|n| !new.files.contains_key(*n)).collect();
    assert!(gone.iter().any(|n| packs::is_name(n)) && gone.iter().any(|n| !packs::is_name(n)), "{gone:?}");
    // What an earlier call left half written still goes at once.
    std::fs::write(to.join("packs/x.restoring"), "half").unwrap();
    let no_room = SyncOptions { min_free_bytes: Some(1 << 60), ..Default::default() };
    let e = sync(&r.bucket, &to, &new, &no_room).unwrap_err();
    assert!(matches!(e.downcast_ref::<SyncError>(), Some(SyncError::NoRoom { .. })), "{e}");
    let lost: Vec<&&String> = gone.iter().filter(|n| !to.join(n).exists()).collect();
    assert!(lost.is_empty(), "files of the old state went before the switch: {lost:?}");
    assert!(!to.join("packs/x.restoring").exists());
    // With room: the new state, and the old files are gone.
    sync(&r.bucket, &to, &new, &SyncOptions::default()).unwrap();
    assert!(gone.iter().all(|n| !to.join(n).exists()));
    assert_eq!(in_folder(&to), pack_names(&new));
    r.same(&Store::open(&to, Options { read_only: true, ..Default::default() }).unwrap(), "after the switch");
}

/// F229 of main and the packs (gate 9b): a purge makes packs again. After it a reader that runs, and one that starts
/// again on the cache of an earlier one, hold no block of an object that the newest manifest does not name, and no
/// planted word. An open snapshot of before (an export) keeps the blocks of its files until it ends.
#[test]
fn a_reader_lets_go_of_the_blocks_of_a_pack_that_was_made_again() {
    if no_packs("a_reader_lets_go_of_the_blocks_of_a_pack_that_was_made_again") {
        return;
    }
    let shared = PLANTED[1];
    for block_bytes in [1u64 << 10, 256 << 10] {
        let mut r = Rig::new(quick());
        r.write(run("gone", 6, Some(shared)));
        r.write(run("a", 6, None));
        r.pack_written(&["gone", "a"]); // made again
        r.pack(&["b"], 6); // stays as it is
        r.pack(&["alone"], 6); // leaves as a whole
        let old = r.uploaded();
        let opts = || ReaderOptions { block_bytes, ..Default::default() };
        let caches = ["runs", "stopped"].map(|n| r.dir.join(n));
        let blocks = |cache: &Path| -> BTreeSet<String> {
            let names = std::fs::read_dir(cache).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned());
            names.filter(|n| n != crate::reader::CACHE_NOTE).map(|n| n.rsplit_once('@').unwrap().0.to_string()).collect()
        };
        let of = |m: &Manifest, only_packs: bool| -> BTreeSet<String> { m.files.iter().filter(|(n, _)| !only_packs || packs::is_name(n)).map(|(_, at)| at.key.trim_start_matches("seg/").replace('/', "_")).collect() };
        let open = |cache: &Path| {
            let reader = Reader::open(&r.bucket, cache, opts()).unwrap();
            let shown = reader.store().unwrap();
            for t in ["gone", "a", "b", "alone"] {
                assert_eq!(shown.get_trace(t).unwrap().len(), 6);
            }
            assert_eq!(shown.count(&serde_json::from_value(serde_json::json!({"text": {"words": shared}})).unwrap()).unwrap(), 6);
            (reader, shown)
        };
        let (reader, shown) = open(&caches[0]);
        drop(open(&caches[1])); // its blocks stay for its next start
        for c in &caches {
            assert!(of(&old, true).is_subset(&blocks(c)), "the cache holds no block of a pack before the purge: the test would say nothing");
        }
        // An export that a client still reads.
        let mut export = shown.export(&Default::default()).unwrap();
        let first = export.next().unwrap().unwrap();

        r.delete("gone");
        r.delete("alone");
        r.purge();
        let new = r.uploaded();
        let (was, is) = (of(&old, true), of(&new, true));
        assert_eq!((was.difference(&is).count(), is.difference(&was).count(), was.intersection(&is).count()), (2, 1, 1), "the purge: {was:?}, {is:?}");
        assert!(reader.refresh(&shown).unwrap());
        r.same(&shown, "the reader after the purge");
        let rest: String = export.map(|part| part.unwrap()).collect();
        assert!((first + &rest).contains(shared), "the export reads its own snapshot");
        r.same(&shown, "the reader after the export");
        let (again, shown_again) = {
            let reader = Reader::open(&r.bucket, &caches[1], opts()).unwrap();
            let left: Vec<String> = blocks(&caches[1]).difference(&of(&new, false)).cloned().collect();
            assert!(left.is_empty(), "blocks of {block_bytes}: a reader that starts again kept {left:?}");
            let shown = reader.store().unwrap();
            (reader, shown)
        };
        r.same(&shown_again, "the reader that started again");
        for (c, what) in caches.iter().zip(["a reader that runs", "a reader that started again"]) {
            let left: Vec<String> = blocks(c).difference(&of(&new, false)).cloned().collect();
            assert!(left.is_empty(), "blocks of {block_bytes}, {what}: the newest manifest does not name {left:?}");
            assert!(of(&new, true).is_subset(&blocks(c)), "{what}: no block of a pack that the manifest names");
        }
        assert_eq!((reader.not_found(), again.not_found()), (0, 0));
    }
}

/// Part 5: packs are made again while the uploader has the file of the generation before in work. No manifest ever names an
/// object that was not whole in the bucket before it.
#[test]
fn a_pack_made_again_during_an_upload_leaves_no_manifest_without_its_files() {
    if no_packs("a_pack_made_again_during_an_upload_leaves_no_manifest_without_its_files") {
        return;
    }
    let mut r = Rig::new(quick());
    r.uploaded();
    *r.s3.slow.lock().unwrap() = Some(".pack");
    for round in 0..6 {
        let names = ["x", "y", "z"].map(|n| format!("{n}{round}"));
        r.uploaded(); // nothing is in work
        r.s3.slow_begun.store(false, Relaxed);
        r.s3.held.store(true, Relaxed);
        let packs = r.pack(&names.each_ref().map(String::as_str), 5);
        let newest = packs.last().unwrap().2.clone();
        wait("the upload of the pack to begin", || r.s3.slow_begun.load(Relaxed));
        r.delete(&names[1]);
        r.purge();
        let gone = !r.dir.join("store/packs").join(&newest).exists();
        assert!(gone, "the purge left the generation before in the folder");
        assert!(!r.keys().keys().any(|k| k.ends_with(&newest)), "the file was not in work while its pack was made again");
        r.s3.held.store(false, Relaxed);
    }
    let last = r.uploaded();
    assert!(pack_names(&last).iter().any(|n| !n.contains("-0-")), "no pack was made again");
    // The PUTs in the order in which the service took them: the files of a manifest come before it.
    let mut there = BTreeSet::new();
    let mut manifests = 0;
    for (key, taken) in r.s3.take_puts() {
        // (The second create of the start check is refused on purpose.)
        assert!(taken || key.starts_with("probe/"), "{key}");
        if key.starts_with("manifest/") {
            let m: Manifest = serde_json::from_slice(&r.s3.bytes(&key).unwrap()).unwrap();
            m.files.values().for_each(|at| assert!(there.contains(&at.key), "{key} names {}, which was not in the bucket yet", at.key));
            // Its packs are those of its own commit, no more and no less.
            let mut named: Vec<String> = m.point().packs().unwrap().iter().map(|p| format!("packs/{}", p.2)).collect();
            named.sort();
            assert_eq!(pack_names(&m), named, "{key}");
            manifests += 1;
        }
        there.insert(key);
    }
    assert!(manifests >= 6, "{manifests}");
    let keys = r.keys();
    last.files.values().for_each(|at| assert_eq!(keys.get(&at.key), Some(&at.size)));
    // Every manifest that is there can be restored, and has whole packs.
    for (n, _) in r.bucket.manifests().unwrap() {
        let to = r.dir.join(&format!("of-{n}"));
        restore(&r.bucket, &to, &r.bucket.manifest(n).unwrap()).unwrap();
        testing::pack_rule(&read_only(&to)).unwrap();
    }
    let to = r.dir.join("last");
    restore(&r.bucket, &to, &last).unwrap();
    r.same(&read_only(&to), "a restore of the last manifest");
}

/// A folder that follows the bucket (`sync`): only what is missing comes, a damaged pack comes again, and what a stopped
/// pack job left in the folder goes, with its text.
#[test]
fn a_folder_with_packs_follows_the_bucket() {
    if no_packs("a_folder_with_packs_follows_the_bucket") {
        return;
    }
    let mut r = Rig::new(quick());
    r.pack(&["a", "b", "c"], 6);
    r.pack(&["d", "e"], 6);
    let first = r.uploaded();
    let old_texts = texts(&r.control);
    let dir = r.dir.join("copy");
    restore(&r.bucket, &dir, &first).unwrap();
    let opts = SyncOptions::default();
    // Nothing to do: every pack is taken as it is.
    assert_eq!(sync(&r.bucket, &dir, &first, &opts).unwrap().fetched_files, 0);

    // Damage: the end of a pack is always seen, a byte in the middle with `check_bytes`, a cut and a loss always.
    let names = pack_names(&first);
    let file = dir.join(&names[0]);
    let good = std::fs::read(&file).unwrap();
    let change = |at: usize| {
        let mut b = good.clone();
        b[at] ^= 1;
        std::fs::write(&file, b).unwrap();
    };
    let all = SyncOptions { check_bytes: true, ..Default::default() };
    for (what, damage, opts) in [
        ("its footer", &(|| change(good.len() - 30)) as &dyn Fn(), &opts),
        ("a frame", &|| change(40), &all),
        ("a cut", &|| std::fs::write(&file, &good[..good.len() - 1]).unwrap(), &opts),
        ("a loss", &|| std::fs::remove_file(&file).unwrap(), &opts),
    ] {
        damage();
        let done = sync(&r.bucket, &dir, &first, opts).unwrap();
        assert_eq!((done.fetched_files, std::fs::read(&file).unwrap() == good), (1, true), "{what}");
    }

    // The next state: the pack of `b` is made again, the other one stays.
    r.delete("b");
    r.purge();
    let next = r.uploaded();
    let is = pack_names(&next);
    assert!(is.contains(&names[1]) && !is.contains(&names[0]) && is.len() == 2, "{names:?}, {is:?}");

    // The new pack cannot be fetched: the old state stays whole, with its packs.
    let key = next.files[&is.iter().find(|n| **n != names[1]).unwrap().to_string()].key.clone();
    let bytes = r.s3.bytes(&key).unwrap();
    crate::testing::delete(&r.bucket, &key).unwrap();
    let e = sync(&r.bucket, &dir, &next, &opts).unwrap_err();
    assert!(matches!(e.downcast_ref::<SyncError>(), Some(SyncError::Lost { .. })), "{e}");
    same(&read_only(&dir), &old_texts, "the old state after a download that failed");
    r.bucket.block(object_store::ObjectStoreExt::put(&*r.s3.inner, &r.bucket.key(&key), bytes.into())).unwrap();

    // What a pack job of a stopped writer left.
    for folder in ["pack-1.tmp", "pack-check-1.tmp"] {
        std::fs::create_dir(dir.join("packs").join(folder)).unwrap();
        std::fs::write(dir.join("packs").join(folder).join("part"), "text of a user").unwrap();
    }
    std::fs::write(dir.join("packs/5-0-00000000000000aa.pack.source.tmp"), "text of a user").unwrap();
    std::fs::write(dir.join("packs/5-0-00000000000000aa.pack"), "text of a user").unwrap();
    let open = read_only(&dir);
    let done = sync(&r.bucket, &dir, &next, &opts).unwrap();
    assert_eq!(in_folder(&dir), is, "packs/ has the packs of the manifest and nothing else");
    assert!(done.kept_files > 0 && done.fetched_files < next.files.len() as u64);
    open.refresh().unwrap();
    r.same(&open, "the reader that was open");
    r.same(&read_only(&dir), "a new reader");
    // Tantivy's list of its files does not name a pack: it would delete it.
    assert!(!std::fs::read_to_string(dir.join(".managed.json")).unwrap().contains("pack"));
    // A writer opens the folder and goes on.
    let st = Store::open(&dir, options()).unwrap();
    st.pack_for_a_test(&[]).unwrap();
    r.same(&st, "a writer on the folder");
}

/// The end of a pack is what its open reads: not a byte less, and no frame.
#[test]
fn the_end_of_a_pack_is_what_its_open_reads() {
    if no_packs("the_end_of_a_pack_is_what_its_open_reads") {
        return;
    }
    use magpiedb::internals::pack::read::{Pack, Source};
    struct Seen(std::fs::File, Arc<std::sync::Mutex<u64>>);
    impl Source for Seen {
        fn len(&self) -> std::io::Result<u64> {
            Source::len(&self.0)
        }
        fn read(&self, at: u64, to: &mut [u8]) -> std::io::Result<()> {
            // (The first read takes the most bytes that a footer can have, so it can reach before the end part.)
            let mut least = self.1.lock().unwrap();
            if to.len() != 4096 + 16 {
                *least = (*least).min(at);
            }
            Source::read(&self.0, at, to)
        }
    }
    let mut r = Rig::new(quick());
    let packs = r.pack(&["a", "b", "c", "d"], 8);
    let (id, generation, name, len) = packs[0].clone();
    let path = r.dir.join("store/packs").join(name);
    let least = Arc::new(std::sync::Mutex::new(len));
    Pack::open(Box::new(Seen(std::fs::File::open(&path).unwrap(), least.clone())), id, generation).unwrap();
    assert_eq!(packs::end_of(&std::fs::File::open(&path).unwrap(), len), Some(len - *least.lock().unwrap()));
    assert!(packs::file_ok(&path, false) && packs::file_ok(&path, true));
    // Another file has no end, and is no pack.
    let other = r.dir.join("other");
    std::fs::write(&other, "no pack").unwrap();
    assert!(packs::end_of(&std::fs::File::open(&other).unwrap(), 7).is_none() && !packs::file_ok(&other, false));
}

/// The joint of gates 7, 8, 9a and 9b (review/pack-int4.md), on a bucket in memory. `crates/server/tests/s3/packs.rs` runs
/// the same body on MinIO.
mod joint {
    #![allow(clippy::unused_unit)]
    include!("../tests/support/pack_int4.rs");
}
use crate as magpie_s3;

#[test]
fn traffic_with_packs_a_reader_backups_and_a_purge() {
    if no_packs("traffic_with_packs_a_reader_backups_and_a_purge") {
        return;
    }
    for ack in [Ack::Disk, Ack::Bucket] {
        let dir = Folder::new();
        println!("{}", joint::traffic_and_a_purge(&Faulty::bucket().1, &dir.0, ack, 60));
    }
}

#[test]
fn a_bucket_with_200_packs_and_a_large_one() {
    if no_packs("a_bucket_with_200_packs_and_a_large_one") {
        return;
    }
    let dir = Folder::new();
    println!("{}", joint::many_packs_and_a_large_one(&Faulty::bucket().1, &dir.0));
}

/// Names in `packs/` that a sweep of a build with packs takes: a pack, what a pack job left (a file and a folder), a
/// file half written, a file that waits. And one that no build knows.
const IN_PACKS: [&str; 6] = ["1-0-0123456789abcdef.pack", "5-0-00000000000000aa.pack.source.tmp", "pack-check-1.tmp", "x.restoring", "y.s3-new", "notes.txt"];

fn put_in_packs(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::create_dir_all(dir.join("packs/pack-1.tmp")).unwrap();
    std::fs::write(dir.join("packs/pack-1.tmp/part"), "kept").unwrap();
    for name in IN_PACKS {
        std::fs::write(dir.join("packs").join(name), format!("kept {name}")).unwrap();
    }
    all_in_packs(dir)
}

/// Every file under `packs/` of the store folder `dir`, with its bytes.
fn all_in_packs(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.join("packs")];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten() {
            let path = e.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                out.insert(path.strip_prefix(dir).unwrap().to_string_lossy().into_owned(), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

/// The review of the whole branch, W2: a build with no packs never looks into `packs/`, as before the packs. Whatever is
/// there stays over a switch to a newer manifest and over a download that goes on (both sweeps of `fill`).
#[test]
fn a_build_with_no_packs_leaves_the_folder_packs_alone() {
    if testing::NEXT_FORMAT {
        println!("NOT RUN: this build has packs, and its sweep owns packs/ (a_folder_with_packs_follows_the_bucket)");
        return;
    }
    let (_s3, bucket) = Faulty::bucket();
    let dir = Folder::new();
    let plain = Options { durability: Durability::Os, commit_interval: None, ..Default::default() };
    let (store, up) = prepare(&bucket, &dir.join("store"), quick()).unwrap().open(plain).unwrap();
    let mut uploaded = |spans: Vec<Span>, gone: Option<&str>| {
        store.write(spans).unwrap();
        if let Some(gone) = gone {
            store.delete_trace(gone).unwrap();
        }
        store.commit().unwrap();
        up.wait_uploaded(Duration::from_secs(60)).unwrap();
        bucket.newest().unwrap().unwrap().0
    };
    let first = uploaded(run("a", 3, None), None);
    let to = dir.join("copy");
    restore(&bucket, &to, &first).unwrap();
    let put = put_in_packs(&to);
    assert_eq!(put.len(), IN_PACKS.len() + 1);

    // A switch: its sweeps before and after take the old segment files, and nothing of packs/.
    let second = uploaded(run("b", 3, None), Some("a"));
    let done = sync(&bucket, &to, &second, &SyncOptions::default()).unwrap();
    assert!(done.fetched_files > 0 && done.deleted_files > 0, "the test needs a switch that deletes old files: {done:?}");
    assert_eq!(all_in_packs(&to), put, "packs/ after a switch");

    // A download that stopped and goes on (`fill`): the same.
    let third = uploaded(run("c", 3, None), Some("b"));
    std::fs::write(to.join(crate::writer::RESTORING), "").unwrap();
    let done = sync(&bucket, &to, &third, &SyncOptions::default()).unwrap();
    assert!(done.fetched_files > 0 && done.deleted_files > 0, "the test needs a download that deletes old files: {done:?}");
    assert_eq!(all_in_packs(&to), put, "packs/ after a download that went on");
    let st = read_only(&to);
    assert_eq!(texts(&st).keys().map(|k| k.0.as_str()).collect::<BTreeSet<_>>(), BTreeSet::from(["c"]));
}

/// The review of the whole branch, W16: the old list of the folder cannot be read, and a file of the new manifest is
/// here under its name and is not whole. Nobody knows if the old state uses it, so its new bytes wait next to it until
/// the switch (D-pack-int5-2). Seen with a download that fails before the switch: the file has the bytes it had.
#[test]
fn a_file_that_is_here_and_not_whole_waits_for_the_switch_when_the_old_list_cannot_be_read() {
    if no_packs("a_file_that_is_here_and_not_whole_waits_for_the_switch_when_the_old_list_cannot_be_read") {
        return;
    }
    let mut r = Rig::new(quick());
    r.pack(&["a", "b", "c"], 6);
    let old = r.uploaded();
    let to = r.dir.join("copy");
    restore(&r.bucket, &to, &old).unwrap();
    let meta = to.join("meta.json");
    let text = std::fs::read_to_string(&meta).unwrap();
    assert!(text.contains(".pack"));
    std::fs::write(&meta, text.replace(".pack", ".pakk")).unwrap();
    r.pack(&["d"], 6);
    r.uploaded();
    // The writer stops: no later manifest, and no cleanup while the test takes an object away.
    r.store.take().unwrap().close().unwrap();
    r.up.take().unwrap().finish().unwrap();
    let new = r.bucket.newest().unwrap().unwrap().0;

    // A file of both states, with one byte more than the manifest says. Files come in the order of their names, one at a
    // time: it comes before the last new file, whose object is gone.
    let shared = new.files.keys().find(|n| old.files.get(*n).is_some_and(|at| at.key == new.files[*n].key)).expect("a file of both states");
    let last = new.files.keys().rfind(|n| !old.files.contains_key(*n)).expect("a file of the new state alone");
    assert!(shared < last, "{shared} comes before {last}");
    let mut not_whole = std::fs::read(to.join(shared)).unwrap();
    not_whole.push(0);
    std::fs::write(to.join(shared), &not_whole).unwrap();
    let key = new.files[last].key.clone();
    let bytes = r.s3.bytes(&key).unwrap();
    crate::testing::delete(&r.bucket, &key).unwrap();
    let one = SyncOptions { parallel: 1, ..Default::default() };
    let e = sync(&r.bucket, &to, &new, &one).unwrap_err();
    assert!(matches!(e.downcast_ref::<SyncError>(), Some(SyncError::Lost { .. })), "{e}");
    assert!(std::fs::read(to.join(shared)).unwrap() == not_whole, "{shared} was replaced before the switch");
    let waits = to.join(format!("{shared}.s3-new"));
    assert_eq!(std::fs::metadata(&waits).map(|m| m.len()).ok(), Some(new.files[shared].size), "the new bytes of {shared} wait next to it");

    // With the object back: the new state, and nothing waits.
    r.bucket.block(object_store::ObjectStoreExt::put(&*r.s3.inner, &r.bucket.key(&key), bytes.into())).unwrap();
    sync(&r.bucket, &to, &new, &one).unwrap();
    assert!(!waits.exists() && std::fs::read(to.join(shared)).unwrap().len() as u64 == new.files[shared].size);
    assert_eq!(in_folder(&to), pack_names(&new));
    r.same(&read_only(&to), "after the switch");
}

/// The review of the whole branch, W17: the last sweep of a download (`fill`). A folder that lost its `meta.json` is no
/// whole store, and with `LocalWrites::Drop` it is filled from the bucket. No sweep runs before the download (the folder
/// has no mark), so the last one alone takes the files of the state before and what a pack job left.
#[test]
fn a_download_into_a_folder_that_lost_its_list_leaves_no_file_of_before() {
    if no_packs("a_download_into_a_folder_that_lost_its_list_leaves_no_file_of_before") {
        return;
    }
    let mut r = Rig::new(quick());
    r.pack(&["a", "b", "c"], 6);
    let old = r.uploaded();
    let to = r.dir.join("copy");
    restore(&r.bucket, &to, &old).unwrap();
    r.delete("b");
    r.pack(&["d"], 6);
    r.purge();
    let new = r.uploaded();
    let gone: Vec<&String> = old.files.keys().filter(|n| !new.files.contains_key(*n)).collect();
    assert!(gone.iter().any(|n| packs::is_name(n)) && gone.iter().any(|n| !packs::is_name(n)), "{gone:?}");
    std::fs::remove_file(to.join("meta.json")).unwrap();
    std::fs::create_dir(to.join("packs/pack-1.tmp")).unwrap();
    std::fs::write(to.join("packs/pack-1.tmp/part"), "made-up text").unwrap();
    std::fs::write(to.join("packs/5-0-00000000000000aa.pack.source.tmp"), "made-up text").unwrap();
    let e = sync(&r.bucket, &to, &new, &SyncOptions::default()).unwrap_err();
    assert!(matches!(e.downcast_ref::<SyncError>(), Some(SyncError::LocalWrites { .. })), "{e}");
    assert!(gone.iter().all(|n| to.join(n).exists()), "a refused call changes nothing");
    let done = sync(&r.bucket, &to, &new, &SyncOptions { local_writes: crate::LocalWrites::Drop, ..Default::default() }).unwrap();
    let left: Vec<&&String> = gone.iter().filter(|n| to.join(n).exists()).collect();
    assert!(left.is_empty(), "files of the state before stay after the download: {left:?}");
    assert_eq!(in_folder(&to), pack_names(&new), "packs/ has the packs of the manifest and nothing else");
    assert!(done.deleted_files >= gone.len() as u64, "{done:?}");
    r.same(&read_only(&to), "after the download");
}
