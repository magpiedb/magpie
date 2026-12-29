// The joint of gates 7, 8, 9a and 9b of the packs on a bucket (ANU-157, review/pack-int4.md): one body for two tests.
// `src/packs_tests.rs` includes it with a bucket in memory, `crates/server/tests/s3/packs.rs` with a real MinIO. The file
// that includes it has `found`, `look_into`, `PLANTED` (crates/core/tests/pack_purge_support/scan.rs) and names
// `magpie_s3`. A failure is a panic. Texts are made up.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use magpiedb::{testing, Durability, ExportQuery, Filter, Options, SearchQuery, Span, Store, Text};

use super::magpie_s3::{self, prepare, restore, sync, Ack, Bucket, Manifest, Reader, ReaderOptions, SyncOptions, WriterOptions};
use super::{found, look_into, PLANTED};

fn options() -> Options {
    testing::packs_for_a_test(Options { durability: Durability::Os, commit_interval: None, ..Default::default() }, Duration::from_secs(1 << 32), Duration::from_secs(1 << 20))
}

/// The whole export and the answers of questions with a text: two stores with the same of it have the same spans.
fn answers(st: &Store) -> magpiedb::Result<(String, Vec<String>)> {
    let export: String = st.export(&ExportQuery::default())?.collect::<magpiedb::Result<_>>()?;
    let mut lines: Vec<&str> = export.lines().collect();
    lines.sort_unstable();
    let mut found = Vec::new();
    for f in [word(PLANTED[0]), word("again"), Filter { text: Some(Text::Phrase("made-up answer".into())), ..Default::default() }, Filter { not: Some(Box::new(word(PLANTED[1]))), ..Default::default() }] {
        let page = st.search_query(&SearchQuery { filter: f.clone(), limit: 25, preview_chars: Some(30), ..Default::default() })?;
        found.push(format!("{} {:?}", st.count(&f)?, page.spans));
    }
    Ok((lines.join("\n"), found))
}

fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}

/// A run with a word in its first input, which each later step sends again.
fn told(trace: &str, at: i64, secret: &str, steps: i64) -> Vec<Span> {
    let mut chat = format!("the rules of {trace} with {secret} in them. {}", "filler words of a chat ".repeat(8));
    (0..steps)
        .map(|i| {
            let mut s = Span::new(trace, format!("s{i}"), "tool_call", at + i * 1000);
            s.output = format!("made-up answer {i} of {trace}. ");
            s.input = chat.clone();
            chat.push_str(&s.output);
            s
        })
        .collect()
}

fn packs_of(m: &Manifest) -> BTreeSet<String> {
    m.files.keys().filter(|n| n.starts_with("packs/")).cloned().collect()
}

fn newest(b: &Bucket) -> Manifest {
    b.newest().unwrap().unwrap().0
}

/// The places of the bucket that hold one of the words. Every object is unpacked. The packs that the look read.
fn in_the_bucket(b: &Bucket, to: &Path, words: &[&str]) -> (BTreeSet<String>, usize) {
    let _ = std::fs::remove_dir_all(to);
    for o in b.list("").unwrap() {
        // (The cleanup can delete an object between the list and the read.)
        let Some(bytes) = magpie_s3::testing::read(b, &o.key).unwrap() else { continue };
        let file = to.join(&o.key);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, &bytes).unwrap();
    }
    let (places, looked) = look_into(to, words, false);
    std::fs::remove_dir_all(to).unwrap();
    (places, looked.packs)
}

/// Is this error of a folder or a cold reader the one of a file that the cleanup took? Then the newest manifest is next.
fn gone(e: &str) -> bool {
    ["not found", "NotFound", "not there", "is gone", "404"].iter().any(|w| e.contains(w))
}

