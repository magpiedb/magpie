//! The life of a store after a RELINK, while the old copy is kept.
//!
//! `cargo test --release -p magpiedb --test upgrade_relink_life`. It uses the helpers `tests/folder` and
//! `tests/more_maker` and the fixtures `testdata/stores/v14-*`. Made-up text only.
#![cfg(not(feature = "test-next-format"))] // the test format has a rebuild, no relink
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use magpiedb::{DeleteTraces, Durability, Filter, Options, Result, Score, Span, Store, Text};

mod folder;
mod more_maker;
use folder::{changes, copy_dir, files};
use more_maker::{answers, HOUR, T0};

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

const GEN: &str = "gen-0000000002";

fn fixture(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores").join(format!("v14-{case}"))
}

fn copy_of(case: &str, tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-relink-life-{tag}-{case}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    copy_dir(&fixture(case), &d);
    d
}

fn opts(case: &str) -> Options {
    Options { commit_interval: None, durability: if case == "nolog" { Durability::None } else { Durability::Os }, pieces: case == "nolog" || case == "pieces", ..Options::default() }
}

fn new_span(trace: &str, i: usize, word: &str) -> Span {
    let mut s = Span::new(trace, format!("{trace}-{i}"), "model_generation", T0 + 90 * HOUR + i as i64);
    s.input = format!("a new question {i} with the made-up word {word} {}", (0..30).map(|w| format!("filler{w} ")).collect::<String>());
    s.output = format!("a new answer {i} with {word}");
    s
}

/// (device, inode, number of names) of every file under `d`.
#[cfg(unix)]
fn inodes(d: &Path) -> Vec<(PathBuf, u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(p) = todo.pop() {
        for e in std::fs::read_dir(&p).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            } else if let Ok(m) = std::fs::metadata(e.path()) {
                out.push((e.path(), m.ino(), m.nlink()));
            }
        }
    }
    out
}

/// The ids of the segments of both indexes of the live folder that hold a deleted document.
fn segments_with_deletes(live: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for dir in [live.to_path_buf(), live.join("traces")] {
        let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
        for s in meta["segments"].as_array().unwrap() {
            if !s["deletes"].is_null() {
                out.insert(s["segment_id"].as_str().unwrap().replace('-', ""));
            }
        }
    }
    out
}

