//! Gate D of the upgrade design (docs/DESIGN-UPGRADE.md A3, Linear ANU-82): the door. Every open reads the
//! compatibility number of a store (the record `store.json` and the payloads of both commits) and refuses a store of
//! another number BEFORE it changes one byte of the folder. A file of the write log with a name of another form stops
//! the open (L2). A delete that changed something is in a commit when its call returns (L3).
//!
//! Each test that guards a refusal failed on `main` at `12dcf80` (docs/FINDINGS.md F76).

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::{testing, DeleteTraces, Durability, Options, Result, Score, Span, Store, TraceFilter, TraceQuery};
use tantivy::directory::MmapDirectory;

mod folder;
use folder::{changes, copy_dir, files};

/// One test of this file at a time: `a_new_store_writes_its_record_first` holds an open at the first save of a
/// `meta.json` that is not a commit's, and a commit of another test of the process at that moment hides it
/// (`testing::COMMITTING`).
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-compat-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, ..Options::default() }
}

fn with_user(mut s: Span, user: &str) -> Span {
    s.user_id = Some(user.into());
    s
}

/// A small store, closed clean: two traces and a score.
fn small_store(d: &Path, opts: Options) -> Result<()> {
    let st = Store::open(d, opts)?;
    st.write(vec![with_user(Span::new("t1", "r", "agent_run", 1_000), "u1"), with_user(Span::new("t2", "r", "agent_run", 2_000), "u2")])?;
    st.write_scores(vec![Score::new("t1", "quality", 0.5, 3_000)])?;
    st.close()
}

/// The compatibility number of this build: the number in the payload of a commit it made.
fn number(d: &Path) -> u64 {
    let m: serde_json::Value = serde_json::from_slice(&std::fs::read(magpiedb::testing::live(&d).join("meta.json")).unwrap()).unwrap();
    let p: serde_json::Value = serde_json::from_str(m["payload"].as_str().expect("a commit")).unwrap();
    p["schema_version"].as_u64().unwrap()
}

/// Writes `n` as the number in the payload of the last commit of one index.
fn set_payload(meta: &Path, n: u64) {
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(meta).unwrap()).unwrap();
    let mut p: serde_json::Value = serde_json::from_str(m["payload"].as_str().expect("a commit")).unwrap();
    p["schema_version"] = n.into();
    m["payload"] = p.to_string().into();
    std::fs::write(meta, serde_json::to_vec(&m).unwrap()).unwrap();
}

