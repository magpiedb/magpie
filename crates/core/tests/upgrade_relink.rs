//! The step from format 14 (releases 0.1.0 to 0.4.0) to format 15 (release 0.5.0, the tight pack) is a RELINK
//! (docs/DESIGN-UPGRADE.md B6, `upgrade::STEPS`, D-pack-fs-1): the files of the store get a second name in the new
//! generation folder, under a `meta.json` with the schema of this build. No span is read or written.
//!
//! This file is the proof that the kind is right, on the stores that 0.4.0 left (`testdata/stores/v14-*`):
//!
//! - what our Tantivy does with a column that a segment does not have (read, not assumed);
//! - no segment file is written, and with no hard links every file is a copy with the same bytes;
//! - packs, deletes, a purge and merges of old with new segments work on segments of format 14;
//! - a kill after each step leaves a store that opens with every accepted write;
//! - what the relink refuses.
//!
//! The answers of each fixture after the step, the undo byte for byte and the finalize are in `fixtures_more.rs`.
//! A build with the test feature `test-next-format` (format 16) upgrades a store of 14 by a rebuild: not this file.
//!
//! `cargo test --release -p magpiedb --test upgrade_relink`
#![cfg(not(feature = "test-next-format"))]

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::{testing, Durability, Filter, Options, Result, Span, Store, Text, Upgrade};

mod folder;
mod more_maker;
use folder::{changes, copy_dir, files};
use more_maker::{answers, CASES};

/// The switches of an upgrade are for the whole process (`UPGRADE_NO_LINKS`, the counters): one test at a time.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn fixture(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores").join(format!("v14-{case}"))
}

fn copy_of(case: &str, tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-relink-{tag}-{case}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    copy_dir(&fixture(case), &d);
    d
}

fn opts(case: &str) -> Options {
    Options { commit_interval: None, durability: if case == "nolog" { Durability::None } else { Durability::Os }, pieces: case == "nolog" || case == "pieces", ..Options::default() }
}

fn want(case: &str) -> (String, String) {
    (std::fs::read_to_string(fixture(case).join("expected.jsonl")).unwrap(), std::fs::read_to_string(fixture(case).join("expected-traces.jsonl")).unwrap())
}

fn all_cases() -> Vec<&'static str> {
    ["clean", "damaged"].into_iter().chain(CASES).collect()
}

const GEN: &str = "gen-0000000002";

/// The segment files of an index folder (a name of 32 hex digits and an ending).
fn segment_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.len() > 33 && n.as_bytes()[32] == b'.').collect();
    names.sort();
    names
}