/// Every normal call of a writer in the new generation, with the merge rule of the store (no merge by hand), while
/// the old copy is kept: new spans, an upsert of an old span, scores, a delete of an old trace, a delete by user, a
/// drop by time, closes and opens. After it the old copy is the fixture, byte for byte, and an undo that loses the
/// writes gives the store of 14 back, byte for byte.
#[test]
fn the_old_copy_is_whole_after_a_life_in_the_new_generation() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for case in ["clean", "pieces", "tail-filter", "apart-delete", "apart-drop", "damaged"] {
        let dir = copy_of(case, "life");
        let before = files(&dir);
        magpiedb::upgrade::run(&dir, &opts(case))?;
        let old_now = |when: &str| {
            let old: Vec<String> = changes(&before, &files(&dir)).into_iter().filter(|c| !c.contains(GEN) && !c.contains("store.json")).collect();
            assert_eq!(old, Vec::<String>::new(), "{case}: {when}: the old copy changed");
        };
        old_now("after the upgrade");
        let st = Store::open(&dir, opts(case))?;
        let first = answers(&st)?;
        let total = st.count(&Filter::default())?;
        assert!(total >= 4, "{case}: {total}");
        // New segments next to the segments of 14, many small commits: the merge rule of the store joins them.
        for c in 0..12 {
            st.write((0..5).map(|i| new_span(&format!("new{c}"), i, "kingfisherword")).collect::<Vec<Span>>())?;
            st.write_scores(vec![Score::new(&format!("new{c}"), "quality", 0.5, T0 + c as i64)])?;
            st.commit()?;
        }
        let words = Filter { text: Some(Text::words("kingfisherword")), ..Default::default() };
        assert_eq!(st.count(&words)?, 60, "{case}");
        assert_eq!(st.count(&Filter::default())?, total + 60, "{case}");
        // An old word, in a segment of 14, still found.
        let old_word = Filter { text: Some(Text::words("word7")), ..Default::default() };
        let old_hits = st.count(&old_word)?;
        // An upsert of an old span (a delete in a segment of 14, a new document).
        let line: serde_json::Value = serde_json::from_str(first.0.lines().find(|l| l.contains("spanId") && l.contains("word7")).unwrap_or_else(|| first.0.lines().find(|l| l.contains("spanId")).unwrap())).unwrap();
        let (old_trace, old_span) = (line["traceId"].as_str().unwrap().to_string(), line["spanId"].as_str().unwrap().to_string());
        let mut again = Span::new(&old_trace, &old_span, "model_generation", line["startedAt"].as_i64().unwrap_or(T0 + 1));
        again.input = "the replaced text with pelicanword".into();
        st.upsert(vec![again])?;
        st.commit()?;
        assert_eq!(st.count(&Filter { text: Some(Text::words("pelicanword")), ..Default::default() })?, 1, "{case}");
        // (A fixture holds copies of one key: an upsert leaves one span of the key.)
        let copies = first.0.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter(|v| v["traceId"].as_str() == Some(old_trace.as_str()) && v["spanId"].as_str() == Some(old_span.as_str()) && v.get("kind").is_some()).count() as u64;
        assert!(copies >= 1, "{case}");
        assert_eq!(st.count(&Filter::default())?, total + 60 + 1 - copies, "{case}: an upsert leaves one span of its key");
        if old_hits > 0 {
            assert_eq!(st.count(&old_word)?, old_hits - copies, "{case}: the old text of the replaced span is not found");
        }
        // Deletes in segments of 14.
        let other = first.0.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter_map(|v| v["traceId"].as_str().map(String::from)).find(|t| *t != old_trace).unwrap();
        st.delete_trace(&other)?;
        st.delete_traces(&DeleteTraces::UserId("user-1".into()))?;
        st.commit()?;
        st.close()?;
        old_now("after writes, an upsert and deletes");
        // Did the merge rule of the store join a segment of 14 with others? (Printed: a fact of the run, no rule.)
        let ids = |dir: &Path| -> BTreeSet<String> {
            let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("meta.json")).unwrap()).unwrap();
            meta["segments"].as_array().unwrap().iter().map(|s| s["segment_id"].as_str().unwrap().to_string()).collect()
        };
        let (was, now) = (ids(&dir), ids(&dir.join(GEN)));
        eprintln!("{case}: {} segments of 14 in the span index, {} of them still there, {} segments now", was.len(), was.intersection(&now).count(), now.len());
        let st = Store::open(&dir, opts(case))?;
        assert_eq!(st.count(&words)?, 60, "{case}: after an open");
        st.drop_before(T0 + 2 * HOUR)?;
        st.commit()?;
        assert_eq!(st.count(&words)?, 60, "{case}: after a drop");
        st.close()?;
        old_now("after a drop by time");
        // The way back loses the writes and gives the fixture, byte for byte.
        assert!(magpiedb::upgrade::undo(&dir, false).is_err(), "{case}: an undo with writes must be refused");
        old_now("after a refused undo");
        magpiedb::upgrade::undo(&dir, true)?;
        let after: Vec<String> = changes(&before, &files(&dir)).into_iter().filter(|c| !c.contains(".magpie-undo.json")).collect();
        assert_eq!(after, Vec::<String>::new(), "{case}: after the undo");
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// A purge of a relinked store with its old copy. When it says Ok: no file of the store has a second name, no old
/// file is left in the store folder, and no file of a segment that held a deleted document is anywhere under the
/// store folder (by its inode: the bytes with the deleted text have no name left).
#[cfg(unix)]
#[test]
fn a_purge_after_a_relink_leaves_no_name_of_the_deleted_text() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for case in ["clean", "pieces", "tail-filter"] {
        let dir = copy_of(case, "purge");
        magpiedb::upgrade::run(&dir, &opts(case))?;
        let st = Store::open(&dir, opts(case))?;
        let gone = st.find_traces(&magpiedb::TraceQuery { limit: 10, ..Default::default() })?.traces[0].trace_id.clone();
        st.delete_trace(&gone)?;
        st.commit()?;
        // The files (by inode) of the segments that hold a deleted document now. Each has two names: the old copy.
        let ids = segments_with_deletes(&dir.join(GEN));
        assert!(!ids.is_empty(), "{case}: no segment with a deleted document");
        let of_deleted: BTreeSet<u64> = inodes(&dir).into_iter().filter(|(p, _, _)| ids.iter().any(|id| p.file_name().unwrap().to_string_lossy().starts_with(id.as_str()))).map(|(_, ino, _)| ino).collect();
        assert!(!of_deleted.is_empty(), "{case}");
        assert!(inodes(&dir.join(GEN)).iter().any(|(_, _, names)| *names > 1), "{case}: the relink made no hard link here");
        let report = st.purge_deleted()?;
        assert!(report.old_copy_bytes_removed > 0, "{case}: {report:?}");
        let now = inodes(&dir);
        // By the name too: the number of a file that is gone can be given to a new file.
        let left: Vec<_> = now.iter().filter(|(p, ino, _)| of_deleted.contains(ino) && ids.iter().any(|id| p.file_name().unwrap().to_string_lossy().starts_with(id.as_str()))).collect();
        assert!(left.is_empty(), "{case}: files of a segment with deleted text still have a name after the purge: {left:?}");
        let two: Vec<_> = now.iter().filter(|(_, _, names)| *names > 1).collect();
        assert!(two.is_empty(), "{case}: files with two names after the purge: {two:?}");
        let old: Vec<_> = std::fs::read_dir(&dir)?.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n != GEN && n != "store.json" && n != ".magpie-writer.lock" && !n.starts_with("expected") && n != "seed.json").collect();
        assert!(old.is_empty(), "{case}: old files in the store folder after the purge: {old:?}");
        assert!(segments_with_deletes(&dir.join(GEN)).is_empty(), "{case}: a segment with a deleted document after the purge");
        st.close()?;
        assert!(magpiedb::upgrade::undo(&dir, true).is_err(), "{case}: an undo after a purge must be refused");
        let st = Store::open(&dir, opts(case))?;
        assert!(st.count(&Filter::default())? > 0, "{case}");
        st.close()?;
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// A relink keeps the settings of each index: a store made with `cluster_by_trace` has its order of the documents
/// (`sort_by_field`) in the settings of `meta.json` and nowhere else.
///
/// No fixture of a release was made with that option. So the base is a store of THIS build, with sorted segments, whose
/// three numbers and two schemas are set back to 14: the schema is then byte for byte that of the fixture `v14-clean`. It
/// does not cover a segment file that release 0.4.0 wrote with the option.
#[test]
fn a_relink_keeps_the_settings_of_a_store_that_is_clustered_by_trace() -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("magpie-relink-life-cluster-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let o = Options { cluster_by_trace: true, ..opts("clean") };
    let st = Store::open(&dir, o.clone())?;
    // The spans of four traces, mixed: only a sorted segment has each trace in one stretch.
    st.write((0..40).map(|i| new_span(&format!("t{}", i % 4), i, "kingfisherword")).collect::<Vec<Span>>())?;
    st.commit()?;
    let want = answers(&st)?;
    st.close()?;
    let json = |p: &Path| -> serde_json::Value { serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap() };
    for sub in ["", "traces"] {
        let (path, old) = (dir.join(sub).join("meta.json"), json(&fixture("clean").join(sub).join("meta.json")));
        let mut meta = json(&path);
        let fields = meta["schema"].as_array_mut().unwrap();
        fields.truncate(old["schema"].as_array().unwrap().len());
        assert_eq!(meta["schema"], old["schema"], "{sub:?}: the schema of 14");
        let mut payload: serde_json::Value = serde_json::from_str(meta["payload"].as_str().unwrap()).unwrap();
        payload["schema_version"] = 14.into();
        meta["payload"] = payload.to_string().into();
        std::fs::write(&path, serde_json::to_vec(&meta).unwrap())?;
    }
    std::fs::copy(fixture("clean").join("store.json"), dir.join("store.json"))?;
    let settings = |live: &Path| ["", "traces"].map(|sub| json(&live.join(sub).join("meta.json"))["index_settings"].clone());
    let before = settings(&dir);
    assert!(!before[0]["sort_by_field"].is_null(), "the base has no order in its settings: {before:?}");
    assert_eq!(magpiedb::upgrade::run(&dir, &o)?.kind, "relink");
    assert_eq!(settings(&dir.join(GEN)), before, "the relink changed the settings of an index");
    // The store goes on with that order: a new segment is sorted, also when the caller leaves the option out.
    let st = Store::open(&dir, opts("clean"))?;
    assert!(answers(&st)? == want, "the answers after the relink");
    st.write((0..40).map(|i| new_span(&format!("n{}", i % 4), i, "pelicanword")).collect::<Vec<Span>>())?;
    st.commit()?;
    assert_eq!(st.count(&Filter::default())?, 80);
    st.close()?;
    assert_eq!(settings(&dir.join(GEN)), before, "after a commit");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
