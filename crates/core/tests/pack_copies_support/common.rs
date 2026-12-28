// The helpers of the tests of gate 9a (copies of a store with packs): one made-up store with every hard case, the
// files of a folder, a call on a closed store. A test file includes this file after `pack_job_support/common.rs`.

/// The switches of an upgrade and of the pack thread are of the whole process: one test of a file at a time.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The names in a folder, sorted. Empty: no such folder.
fn names(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder).map_or(Vec::new(), |d| d.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect());
    names.sort();
    names
}

/// Bytes of the files of one folder (not of its folders).
fn folder_bytes(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()?.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

/// Every file under a folder with a hash of its bytes: "this folder did not change". Not the spool.
fn hashes(root: &std::path::Path) -> BTreeMap<String, u64> {
    use std::hash::Hasher;
    fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut BTreeMap<String, u64>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.parent().is_some_and(|d| d.ends_with("spool")) {
                // The empty file of the spool gets a new name at each open.
            } else if let Ok(bytes) = std::fs::read(&path) {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                h.write(&bytes);
                out.insert(path.strip_prefix(root).unwrap().to_string_lossy().to_string(), h.finish());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// `hashes` of the OLD COPY of a store in the root layout after an upgrade: every file of the store folder that is
/// not in a generation folder and is not a file of the store folder itself (the record, the lock, a mark).
fn hashes_of_old(root: &std::path::Path) -> BTreeMap<String, u64> {
    hashes(root).into_iter().filter(|(name, _)| !name.starts_with("gen-")).collect()
}

/// Are these two names one file (a hard link)?
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (std::fs::metadata(a).unwrap(), std::fs::metadata(b).unwrap());
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// What the status says of the packs themselves (not of the jobs of this process): packs, bytes, rows, rows live,
/// dead and emptied.
fn shape_of(s: &testing::PackStatus) -> (u64, u64, u64, u64, u64, u64) {
    (s.packs, s.bytes, s.rows, s.rows_live, s.rows_dead, s.rows_emptied)
}

/// Closes both stores of the pair, calls `f` on the folder of the store with packs, and opens both again.
fn closed<T>(p: &mut Pair, f: impl FnOnce(&std::path::Path, &Options) -> T) -> T {
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let out = f(&p.dirs[0], &p.opts[0]);
    p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
    out
}

/// The store of the gate, in both stores of the pair: runs with replaced spans, second copies and deleted traces;
/// TWO packs; then a span of a packed trace replaced and one copied (a live document next to a dead row, and next to
/// a packed copy), packed traces deleted, pack 0 made again (generation 1, with emptied rows) and pack 1 left with
/// dead rows; then live runs that no pack has.
fn fill(p: &mut Pair, seed: u64) {
    let mut rng = Rng(seed);
    traffic(p, &mut rng, "a", 9);
    let first: Vec<String> = p.model.traces();
    p.publish(&first);
    traffic(p, &mut rng, "b", 7);
    let second: Vec<String> = p.model.traces().into_iter().filter(|t| t.starts_with('b')).collect();
    p.publish(&second);
    assert_eq!(testing::packs(p.packed()).len(), 2, "the case has two packs");
    // A packed span replaced, with another text: a live document, and its row is dead.
    let keys: Vec<(String, String)> = p.model.spans.keys().cloned().collect();
    let of = |tag: char, nth: usize| keys.iter().filter(|k| k.0.starts_with(tag)).nth(nth).cloned().unwrap();
    for (tag, nth) in [('a', 1), ('b', 2)] {
        let key = of(tag, nth);
        let mut span = p.model.spans[&key][0].clone();
        span.input = format!("{}{}", span.input, words(&mut rng, "new", 25));
        p.write(vec![span], true);
    }
    // A second copy of a packed span, live, with the same start: two copies of one id, one packed and one not.
    let key = of('a', 4);
    let mut copy = p.model.spans[&key][0].clone();
    copy.output = words(&mut rng, "copy", 15);
    p.write(vec![copy], false);
    // A late span of a packed trace: live, in a trace whose other spans are packed.
    let key = of('b', 0);
    let mut late = p.model.spans[&key][0].clone();
    (late.span_id, late.started_at, late.parent_span_id) = (format!("{}-late", key.0), late.started_at + 77, Some(key.1.clone()));
    late.ended_at = Some(late.started_at + 3);
    (late.input, late.output) = (words(&mut rng, "late", 12), "late answer".into());
    p.write(vec![late], false);
    p.commit();
    // Deleted traces of the first pack, and the pack made again: generation 1, with rows that it holds empty.
    let gone: Vec<String> = first.iter().filter(|t| p.model.traces().contains(t)).take(2).cloned().collect();
    for t in &gone {
        p.delete(t);
    }
    p.commit();
    let again = testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape())).unwrap();
    assert!(again.again.contains(&(0, 1)) && again.rows_emptied > 0, "the case has a pack of generation 1: {again:?}");
    // One more deleted trace of the second pack: a dead row that still has its text.
    let dead = second.iter().rev().find(|t| p.model.traces().contains(t)).cloned().unwrap();
    p.delete(&dead);
    p.commit();
    // Live runs.
    traffic(p, &mut rng, "c", 5);
    p.commit();
}

/// Two looks at one folder (`hashes`) are the same: else the names that differ.
fn same_files(when: &str, now: &BTreeMap<String, u64>, then: &BTreeMap<String, u64>) {
    let names: BTreeSet<&String> = now.keys().chain(then.keys()).collect();
    let differ: Vec<&String> = names.into_iter().filter(|n| now.get(*n) != then.get(*n)).collect();
    assert!(differ.is_empty(), "{when}: these files changed, came or went: {differ:?}");
}