#[cfg(unix)]
fn one_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (std::fs::metadata(a).unwrap(), std::fs::metadata(b).unwrap());
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// WHAT TANTIVY DOES, read from the files of a store that 0.4.0 left and this build linked: a segment of format 14
/// has no column of the two new fields. The strict read of Tantivy (`fast_fields().u64`) is an ERROR for it, the
/// optional read (`column_opt`) says "no column", and a term of an old field is found as before. So every reader of
/// the two columns in the engine goes through `packs::column`; one strict read left in the engine fails the other
/// tests of this file.
#[test]
fn a_segment_of_format_14_has_neither_pack_column() -> Result<()> {
    let _one = one();
    for case in ["clean", "pieces"] {
        let dir = copy_of(case, "columns");
        magpiedb::upgrade::run(&dir, &opts(case))?;
        let index = magpiedb::internals::open_index(&dir)?;
        let names: Vec<String> = index.schema().fields().map(|(_, e)| e.name().to_string()).collect();
        assert_eq!(&names[names.len() - 2..], ["pk_pack", "pk_row"], "{case}: the two new fields are the last of the schema");
        // The fields before them are the schema that the store of 14 had, in its order.
        let old: serde_json::Value = serde_json::from_slice(&std::fs::read(fixture(case).join("meta.json"))?).unwrap();
        let old: Vec<&str> = old["schema"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(names[..names.len() - 2].iter().map(String::as_str).collect::<Vec<_>>(), old, "{case}");
        let searcher = index.reader()?.searcher();
        assert!(!searcher.segment_readers().is_empty());
        for seg in searcher.segment_readers() {
            for name in ["pk_pack", "pk_row"] {
                let strict = seg.fast_fields().u64(name);
                assert!(strict.is_err(), "{case}: the strict read of {name} of a segment of format 14 gave a column");
                assert!(strict.err().unwrap().to_string().contains("is missing or is not configured as a fast field"), "{case}");
                assert!(seg.fast_fields().column_opt::<u64>(name)?.is_none(), "{case}: the optional read of {name}");
            }
            // A column and the words of format 14 are read under their old numbers.
            assert_eq!(seg.fast_fields().u64("doc_type")?.values.num_vals(), seg.max_doc(), "{case}");
        }
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// The relink writes no segment file. Each segment file of the new generation is the file of the old store under a
/// second name (one file on the disk), so the upgrade needs no room for the store a second time, and its work does
/// not grow with the text of the store. The two `meta.json` are new: the schema and the number of this build, the
/// segments, the opstamp and every other value of the commit as they were.
#[cfg(unix)]
#[test]
fn a_relink_gives_each_file_a_second_name_and_writes_no_segment() -> Result<()> {
    let _one = one();
    for case in all_cases() {
        let dir = copy_of(case, "links");
        testing::UPGRADE_LINKS.iter().for_each(|n| n.store(0, Relaxed));
        let report = magpiedb::upgrade::run(&dir, &opts(case))?;
        assert_eq!((report.kind.as_str(), report.from, report.to), ("relink", 14, 15), "{case}");
        assert_eq!(report.steps[..4], ["inspect", "prepare", "link", "verify"], "{case}: {:?}", report.steps);
        let named = |d: &Path| -> Vec<String> {
            let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("meta.json")).unwrap()).unwrap();
            meta["segments"].as_array().unwrap().iter().map(|s| s["segment_id"].as_str().unwrap().replace('-', "")).collect()
        };
        let mut links = 0;
        for sub in ["", "traces"] {
            let (old, new) = (dir.join(sub), dir.join(GEN).join(sub));
            // A source that stopped between its two commits is linked as it is; the open after it repaired it and
            // may have merged, so only the files that both folders still have are compared.
            for name in segment_files(&new) {
                if old.join(&name).exists() && named(&old).iter().any(|id| name.starts_with(id)) {
                    assert!(one_file(&old.join(&name), &new.join(&name)), "{case}: {sub}/{name} is a second file, not a second name");
                    links += 1;
                }
            }
        }
        assert!(links > 0, "{case}");
        assert!(testing::UPGRADE_LINKS[0].load(Relaxed) >= links && testing::UPGRADE_LINKS[1].load(Relaxed) == 0, "{case}: {links} {:?}", testing::UPGRADE_LINKS);
        // The commit of the new generation: this build's number, and the write-log number of the source or later
        // (the open applied the tail).
        let payload = |d: &Path| -> serde_json::Value {
            let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("meta.json")).unwrap()).unwrap();
            serde_json::from_str(meta["payload"].as_str().unwrap()).unwrap()
        };
        let (old, new) = (payload(&dir), payload(&dir.join(GEN)));
        assert_eq!((old["schema_version"].as_u64(), new["schema_version"].as_u64(), new["format"].as_str()), (Some(14), Some(15), Some("magpie")), "{case}");
        assert!(new["wal_seq"].as_u64() >= old["wal_seq"].as_u64() && new["next_piece"].as_u64() >= old["next_piece"].as_u64(), "{case}: {old} {new}");
        assert!(new.get("packs").is_none() && new.get("next_pack").is_none(), "{case}: a store with no pack names none: {new}");
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// A volume that makes no hard link: every file is a copy with the bytes of its source, flushed, and the answers are
/// the same. With too little room for the copies the upgrade is refused before a byte, and says why.
#[test]
fn a_volume_with_no_hard_links_gets_copies() -> Result<()> {
    let _one = one();
    for case in ["damaged", "pieces"] {
        let dir = copy_of(case, "copies");
        let before = files(&dir);
        testing::UPGRADE_NO_LINKS.store(true, Relaxed);
        // No room for the copies: 64 KiB are free, the copies need more, and the relink itself would have had room.
        let fixed = Options { min_free_bytes: Some(0), ..opts(case) };
        testing::FREE_BYTES.set(Some((1 << 20) + (64 << 10)));
        let refused = magpiedb::upgrade::run(&dir, &fixed);
        testing::FREE_BYTES.set(None);
        let words = refused.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(words.contains("DISK_FULL") && words.contains("must copy") && words.contains("the volume makes no hard link") && words.contains("Nothing was changed"), "{case}: {words}");
        assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "{case}: the refused upgrade changed the folder");
        // With room.
        testing::UPGRADE_LINKS.iter().for_each(|n| n.store(0, Relaxed));
        let report = magpiedb::upgrade::run(&dir, &opts(case));
        testing::UPGRADE_NO_LINKS.store(false, Relaxed);
        let report = report?;
        assert_eq!(report.kind, "relink");
        assert!(testing::UPGRADE_LINKS[0].load(Relaxed) == 0 && testing::UPGRADE_LINKS[1].load(Relaxed) > 0, "{case}: {:?}", testing::UPGRADE_LINKS);
        let st = Store::open(&dir, Options { read_only: true, ..opts(case) })?;
        assert!(answers(&st)? == want(case), "{case}: the answers of a store of copies");
        drop(st);
        // The old files are not touched, and an undo gives the fixture back.
        magpiedb::upgrade::undo(&dir, false)?;
        assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "{case}: after the undo");
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// `check` on a volume that makes no hard link asks for the room of the copies (R2 of the review of the format step), and
/// the upgrade then asks for the same bytes. On a volume that may make links it says that number too, next to the room of
/// a relink. It makes no file to find out.
#[test]
fn check_says_the_room_of_the_copies() -> Result<()> {
    let _one = one();
    for case in ["damaged", "pieces", "tail-filter"] {
        let dir = copy_of(case, "check-copies");
        let before = files(&dir);
        let o = Options { min_free_bytes: Some(12_345), ..opts(case) };
        let free = |bytes: Option<u64>| testing::FREE_BYTES.set(bytes);
        let links = magpiedb::upgrade::check(&dir, &o)?;
        free(Some((1 << 20) + 3 * links.tail_bytes + 12_345)); // the room of a relink, and not a byte more
        testing::UPGRADE_NO_LINKS.store(true, Relaxed);
        let copies = magpiedb::upgrade::check(&dir, &o);
        free(None);
        testing::UPGRADE_NO_LINKS.store(false, Relaxed);
        let copies = copies?;
        if links.need_bytes.is_none() {
            return Ok(()); // the volume gives no numbers
        }
        assert!(!copies.enough_room, "{case}: no hard links and no room for copies, and the check says enough room: {copies:?}");
        assert_eq!(links.need_bytes, Some((1 << 20) + 3 * links.tail_bytes + 12_345), "{case}");
        assert_eq!((copies.need_bytes, links.need_bytes_with_copies), (copies.need_bytes_with_copies, copies.need_bytes), "{case}");
        let need = copies.need_bytes.unwrap();
        // The upgrade asks for that number: one byte less is refused, and with it the upgrade runs.
        testing::UPGRADE_NO_LINKS.store(true, Relaxed);
        free(Some(need - 1));
        let refused = magpiedb::upgrade::run(&dir, &o);
        let unchanged = changes(&before, &files(&dir));
        free(Some(need));
        let done = magpiedb::upgrade::run(&dir, &o);
        free(None);
        testing::UPGRADE_NO_LINKS.store(false, Relaxed);
        assert!(refused.err().is_some_and(|e| e.to_string().contains("must copy")), "{case}");
        assert_eq!(unchanged, Vec::<String>::new(), "{case}: a check and a refused upgrade changed the folder");
        assert_eq!(done?.kind, "relink", "{case}");
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// The check of a relink compares each file of the new generation with its source, and the list of segments of each
/// index with the list of the source. A copy with one wrong byte, and a list with one segment less (two test
/// switches), are found before the record moves: the upgrade fails, says what differs, and the folder is the folder
/// of before.
#[test]
fn a_generation_that_is_not_its_source_stops_the_upgrade() -> Result<()> {
    let _one = one();
    for (wrong, words) in [(1, "is not the file"), (2, "does not name the segments of the source")] {
        let dir = copy_of("clean", &format!("wrong-{wrong}"));
        let before = files(&dir);
        testing::UPGRADE_NO_LINKS.store(wrong == 1, Relaxed);
        testing::UPGRADE_LINK_WRONG.store(wrong, Relaxed);
        let failed = magpiedb::upgrade::run(&dir, &opts("clean"));
        testing::UPGRADE_LINK_WRONG.store(0, Relaxed);
        testing::UPGRADE_NO_LINKS.store(false, Relaxed);
        let e = failed.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(e.contains(words) && e.contains("nothing of it was changed"), "switch {wrong}: {e}");
        assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "switch {wrong}: the failed upgrade changed the folder");
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// The room that a relink asks for (B15): 1 MiB for its own files, three times the write log, and the reserve. Not
/// the room of a rebuild (two times the files of the store).
#[test]
fn a_relink_asks_for_little_room() -> Result<()> {
    let _one = one();
    for case in ["clean", "tail-filter"] {
        let dir = copy_of(case, "room");
        let c = magpiedb::upgrade::check(&dir, &Options { min_free_bytes: Some(12_345), ..opts(case) })?;
        assert_eq!(c.kind, "relink");
        if let Some(need) = c.need_bytes {
            assert_eq!(need, (1 << 20) + 3 * c.tail_bytes + 12_345, "{case}: {c:?}");
        }
        // A volume with room for that, and not for the store a second time, is enough.
        testing::FREE_BYTES.set(Some((1 << 20) + 3 * c.tail_bytes + 12_345));
        let report = magpiedb::upgrade::run(&dir, &Options { min_free_bytes: Some(12_345), ..opts(case) });
        testing::FREE_BYTES.set(None);
        assert_eq!(report?.kind, "relink", "{case}");
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

fn trace_ids(st: &Store) -> Vec<String> {
    let mut ids: Vec<String> = st.find_traces(&magpiedb::TraceQuery { limit: 10_000, ..Default::default() }).unwrap().traces.into_iter().map(|t| t.trace_id).collect();
    ids.sort();
    ids
}

fn small_shape() -> Shape {
    Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE }
}

fn new_span(trace: &str, i: usize, word: &str) -> Span {
    let mut s = Span::new(trace, format!("{trace}-{i}"), "model_generation", more_maker::T0 + 90 * more_maker::HOUR + i as i64);
    s.input = format!("a new question {i} with the made-up word {word}");
    s.output = format!("a new answer {i} with {word}");
    s
}

/// Segments of format 14 next to segments of format 15, in one store, through the whole life of a store: new
/// writes, a pack of traces whose documents lie in segments of 14, text searches in live spans and in packs,
/// replaces, deletes, a purge (it merges), a merge of EVERY segment into one (old with new, by hand), a rebuild.
/// After each step the spans of the fixture read as the fixture expects, and rule I4 of the packs holds.
#[test]
fn packs_deletes_and_merges_work_on_segments_of_format_14() -> Result<()> {
    let _one = one();
    for case in ["clean", "pieces", "damaged", "apart-drop"] {
        let dir = copy_of(case, "life");
        let o = Options { upgrade: Upgrade::Auto, ..opts(case) };
        let st = Store::open(&dir, o.clone())?;
        let old_answers = answers(&st)?;
        assert!(old_answers == want(case), "{case}: after the upgrade");
        let old_traces = trace_ids(&st);
        assert!(old_traces.len() >= 2, "{case}: {old_traces:?}");
        // What the store holds of the old traces, by the export: the measure of every later step.
        let export_of = |st: &Store| -> Vec<String> {
            let mut lines: Vec<String> = Vec::new();
            for chunk in st.export(&magpiedb::ExportQuery::default()).unwrap() {
                lines.extend(chunk.unwrap().lines().filter(|l| !l.contains(r#""traceId":"new"#)).map(String::from));
            }
            lines.sort();
            lines
        };
        let old_lines = export_of(&st);
        let check = |st: &Store, when: &str| {
            assert!(export_of(st) == old_lines, "{case}: {when}: the spans of the fixture changed");
            testing::pack_rule(st).unwrap_or_else(|e| panic!("{case}: {when}: rule I4: {e}"));
        };

        // 1. New spans next to the old segments, in three commits.
        for c in 0..3 {
            st.write((0..4).map(|i| new_span(&format!("new{c}"), i, "zebrafinch")).collect::<Vec<Span>>())?;
            st.commit()?;
        }
        check(&st, "new writes");
        let words = Filter { text: Some(Text::words("zebrafinch")), ..Default::default() };
        assert_eq!(st.count(&words)?, 12, "{case}");

        // 2. A pack of old traces (their documents are in segments of format 14) and of one new trace.
        let total = st.count(&Filter::default())?;
        let mut packed: Vec<String> = old_traces.iter().take(old_traces.len() / 2).cloned().collect();
        packed.push("new0".into());
        let done = testing::publish_packs(&st, &packed, Some(small_shape()))?;
        assert!(done.rows > 4, "{case}: the pack has rows of old spans and of the new trace: {done:?}");
        assert_eq!(testing::packs(&st).len(), 1, "{case}");
        check(&st, "a pack of old traces");
        assert_eq!((st.count(&Filter::default())?, st.count(&words)?), (total, 12), "{case}: counts with a pack");
        let status = testing::pack_status(&st)?;
        assert!(status.rows_live == u64::from(done.rows) && status.rows_dead == 0, "{case}: {status:?}");

        // 3. A second pack with the rest of the old traces: now every old span is packed.
        let rest: Vec<String> = old_traces.iter().skip(old_traces.len() / 2).cloned().collect();
        testing::publish_packs(&st, &rest, Some(small_shape()))?;
        check(&st, "every old trace packed");

        // 4. A packed old span is replaced, an old trace and a new trace are deleted, and a purge writes again what
        // holds deleted documents and makes the packs again.
        let gone = old_traces[0].clone();
        st.delete_trace(&gone)?;
        st.delete_trace("new1")?;
        st.commit()?;
        st.purge_deleted()?;
        testing::pack_rule(&st).unwrap_or_else(|e| panic!("{case}: after the purge: rule I4: {e}"));
        let without = |lines: &[String]| lines.iter().filter(|l| !l.contains(&format!(r#""traceId":"{gone}""#))).cloned().collect::<Vec<_>>();
        assert!(export_of(&st) == without(&old_lines), "{case}: after the delete and the purge");
        assert_eq!(st.count(&words)?, 8, "{case}");
        st.close()?;

        // 5. Every segment of the span index into ONE, by hand: segments that came from format 14, the segments of
        // the packed facts and the new ones. Then the store opens and answers the same.
        {
            let lock = magpiedb::internals::writer_lock(&dir)?;
            let index = magpiedb::internals::open_index(&dir)?;
            let ids = index.searchable_segment_ids()?;
            if ids.len() > 1 {
                let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 20 << 20)?;
                w.merge(&ids).wait()?;
                w.wait_merging_threads()?;
            }
            assert_eq!(magpiedb::internals::open_index(&dir)?.searchable_segment_ids()?.len(), 1, "{case}");
            drop(lock);
        }
        let st = Store::open(&dir, o.clone())?;
        assert!(export_of(&st) == without(&old_lines), "{case}: after a merge of every segment");
        testing::pack_rule(&st).unwrap_or_else(|e| panic!("{case}: after the merge: rule I4: {e}"));
        assert_eq!(st.count(&words)?, 8, "{case}");
        st.close()?;

        // 6. A rebuild of the upgraded store reads every span, the packed ones from their packs.
        magpiedb::upgrade::finalize(&dir)?;
        magpiedb::upgrade::rebuild_same(&dir, &o)?;
        let st = Store::open(&dir, o)?;
        assert!(export_of(&st) == without(&old_lines), "{case}: after a rebuild");
        st.close()?;
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// The child of the kill test: an upgrade that aborts its process right after one step.
#[test]
fn relink_child() -> Result<()> {
    let Ok(job) = std::env::var("MAGPIE_RELINK_CHILD") else { return Ok(()) };
    let [dir, case, step, auto]: [&str; 4] = job.split('|').collect::<Vec<_>>().try_into().unwrap();
    testing::GEN_LAYOUT.set(0);
    testing::UPGRADE_ABORT_AT.store(step.parse().unwrap(), Relaxed);
    if auto == "auto" {
        Store::open(dir, Options { upgrade: Upgrade::Auto, ..opts(case) })?.close()?;
    } else {
        magpiedb::upgrade::run(dir, &opts(case))?;
    }
    unreachable!("the upgrade did not stop the process at step {step}");
}

fn killed(dir: &Path, case: &str, step: usize, auto: bool) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["relink_child", "--exact", "--test-threads=1", "--nocapture"])
        .env("MAGPIE_RELINK_CHILD", format!("{}|{case}|{step}|{}", dir.display(), if auto { "auto" } else { "run" }))
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && !err.contains("panicked"), "{case}, step {step}: the child did not stop by its abort:\n{err}");
}

/// The steps of a whole relink, by name.
const STEPS: [&str; 14] = [
    "inspect",
    "prepare",
    "link",
    "verify",
    "copy-tail",
    "recover",
    "publish-flush-files",
    "publish-flush-traces-folder",
    "publish-flush-log-folder",
    "publish-flush-generation-folder",
    "publish-flush-store-folder",
    "publish-write-temporary-record",
    "publish-rename-record",
    "publish-flush-store-folder-again",
];
/// The number of the step that makes the new generation the store.
const RENAME: usize = 13;

/// A kill (the process ends, nothing is cleaned up) after each step of the relink, on the store that stopped between
/// its two commits with a tail and a cut record (`damaged`), on the one with a delete by filter in its tail, and on
/// one with pieces. Before the rename the folder is the store of format 14, byte for byte but for what the upgrade
/// left in its own new folder, and 0.4.0 would open it. From the rename on it is the new generation. In both cases
/// the next open (with the upgrade) gives every expected answer, and leaves one generation.
#[test]
fn a_kill_at_every_step_of_a_relink_leaves_a_store_that_opens() -> Result<()> {
    let _one = one();
    for case in ["damaged", "tail-filter", "pieces"] {
        let whole = copy_of(case, "kill-none");
        assert_eq!(magpiedb::upgrade::run(&whole, &opts(case))?.steps, STEPS, "{case}");
        std::fs::remove_dir_all(&whole)?;
        for (k, name) in (1..=STEPS.len()).zip(STEPS) {
            let dir = copy_of(case, &format!("kill-{k}"));
            let before = files(&dir);
            killed(&dir, case, k, false);
            let record = std::fs::read_to_string(dir.join("store.json"))?;
            if k < RENAME {
                assert_eq!(record, r#"{"format":"magpie-store","compat":14}"#, "{case}, step {k} ({name})");
                // The store of 14 is whole: no file of it changed or went. (What is new is the folder of the
                // upgrade, its files, and a temporary record.)
                let old: Vec<String> = changes(&before, &files(&dir)).into_iter().filter(|c| !c.contains(GEN) && !c.contains(".store.json.tmp") && !c.contains(".magpie-upgrade-starts")).collect();
                assert_eq!(old, Vec::<String>::new(), "{case}, step {k} ({name}): the kill changed the store of format 14");
                // With no word about an upgrade it is still refused, and nothing changes.
                assert!(matches!(Store::open(&dir, opts(case)), Err(magpiedb::Error::NeedsUpgrade { from: 14, to: 15, kind: "relink", .. })), "{case}, step {k} ({name})");
            } else {
                assert_eq!(record, r#"{"format":"magpie-store","compat":15,"generation":2}"#, "{case}, step {k} ({name})");
            }
            let st = Store::open(&dir, Options { upgrade: Upgrade::Auto, ..opts(case) })?;
            assert!(answers(&st)? == want(case), "{case}, step {k} ({name}): the answers after the kill");
            st.close()?;
            let gens: Vec<String> = std::fs::read_dir(&dir)?.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("gen-")).collect();
            assert_eq!(gens, [GEN], "{case}, step {k} ({name})");
            assert!(!dir.join(".store.json.tmp").exists() || k == RENAME - 1, "{case}, step {k} ({name}): a temporary record");
            std::fs::remove_dir_all(&dir)?;
        }
        // The same for the upgrade of an open (`Auto`), which also removes the old files after the rename: a kill
        // in that removal too.
        for k in [3, 6, 13, 14, 15, 16, 17] {
            let dir = copy_of(case, &format!("kill-auto-{k}"));
            killed(&dir, case, k, true);
            let st = Store::open(&dir, Options { upgrade: Upgrade::Auto, ..opts(case) })?;
            assert!(answers(&st)? == want(case), "{case}, step {k} of an upgrade at an open: the answers after the kill");
            st.close()?;
            let left: Vec<String> = std::fs::read_dir(&dir)?.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| ![".magpie-writer.lock", "store.json", GEN, "expected.jsonl", "expected-traces.jsonl", "seed.json"].contains(&n.as_str())).collect();
            assert!(left.is_empty(), "{case}, step {k} of an upgrade at an open: old files are left: {left:?}");
            std::fs::remove_dir_all(&dir)?;
        }
    }
    Ok(())
}

/// The relink takes only a store whose schema is the start of the schema of this build, field for field (C5 of
/// B6). A store of format 14 with one option of one field changed (a file made by hand: no release wrote it) is
/// refused before the record moves, and the folder is the folder of before.
#[test]
fn a_schema_that_is_not_the_start_of_ours_is_not_linked() -> Result<()> {
    let _one = one();
    let dir = copy_of("clean", "schema");
    let meta = dir.join("meta.json");
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta)?).unwrap();
    let field = m["schema"].as_array_mut().unwrap().iter_mut().find(|f| f["name"] == "duration_ms").expect("the field");
    field["options"]["stored"] = true.into();
    std::fs::write(&meta, serde_json::to_vec_pretty(&m).unwrap())?;
    let before = files(&dir);
    let e = magpiedb::upgrade::run(&dir, &opts("clean")).unwrap_err().to_string();
    assert!(e.contains("is not the start of the schema of this build") && e.contains("Nothing was changed"), "{e}");
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new(), "the refused upgrade changed the folder");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// After the relink a file of the old copy and a file of the new generation are one file on the disk. A finalize
/// removes the old names and the store reads on; an undo removes the new names and the old store is whole. And the
/// first merge of the new store removes a linked file from the new generation only (the list of managed files names
/// it): the old copy keeps its name, until the finalize.
#[cfg(unix)]
#[test]
fn the_old_copy_and_the_new_generation_share_files_safely() -> Result<()> {
    let _one = one();
    let case = "pieces";
    // Finalize.
    let dir = copy_of(case, "share-finalize");
    let before = files(&dir);
    magpiedb::upgrade::run(&dir, &opts(case))?;
    let report = magpiedb::upgrade::finalize(&dir)?;
    assert!(report.old_copy_bytes > 0, "{report:?}");
    assert!(segment_files(&dir).is_empty() && !dir.join("meta.json").exists() && !dir.join("traces").exists(), "old files after the finalize");
    let st = Store::open(&dir, opts(case))?;
    assert!(answers(&st)? == want(case), "after the finalize");
    st.close()?;
    std::fs::remove_dir_all(&dir)?;

    // A merge in the new generation, with the old copy kept: every segment of the span index into one, by hand.
    // (Not a purge: `purge_deleted` removes the old copy first, it holds the deleted text.)
    let dir = copy_of(case, "share-merge");
    magpiedb::upgrade::run(&dir, &opts(case))?;
    let linked: Vec<String> = segment_files(&dir).into_iter().filter(|n| dir.join(GEN).join(n).exists()).collect();
    assert!(!linked.is_empty() && linked.len() == segment_files(&dir).len(), "{linked:?}");
    {
        let lock = magpiedb::internals::writer_lock(&dir)?;
        let index = magpiedb::internals::open_index(&dir)?;
        let ids = index.searchable_segment_ids()?;
        assert!(ids.len() > 1, "the fixture has one segment: nothing to merge");
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 20 << 20)?;
        w.merge(&ids).wait()?;
        w.garbage_collect_files().wait()?;
        w.wait_merging_threads()?;
        drop(lock);
    }
    let linked_then: Vec<String> = segment_files(&dir).into_iter().filter(|n| dir.join(GEN).join(n).exists()).collect();
    assert!(linked_then.is_empty(), "the merge of the new store left linked files in the new generation: {linked_then:?}; managed {}", std::fs::read_to_string(dir.join(GEN).join(".managed.json")).unwrap());
    let st = Store::open(&dir, opts(case))?;
    assert!(answers(&st)? == want(case), "after a merge of every segment");
    st.close()?;
    // The old copy: every file of the fixture, with its bytes.
    let old: Vec<String> = changes(&before, &files(&dir)).into_iter().filter(|c| !c.contains(GEN) && !c.contains("store.json")).collect();
    assert_eq!(old, Vec::<String>::new(), "a merge of the new store changed the old copy");
    // And the undo gives the store of 14 back, byte for byte.
    magpiedb::upgrade::undo(&dir, false)?;
    assert_eq!(changes(&before, &files(&dir)), Vec::<String>::new());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