fn record(n: u64) -> String {
    format!(r#"{{"format":"magpie-store","compat":{n}}}"#)
}

/// The record that this build writes for the store in `d`: of a new store, or, in a run of the suite in the
/// generation layout (`testing::GEN_LAYOUT`), with its generation.
fn own_record(d: &Path) -> String {
    match testing::live(d).file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("gen-")).filter(|_| testing::live(d) != d) {
        Some(g) => format!(r#"{{"format":"magpie-store","compat":{},"generation":{}}}"#, number(d), g.parse::<u64>().unwrap()),
        None => record(number(d)),
    }
}

fn folder(p: PathBuf) -> MmapDirectory {
    MmapDirectory::open(p).unwrap()
}

/// The three ways to open a store on a local folder.
const WAYS: [&str; 3] = ["a writer", "a read-only open", "open_on"];

/// Opens the store in `d` one way. Its error, or None when it opened.
fn open(how: &str, d: &Path) -> Option<String> {
    let res = match how {
        "a writer" => Store::open(d, manual()),
        "a read-only open" => Store::open(d, Options { read_only: true, ..manual() }),
        _ => {
            // The folder of the live files; when the record names a folder that is not there, the store folder.
            let live = Some(testing::live(d)).filter(|l| l.is_dir()).unwrap_or_else(|| d.to_path_buf());
            Store::open_on(folder(live.clone()), folder(live.join("traces")))
        }
    };
    res.err().map(|e| e.to_string())
}

/// A store with another number in its record or in one of its payloads, or a record that this build does not know,
/// is refused by a writer, a read-only open and `open_on`, with both numbers in the error, and not one byte of the
/// folder changes: the spool and the write log too. (On `main` a writer emptied the spool before it read the
/// payloads, and a store.json was not read at all.)
#[test]
fn a_refused_open_changes_nothing() -> Result<()> {
    let _one = one();
    let base = dir("refused-base");
    small_store(&base, manual())?;
    let r = number(&base);
    type Change = Box<dyn Fn(&Path)>;
    let rec = |n: u64| -> Change { Box::new(move |d: &Path| std::fs::write(d.join("store.json"), record(n)).unwrap()) };
    let text = |t: &'static str| -> Change { Box::new(move |d: &Path| std::fs::write(d.join("store.json"), t.replace("R", &r.to_string())).unwrap()) };
    let spans = |n: u64| -> Change { Box::new(move |d: &Path| set_payload(&magpiedb::testing::live(&d).join("meta.json"), n)) };
    let traces = |n: u64| -> Change { Box::new(move |d: &Path| set_payload(&magpiedb::testing::live(&d).join("traces").join("meta.json"), n)) };
    // (what, the change, a word that the error must hold)
    let cases: Vec<(&str, Vec<Change>, String)> = vec![
        ("the record says a newer number", vec![rec(r + 1)], format!("version {}", r + 1)),
        ("the record says an older number", vec![rec(r - 1)], format!("version {}", r - 1)),
        ("the span payload says a newer number", vec![spans(r + 1)], format!("version {}", r + 1)),
        ("the traces payload says a newer number", vec![traces(r + 1)], format!("version {}", r + 1)),
        ("the traces payload says an older number", vec![traces(r - 1)], format!("version {}", r - 1)),
        ("all three say a newer number", vec![rec(r + 1), spans(r + 1), traces(r + 1)], format!("version {}", r + 1)),
        ("the record has a field that this build does not know", vec![text(r#"{"format":"magpie-store","compat":R,"later":2}"#)], "later".into()),
        // Generations (docs/DESIGN-UPGRADE.md B3). The files of the store folder are then the OLD files: no way to
        // open may read them as the store.
        ("the record names a generation whose folder is not there", vec![text(r#"{"format":"magpie-store","compat":R,"generation":7}"#)], "gen-0000000007".into()),
        ("the record names generation 1", vec![text(r#"{"format":"magpie-store","compat":R,"generation":1}"#)], "2 or more".into()),
        ("the record names generation 0", vec![text(r#"{"format":"magpie-store","compat":R,"generation":0}"#)], "2 or more".into()),
        ("the record of a newer number names a generation", vec![Box::new(move |d: &Path| std::fs::write(d.join("store.json"), format!(r#"{{"format":"magpie-store","compat":{},"generation":2}}"#, r + 1)).unwrap()), Box::new(|d: &Path| std::fs::create_dir_all(d.join("gen-0000000002")).unwrap())], format!("version {}", r + 1)),
        ("the record has another format", vec![text(r#"{"format":"magpie-other","compat":R}"#)], "magpie-other".into()),
        ("the record is not JSON", vec![text("compat R")], "store.json".into()),
    ];
    let mut problems = Vec::new();
    for (i, (what, change, word)) in cases.iter().enumerate() {
        let d = dir(&format!("refused-{i}"));
        copy_dir(&base, &d);
        if !d.join("store.json").exists() {
            std::fs::write(d.join("store.json"), record(r))?; // a store of a build before the record: as this build writes it
        }
        let live = testing::live(&d); // before the change: a changed record can name a folder that is not there
        for c in change {
            c(&d);
        }
        // The spool of the store that had the folder before (the case the review of schema 12 proved), and a
        // record of the log that no commit holds.
        std::fs::create_dir_all(live.join("spool"))?;
        std::fs::write(live.join("spool").join("00000000000000000099.log"), b"spans of the run before")?;
        let before = files(&d);
        for how in WAYS {
            match open(how, &d) {
                None => problems.push(format!("{what}: {how} opened the store")),
                Some(e) => {
                    if !e.contains(word.as_str()) {
                        problems.push(format!("{what}: {how}: the error does not say {word:?}: {e}"));
                    }
                    if word.starts_with("version") && !e.contains(&format!("version {r}")) {
                        problems.push(format!("{what}: {how}: the error does not name this build's version {r}: {e}"));
                    }
                }
            }
            let changed = changes(&before, &files(&d));
            if !changed.is_empty() {
                problems.push(format!("{what}: {how} changed the folder: {changed:?}"));
            }
        }
        std::fs::remove_dir_all(&d)?;
    }
    std::fs::remove_dir_all(&base)?;
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
    Ok(())
}

/// A folder with files and no record is not a store of this build: a writer does not make a store in it, and no
/// open changes it. A folder with nothing but lock files, the note of the S3 writer and hidden files is empty: a
/// writer makes a new store there, its record first.
#[test]
fn a_folder_that_is_not_a_store_is_refused() -> Result<()> {
    let _one = one();
    let mut problems = Vec::new();
    // Files of something else.
    let d = dir("not-a-store");
    std::fs::create_dir_all(&d)?;
    std::fs::write(d.join("notes.txt"), b"not a store")?;
    // A store with its record taken away: a store of a build before the record (no release has one).
    let old = dir("no-record");
    small_store(&old, manual())?;
    let _ = std::fs::remove_file(old.join("store.json"));
    for (what, d) in [("a folder of other files", &d), ("a store with no record", &old)] {
        let before = files(d);
        // Not `open_on`: it reads the record only where its folder has one (a folder of a bucket has none).
        for how in &WAYS[..2] {
            match open(how, d) {
                None => problems.push(format!("{what}: {how} opened it")),
                Some(e) if !e.contains("store.json") => problems.push(format!("{what}: {how}: the error does not name store.json: {e}")),
                Some(_) => {}
            }
            let changed = changes(&before, &files(d));
            if !changed.is_empty() {
                problems.push(format!("{what}: {how} changed the folder: {changed:?}"));
            }
        }
        std::fs::remove_dir_all(d)?;
    }
    // Empty: lock files, the S3 note, hidden files. A writer makes the store, with its record.
    let e = dir("empty-enough");
    std::fs::create_dir_all(&e)?;
    for f in [".magpie-writer.lock", "s3-writer.lock", ".DS_Store"] {
        std::fs::write(magpiedb::testing::live(&e).join(f), b"")?;
    }
    std::fs::write(e.join("s3-writer.json"), br#"{"url":"s3://b/p","ids":[],"manifest":null}"#)?;
    match Store::open(&e, manual()) {
        Err(err) => problems.push(format!("a folder with lock files and the S3 note: refused: {err}")),
        Ok(st) => {
            st.write(vec![Span::new("t", "r", "k", 1)])?;
            st.close()?;
            match std::fs::read(e.join("store.json")) {
                Ok(b) if b == own_record(&e).as_bytes() => {}
                other => problems.push(format!("a new store has no record of its number: {other:?}")),
            }
        }
    }
    std::fs::remove_dir_all(&e)?;
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
    Ok(())
}

/// A new store writes its record before anything else of the store, and the record never changes. A stop after
/// the record (and before the indexes) leaves a folder that the next writer makes into the store.
#[test]
fn a_new_store_writes_its_record_first() -> Result<()> {
    let _one = one();
    // Held where the first `meta.json` of a new index is written: the record is there, no index is.
    let d = dir("record-first");
    let t = {
        let d = d.clone();
        std::thread::spawn(move || {
            testing::HOLD_AT.set(2);
            Store::open(&d, manual())
        })
    };
    while !testing::HOLD_WAITING.load(Relaxed) && !t.is_finished() {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let seen = (d.join("store.json").exists(), magpiedb::testing::live(&d).join("meta.json").exists(), magpiedb::testing::live(&d).join("traces").join("meta.json").exists());
    testing::HOLD_RELEASE.store(true, Relaxed);
    let st = t.join().unwrap()?;
    testing::HOLD_WAITING.store(false, Relaxed);
    testing::HOLD_RELEASE.store(false, Relaxed);
    assert_eq!(seen, (true, false, false), "(record, span index, traces index) when the first index is made");
    let first = std::fs::read(d.join("store.json"))?;
    st.write(vec![Span::new("t", "r", "k", 1)])?;
    st.commit()?;
    st.close()?;
    assert_eq!(first, own_record(&d).as_bytes(), "the record holds the number of the payloads");
    let st = Store::open(&d, manual())?;
    st.write(vec![Span::new("t2", "r", "k", 2)])?;
    st.close()?;
    assert_eq!(std::fs::read(d.join("store.json"))?, first, "the record of a store never changes");
    // A stop after the record: a folder with the record only. The next writer makes the store.
    let r = number(&d);
    std::fs::remove_dir_all(&d)?;
    std::fs::create_dir_all(&d)?;
    std::fs::write(d.join("store.json"), record(r))?;
    let st = Store::open(&d, manual())?;
    st.write(vec![Span::new("t", "r", "k", 1)])?;
    st.close()?;
    let st = Store::open(&d, Options { read_only: true, ..manual() })?;
    assert_eq!(st.span_count(), 1);
    drop(st);
    assert_eq!(std::fs::read(d.join("store.json"))?, record(r).as_bytes());
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// L2: a name in `wal/` of 20 digits, a dot and an ending other than `log` is a log file of another form (a later
/// build): it stops the open, the error names it, and nothing changes. Other names are passed over as before.
#[test]
fn a_log_file_of_another_form_stops_the_open() -> Result<()> {
    let _one = one();
    let base = dir("log-form-base");
    small_store(&base, manual())?;
    let mut problems = Vec::new();
    for name in ["00000000000000000007.log2", "00000000000000000007.wal", "00000000000000000007.log.tmp"] {
        let d = dir("log-form");
        copy_dir(&base, &d);
        std::fs::write(magpiedb::testing::live(&d).join("wal").join(name), b"records of a later form")?;
        std::fs::create_dir_all(magpiedb::testing::live(&d).join("spool"))?;
        std::fs::write(magpiedb::testing::live(&d).join("spool").join("00000000000000000099.log"), b"spans of the run before")?;
        let before = files(&d);
        // Not `open_on`: it reads no write log.
        for how in &WAYS[..2] {
            match open(how, &d) {
                None => problems.push(format!("{name}: {how} opened the store")),
                Some(e) if !e.contains(name) => problems.push(format!("{name}: {how}: the error does not name the file: {e}")),
                Some(_) => {}
            }
            let changed = changes(&before, &files(&d));
            if !changed.is_empty() {
                problems.push(format!("{name}: {how} changed the folder: {changed:?}"));
            }
        }
        std::fs::remove_dir_all(&d)?;
    }
    // Names that are not log files of any form: the store opens, and they stay.
    let d = dir("log-form-other");
    copy_dir(&base, &d);
    let others = [".DS_Store", "notes.txt", "DAMAGED.old", "0000000000000000007.log2"];
    for name in others {
        std::fs::write(magpiedb::testing::live(&d).join("wal").join(name), b"x")?;
    }
    match Store::open(&d, manual()) {
        Err(e) => problems.push(format!("other names in wal/ stopped the open: {e}")),
        Ok(st) => {
            assert_eq!(st.span_count(), 2);
            st.close()?;
        }
    }
    for name in others {
        if !magpiedb::testing::live(&d).join("wal").join(name).exists() {
            problems.push(format!("wal/{name} is gone"));
        }
    }
    std::fs::remove_dir_all(&d)?;
    std::fs::remove_dir_all(&base)?;
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
    Ok(())
}

/// The record numbers of the write log in a folder (the header of a record: len u32, crc u32, seq u64).
fn log_records(d: &Path) -> Vec<u64> {
    let mut seqs = Vec::new();
    for e in std::fs::read_dir(magpiedb::testing::live(&d).join("wal")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "log") {
            continue;
        }
        let b = std::fs::read(&p).unwrap();
        let mut at = 0;
        while at + 16 <= b.len() {
            let len = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
            seqs.push(u64::from_le_bytes(b[at + 8..at + 16].try_into().unwrap()));
            at += 16 + len;
        }
    }
    seqs.sort_unstable();
    seqs
}

/// The write-log number of the last commit of an index in a folder.
fn wal_seq(meta: &Path) -> u64 {
    let m: serde_json::Value = serde_json::from_slice(&std::fs::read(meta).unwrap()).unwrap();
    let p: serde_json::Value = serde_json::from_str(m["payload"].as_str().expect("a commit")).unwrap();
    p["wal_seq"].as_u64().unwrap()
}

/// L3: a delete that changed something is in a commit of both indexes when its call returns: a copy of the folder
/// made right after holds it, and no record of the log is beyond that commit. (Part B relies on it: a delete by
/// filter that waits in a tail matched nothing, or its call never returned.)
#[test]
fn a_delete_that_changed_something_is_committed_when_it_returns() -> Result<()> {
    let _one = one();
    let opts = Options { durability: Durability::Disk, ..manual() };
    for what in [DeleteTraces::UserId("u1".into()), DeleteTraces::Filter(TraceFilter { user_id: Some("u1".into()), ..Default::default() })] {
        let d = dir("delete-committed");
        small_store(&d, opts.clone())?;
        let st = Store::open(&d, opts.clone())?;
        st.write(vec![Span::new("t3", "r", "agent_run", 4_000)])?; // a write that no commit holds yet
        let report = st.delete_traces(&what)?;
        assert_eq!(report.traces_deleted, 1, "{what:?}");
        let copy = dir("delete-committed-copy");
        copy_dir(&d, &copy);
        st.close()?;
        let (spans, traces) = (wal_seq(&magpiedb::testing::live(&copy).join("meta.json")), wal_seq(&magpiedb::testing::live(&copy).join("traces").join("meta.json")));
        assert_eq!(spans, traces, "{what:?}: both indexes at one commit");
        let records = log_records(&copy);
        assert!(records.iter().all(|s| *s <= spans), "{what:?}: records {records:?} beyond the commit {spans}");
        let ro = Store::open(&copy, Options { read_only: true, ..manual() })?;
        assert!(ro.get_trace("t1")?.is_empty() && ro.get_scores("t1")?.is_empty(), "{what:?}: the copy has the trace");
        let ids: Vec<String> = ro.find_traces(&TraceQuery { limit: 10, ..Default::default() })?.traces.into_iter().map(|t| t.trace_id).collect();
        assert_eq!(ids, ["t3", "t2"], "{what:?}");
        drop(ro);
        std::fs::remove_dir_all(&copy)?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// A delete by filter that matched nothing returns with no commit: its record waits in the tail of the log, and
/// the next open applies it again and it changes no document.
#[test]
fn a_delete_that_matched_nothing_leaves_nothing_to_do() -> Result<()> {
    let _one = one();
    let opts = Options { durability: Durability::Disk, ..manual() };
    let d = dir("delete-nothing");
    small_store(&d, opts.clone())?;
    let st = Store::open(&d, opts.clone())?;
    let report = st.delete_traces(&DeleteTraces::Filter(TraceFilter { service: Some("no-such-service".into()), ..Default::default() }))?;
    assert_eq!((report.traces_deleted, report.spans_deleted, report.scores_deleted), (0, 0, 0));
    let copy = dir("delete-nothing-copy");
    copy_dir(&d, &copy); // as a stop of the process right now leaves it
    st.close()?;
    let committed = wal_seq(&magpiedb::testing::live(&copy).join("meta.json"));
    assert!(log_records(&copy).iter().any(|s| *s > committed), "the record of the delete is not in the tail of the copy");
    let st = Store::open(&copy, opts)?;
    assert_eq!((st.span_count(), st.trace_count(), st.get_scores("t1")?.len()), (2, 2, 1));
    st.close()?;
    std::fs::remove_dir_all(&copy)?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