/// A writer on a bucket while runs come, change and go, packs are published and made again by purges, next to:
///
/// - a warm reader that moves on, and cold readers with a small cache: each answer is ONE state of the control;
/// - a folder that follows the bucket (`sync`), and backups of the folder of the writer: the same rule.
///
/// Then the last runs with a planted word are deleted, and the store is purged. After the wait of the cleanup no object of
/// the bucket holds the word; the reader, a cold reader, the folder that follows and a restore answer as the control.
pub fn traffic_and_a_purge(b: &Arc<Bucket>, dir: &Path, ack: Ack, steps: usize) -> String {
    let grace = Duration::from_secs(4);
    let opts = || WriterOptions { ack, take_over: true, lease: Duration::from_secs(1), gc_grace: grace, gc_interval: Duration::from_millis(200), linger: Duration::from_millis(5), upload_interval: Duration::from_millis(10), ..Default::default() };
    let root = dir.join("store");
    let (store, up) = prepare(b, &root, opts()).unwrap().open(options()).unwrap();
    let control = Store::open(dir.join("control"), Options { durability: Durability::None, commit_interval: None, ..Default::default() }).unwrap();
    // The live runs with their words, and every state of the control.
    let world = RwLock::new((BTreeMap::<String, &str>::new(), vec![answers(&control).unwrap()]));
    let change = |f: &dyn Fn(&Store), live: &dyn Fn(&mut BTreeMap<String, &'static str>)| {
        let mut w = world.write().unwrap();
        for s in [&store, &control] {
            f(s);
            s.commit().unwrap();
        }
        live(&mut w.0);
        w.1.push(answers(&control).unwrap());
    };
    for k in 0..4 {
        let spans = told(&format!("first{k}"), k * 1_000_000, "nothing", 4);
        change(&|s| drop(s.write(spans.clone()).unwrap()), &|_| {});
    }
    testing::pack_for_a_test(&store, &["first0".into(), "first1".into(), "first2".into(), "first3".into()]).unwrap();
    up.wait_uploaded(Duration::from_secs(60)).unwrap();
    let is_a_state = |got: &(String, Vec<String>), from: usize, what: &str| {
        let w = world.read().unwrap();
        let at = w.1[from..].iter().position(|s| s.0 == got.0).unwrap_or_else(|| panic!("{ack:?}, {what}: no state of the control"));
        assert!(w.1[from + at].1 == got.1, "{ack:?}, {what}: it finds other spans than the control in that state");
        from + at
    };
    let done = AtomicBool::new(false);
    let n: [AtomicU64; 5] = Default::default();
    struct Ends<'a>(&'a AtomicBool);
    impl Drop for Ends<'_> {
        fn drop(&mut self) {
            self.0.store(true, Relaxed);
        }
    }
    let warm = Reader::open(b, &dir.join("warm"), ReaderOptions { refresh: None, ..Default::default() }).unwrap();
    let shown = warm.store().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _end = Ends(&done);
            for i in 0..steps {
                if done.load(Relaxed) {
                    break;
                }
                let names: Vec<String> = world.read().unwrap().0.keys().cloned().collect();
                if i % 3 == 2 && names.len() > 2 {
                    let name = names[i * 7 % names.len()].clone();
                    change(&|s| drop(s.delete_trace(&name).unwrap()), &|live| drop(live.remove(&name)));
                } else if i % 7 == 4 && !names.is_empty() {
                    let mut span = control.get_trace(&names[i * 5 % names.len()]).unwrap().swap_remove(0);
                    span.output = format!("written again in step {i}");
                    change(&|s| drop(s.upsert(vec![span.clone()]).unwrap()), &|_| {});
                } else {
                    let (name, secret) = (format!("run{i:03}"), PLANTED[i % 3]);
                    let spans = told(&name, i as i64 * 100_000, secret, 2 + i as i64 % 4);
                    change(&|s| drop(s.write(spans.clone()).unwrap()), &|live| drop(live.insert(name.clone(), secret)));
                }
                if i % 4 == 3 {
                    let names: Vec<String> = world.read().unwrap().0.keys().cloned().collect();
                    testing::pack_for_a_test(&store, &names).unwrap();
                    n[0].fetch_add(1, Relaxed);
                }
                if i % 6 == 5 {
                    let r = store.purge_deleted().unwrap();
                    n[1].fetch_add(r.packs_changed(), Relaxed);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        // The warm reader.
        scope.spawn(|| {
            let _end = Ends(&done);
            let mut at = 0;
            while !done.load(Relaxed) {
                warm.refresh(&shown).unwrap();
                at = is_a_state(&warm.query(&shown, answers).unwrap(), at, "the warm reader");
                n[2].fetch_add(1, Relaxed);
            }
        });
        // Cold readers with a cache of a few blocks, and a folder that follows the bucket.
        scope.spawn(|| {
            let _end = Ends(&done);
            let (mut at, mut k) = (0, 0);
            while !done.load(Relaxed) {
                k += 1;
                let cold = Reader::open(b, &dir.join(format!("cold{k}")), ReaderOptions { refresh: None, block_bytes: 4 << 10, cache_bytes: 64 << 10 }).unwrap();
                let st = cold.store().unwrap();
                is_a_state(&cold.query(&st, answers).unwrap(), 0, "a cold reader");
                match sync(b, &dir.join("follows"), &newest(b), &SyncOptions::default()) {
                    Ok(_) => {
                        let st = Store::open(dir.join("follows"), Options { read_only: true, ..Default::default() }).unwrap();
                        at = is_a_state(&answers(&st).unwrap(), at, "a folder that follows the bucket");
                        testing::pack_rule(&st).unwrap();
                        n[3].fetch_add(1, Relaxed);
                    }
                    Err(e) => assert!(gone(&format!("{e} {e:?}")), "the folder that follows the bucket: {e}"),
                }
            }
        });
        // Backups of the folder of the writer.
        scope.spawn(|| {
            let _end = Ends(&done);
            while !done.load(Relaxed) {
                let from = world.read().unwrap().1.len() - 1;
                let to = dir.join("backup");
                if n[4].fetch_add(1, Relaxed) % 2 == 0 { store.backup(&to) } else { magpiedb::backup(&root, &to) }.unwrap();
                let copy = Store::open(&to, Options { read_only: true, ..Default::default() }).unwrap();
                is_a_state(&answers(&copy).unwrap(), from, "a backup of the writer");
                drop(copy);
                std::fs::remove_dir_all(&to).unwrap();
                std::thread::sleep(Duration::from_millis(30));
            }
        });
    });
    let n = n.map(|n| n.into_inner());
    assert!(n.iter().all(|n| *n >= 3), "too little work: {n:?}");
    // One more run with the word, packed with others: the bucket holds the word now.
    let secret = PLANTED[0];
    let spans = told("last", 1, secret, 5);
    change(&|s| drop(s.write(spans.clone()).unwrap()), &|live| drop(live.insert("last".into(), secret)));
    let names: Vec<String> = world.read().unwrap().0.keys().cloned().chain(["other".into()]).collect();
    let spans = told("other", 2, "nothing", 5);
    change(&|s| drop(s.write(spans.clone()).unwrap()), &|_| {});
    testing::pack_for_a_test(&store, &names).unwrap();
    up.wait_uploaded(Duration::from_secs(60)).unwrap();
    let (places, _) = in_the_bucket(b, &dir.join("look"), &[secret]);
    assert!(places.iter().any(|p| p.starts_with("a row of a pack")), "{ack:?}: the look does not find the word before the purge: {places:?}");
    let gone: Vec<String> = world.read().unwrap().0.iter().filter(|(_, w)| **w == secret).map(|(t, _)| t.clone()).collect();
    for t in &gone {
        change(&|s| drop(s.delete_trace(t).unwrap()), &|live| drop(live.remove(t)));
    }
    store.purge_deleted().unwrap();
    let purged = Instant::now();
    up.wait_uploaded(Duration::from_secs(60)).unwrap();
    let mut last = in_the_bucket(b, &dir.join("look"), &[secret]);
    while !last.0.is_empty() {
        assert!(purged.elapsed() < Duration::from_secs(60), "{ack:?}: the bucket still holds the purged text: {:#?}", last.0);
        std::thread::sleep(Duration::from_millis(300));
        last = in_the_bucket(b, &dir.join("look"), &[secret]);
    }
    assert!(last.1 > 0, "the last look read no pack");
    let want = answers(&control).unwrap();
    warm.refresh(&shown).unwrap();
    assert!(warm.query(&shown, answers).unwrap() == want, "{ack:?}: the warm reader after the purge");
    let cold = Reader::open(b, &dir.join("cold-last"), ReaderOptions { refresh: None, ..Default::default() }).unwrap();
    let st = cold.store().unwrap();
    assert!(cold.query(&st, answers).unwrap() == want, "{ack:?}: a cold reader after the purge");
    let m = newest(b);
    sync(b, &dir.join("follows"), &m, &SyncOptions::default()).unwrap();
    restore(b, &dir.join("restored"), &m).unwrap();
    for name in ["follows", "restored", "store"] {
        let st = Store::open(dir.join(name), Options { read_only: true, ..Default::default() }).unwrap();
        assert!(answers(&st).unwrap() == want, "{ack:?}: {name} after the purge");
        drop(st);
        let (places, looked) = found(&dir.join(name), &[secret]);
        assert!(places.is_empty() && looked.packs == packs_of(&m).len(), "{ack:?}: {name}: {places:?} {looked:?}");
    }
    store.close().unwrap();
    up.finish().unwrap();
    format!("{ack:?}: {} publishes, {} packs changed by purges, {} answers of the warm reader, {} catch-ups of a folder with a cold reader each, {} backups; the word was gone {} s after the purge (the wait is {} s), {} packs read by the last look", n[0], n[1], n[2], n[3], n[4], purged.elapsed().as_secs(), grace.as_secs(), last.1)
}

/// The packs that a purge made again or let go. (The fields are there only in the test format, which this crate cannot
/// see: they are read from the JSON of the report.)
trait PacksChanged {
    fn packs_changed(&self) -> u64;
}

impl PacksChanged for magpiedb::PurgeReport {
    fn packs_changed(&self) -> u64 {
        let v = serde_json::to_value(self).unwrap();
        ["packsMadeAgain", "packsRemoved"].iter().map(|k| v[*k].as_u64().unwrap_or_else(|| panic!("no {k} in {v}"))).sum()
    }
}

/// A text of about `n` bytes that zstd makes half as large, of words that are too long for a word list.
fn large_text(seed: u64, n: usize) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = String::from("the rules of a large text: ");
    while out.len() < n {
        for _ in 0..25 {
            (x ^= x << 13, x ^= x >> 7, x ^= x << 17);
            out.push_str(&format!("{x:016x}"));
        }
        out.push(' ');
    }
    out
}

/// 200 packs and one of over 10 MB in one bucket: the upload, a cold reader, a restore, a purge, a catch-up of the restored
/// folder, and an upgrade in place of the store of the writer, which then goes on with the same bucket.
pub fn many_packs_and_a_large_one(b: &Arc<Bucket>, dir: &Path) -> String {
    let opts = || WriterOptions { take_over: true, lease: Duration::from_secs(2), gc_grace: Duration::from_secs(3600), linger: Duration::from_millis(5), upload_interval: Duration::from_millis(10), ..Default::default() };
    let root = dir.join("store");
    let (store, up) = prepare(b, &root, opts()).unwrap().open(options()).unwrap();
    let control = Store::open(dir.join("control"), Options { durability: Durability::None, commit_interval: None, ..Default::default() }).unwrap();
    for k in 0..200i64 {
        let spans = told(&format!("run{k:03}"), k * 100_000, PLANTED[(k % 7) as usize], 3);
        control.write(spans.clone()).unwrap();
        store.write(spans).unwrap();
        store.commit().unwrap();
        testing::pack_for_a_test(&store, &[format!("run{k:03}")]).unwrap();
    }
    let large: Vec<Span> = (0..12)
        .map(|t| {
            let mut s = Span::new(format!("large{t:02}"), "s0", "tool_call", 100_000_000 + t);
            (s.input, s.output) = (large_text(t as u64 + 1, 2_000_000), "made-up answer".into());
            s
        })
        .collect();
    control.write(large.clone()).unwrap();
    control.commit().unwrap();
    store.write(large.clone()).unwrap();
    store.commit().unwrap();
    let packs = testing::pack_for_a_test(&store, &large.iter().map(|s| s.trace_id.clone()).collect::<Vec<_>>()).unwrap();
    let size = packs.last().unwrap().3;
    assert!(packs.len() == 201 && size > 10 << 20, "{} packs, the last of {size} bytes", packs.len());
    up.wait_uploaded(Duration::from_secs(120)).unwrap();
    let m = newest(b);
    assert_eq!(packs_of(&m), packs.iter().map(|p| format!("packs/{}", p.2)).collect(), "the packs of the manifest and of the commit");
    let there: BTreeMap<String, u64> = b.list("seg").unwrap().into_iter().map(|o| (o.key, o.size)).collect();
    m.files.values().for_each(|at| assert_eq!(there.get(&at.key), Some(&at.size), "{}", at.key));
    let want = answers(&control).unwrap();
    let cold = |what: &str, want: &(String, Vec<String>)| -> (u64, u64) {
        static K: AtomicU64 = AtomicU64::new(0);
        let r = Reader::open(b, &dir.join(format!("cache{}", K.fetch_add(1, Relaxed))), ReaderOptions { refresh: None, ..Default::default() }).unwrap();
        let st = r.store().unwrap();
        let before = r.counters().0;
        assert_eq!(st.count(&word("rules")).unwrap(), control.count(&word("rules")).unwrap(), "{what}: a count");
        let gets = r.counters().0 - before;
        assert!(answers(&st).unwrap() == *want, "{what}: a cold reader has other answers than the control");
        (gets, testing::pack_counts(&st)[0])
    };
    let (gets, opened) = cold("200 packs", &want);
    assert!(opened >= 201, "{opened} packs opened");
    let folder = dir.join("restored");
    restore(b, &folder, &m).unwrap();
    let same = |at: &PathBuf, want: &(String, Vec<String>), packs: usize, what: &str| {
        let st = Store::open(at, Options { read_only: true, ..Default::default() }).unwrap();
        assert_eq!(testing::packs(&st).len(), packs, "{what}");
        assert!(answers(&st).unwrap() == *want, "{what}: other answers than the control");
        testing::pack_rule(&st).unwrap();
    };
    same(&folder, &want, 201, "a restore of 201 packs");

    // 29 packs go, the large one is made again.
    for s in [&store, &control] {
        (0..200).filter(|k| k % 7 == 0).for_each(|k| drop(s.delete_trace(&format!("run{k:03}")).unwrap()));
        s.delete_trace("large03").unwrap();
        s.commit().unwrap();
    }
    assert_eq!(store.purge_deleted().unwrap().packs_changed(), 30);
    up.wait_uploaded(Duration::from_secs(120)).unwrap();
    let want = answers(&control).unwrap();
    let next = newest(b);
    assert!(packs_of(&next).len() == 172 && packs_of(&next).difference(&packs_of(&m)).count() == 1);
    let done = sync(b, &folder, &next, &SyncOptions::default()).unwrap();
    same(&folder, &want, 172, "the folder after its catch-up");
    let fetched_packs = done.fetched_bytes;
    cold("after the purge", &want);

    // The writer stops, its store is upgraded in place (gate 9a), and it goes on with the bucket (gate 9b).
    store.close().unwrap();
    up.finish().unwrap();
    magpiedb::upgrade::rebuild_same(&root, &options()).unwrap();
    let (store, up) = prepare(b, &root, opts()).unwrap().open(options()).unwrap();
    assert!(answers(&store).unwrap() == want, "the writer after the upgrade in place");
    for s in [&store, &control] {
        s.write(told("after", 7, PLANTED[3], 3)).unwrap();
        s.commit().unwrap();
    }
    testing::pack_for_a_test(&store, &["after".into()]).unwrap();
    up.wait_uploaded(Duration::from_secs(120)).unwrap();
    let want = answers(&control).unwrap();
    let last = newest(b);
    assert_eq!(packs_of(&last).len(), 173, "the packs after the upgrade and one more");
    // A carried pack has the name that it had, so it is in the bucket already: no byte of it is sent again.
    packs_of(&next).iter().for_each(|n| assert_eq!(last.files.get(n), next.files.get(n), "{n} was sent again after the upgrade"));
    cold("after the upgrade in place", &want);
    sync(b, &folder, &last, &SyncOptions::default()).unwrap();
    same(&folder, &want, 173, "the folder after the upgrade of the writer");
    store.close().unwrap();
    up.finish().unwrap();
    format!("201 packs, the largest of {size} bytes; {gets} requests of a cold count that opened every pack; {fetched_packs} bytes fetched by the catch-up after the purge")
}
