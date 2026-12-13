//! The five more fixtures of format 14 (`testdata/stores/v14-apart-drop`, `-apart-delete`, `-nolog`, `-pieces`,
//! `-tail-filter`; docs/DESIGN-UPGRADE.md B12, gate N), and the tests of every release fixture under the upgrade in
//! place. The maker is `more_maker/mod.rs`: the fixtures were made by the code of the tag `v0.1.0`, so the build
//! that wrote them is the build that users have. Their expected files are what that build answers after a normal
//! open.
//!
//! In a build of format 14 (every build without the test feature `test-next-format`): each fixture opens and
//! gives its expected answers. In a build with the feature (format 15): each fixture needs the upgrade, and the
//! tests below run it. The command of that build: docs/agents/commands.md, "Upgrade in place".

use std::path::{Path, PathBuf};

use magpiedb::{testing, Error, Options, Result, Store, Upgrade};

mod folder;
mod more_maker;
use folder::{changes, copy_dir, files};
use more_maker::{answers, CASES};

/// This build has the test format 15: a fixture of format 14 needs the upgrade.
const NEXT: bool = testing::NEXT_FORMAT;

fn fixture(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores").join(format!("v14-{case}"))
}

/// A copy of a fixture in a new folder. Never in the generation layout of a test run: a fixture is a store as a
/// release left it.
fn copy_of(case: &str, tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-fixtures-more-{tag}-{case}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    copy_dir(&fixture(case), &d);
    d
}

fn opts(case: &str) -> Options {
    Options { commit_interval: None, durability: if case == "nolog" { magpiedb::Durability::None } else { magpiedb::Durability::Os }, pieces: case == "nolog" || case == "pieces", ..Options::default() }
}

fn want(case: &str) -> (String, String) {
    (std::fs::read_to_string(fixture(case).join("expected.jsonl")).unwrap(), std::fs::read_to_string(fixture(case).join("expected-traces.jsonl")).unwrap())
}

/// `next` of the seed: the live spans with the attribute for which format 15 sets its column. 0 for the two first
/// fixtures of the release (no span of them has it).
fn seed_next(case: &str) -> u64 {
    let seed: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(fixture(case).join("seed.json")).unwrap()).unwrap();
    seed["next"].as_u64().unwrap_or(0)
}

fn all_cases() -> Vec<&'static str> {
    ["clean", "damaged"].into_iter().chain(CASES).collect()
}

/// The child process of the maker.
#[test]
fn more_child() -> Result<()> {
    more_maker::child()
}

/// The tool, for the code of the tag (see the top): makes the fixtures into `MAGPIE_FIXTURES_OUT`. Not a test.
#[test]
#[ignore]
fn make_more_fixtures() -> Result<()> {
    more_maker::make(Path::new(&std::env::var("MAGPIE_FIXTURES_OUT").expect("MAGPIE_FIXTURES_OUT=<a new folder>")))
}

/// EVERY LATER BUILD MUST PASS THIS. Each of the five fixtures, on a copy: an open for writing gives every expected
/// span, score and trace. In a build of a later format, with `Upgrade::Auto`: the open upgrades in place first,
/// removes the old files, and every span with the test attribute has the new column.
#[test]
fn a_later_build_keeps_the_more_fixtures() -> Result<()> {
    for case in CASES {
        let copy = copy_of(case, "keep");
        let st = Store::open(&copy, Options { upgrade: if NEXT { Upgrade::Auto } else { Upgrade::Never }, ..opts(case) }).unwrap_or_else(|e| panic!("{case}: the fixture does not open: {e}"));
        let got = answers(&st)?;
        assert!(got == want(case), "{case}: the answers are not the expected ones:\n{}\n{}", got.0, got.1);
        if NEXT {
            assert_eq!(testing::x_next_count(&st)?, seed_next(case), "{case}: spans with the column of the new format");
            assert!(seed_next(case) > 0, "{case}: the fixture has no span with the test attribute");
        }
        st.close()?;
        if NEXT {
            // `Auto` keeps no old copy: the store folder holds the record, the lock and the generation.
            let left: Vec<String> = std::fs::read_dir(&copy)?.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| ![".magpie-writer.lock", "store.json", "gen-0000000002", "expected.jsonl", "expected-traces.jsonl", "seed.json"].contains(&n.as_str())).collect();
            assert!(left.is_empty(), "{case}: old files after an upgrade at the open: {left:?}");
            assert_eq!(std::fs::read_to_string(copy.join("store.json"))?, format!(r#"{{"format":"magpie-store","compat":{},"generation":2}}"#, magpiedb::internals::SCHEMA_VERSION));
        }
        std::fs::remove_dir_all(&copy)?;
    }
    Ok(())
}

/// The upgrade with no old copy removes the old files itself, before any open. (An open with `Auto` removes what
/// such an upgrade left when it stopped, `finish_auto`: so the test above passes also when the upgrade removes
/// nothing. A planted bug showed it.)
#[test]
fn an_upgrade_with_no_old_copy_leaves_no_old_file() -> Result<()> {
    if !NEXT {
        return Ok(());
    }
    for case in CASES {
        let copy = copy_of(case, "no-old");
        let report = magpiedb::upgrade::run_with(&copy, &opts(case), false, &magpiedb::upgrade::UpgradeProgress::new())?;
        assert_eq!(report.old_copy_bytes, 0, "{case}: {report:?}");
        let left: Vec<String> = std::fs::read_dir(&copy)?.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| ![".magpie-writer.lock", "store.json", "gen-0000000002", "expected.jsonl", "expected-traces.jsonl", "seed.json"].contains(&n.as_str())).collect();
        assert!(left.is_empty(), "{case}: old files after an upgrade with no old copy, before any open: {left:?}");
        std::fs::remove_dir_all(&copy)?;
    }
    Ok(())
}

/// A build of a later format and a store of format 14, with no word of the caller about an upgrade (`Never`, the
/// default): every open is `Error::NeedsUpgrade` with both numbers and the kind, and not one byte of the folder
/// changes. A read-only open with `Auto` too: a read-only open never upgrades.
#[test]
fn with_never_a_release_fixture_needs_an_upgrade_and_no_byte_changes() -> Result<()> {
    if !NEXT {
        return Ok(());
    }
    for case in all_cases() {
        let copy = copy_of(case, "never");
        let before = files(&copy);
        let ways: [(&str, Options); 3] = [
            ("a writer", opts(case)),
            ("a read-only open", Options { read_only: true, ..opts(case) }),
            ("a read-only open with Auto", Options { read_only: true, upgrade: Upgrade::Auto, ..opts(case) }),
        ];
        for (how, o) in ways {
            match Store::open(&copy, o) {
                Err(Error::NeedsUpgrade { from: 14, to: 15, kind: "rebuild", .. }) => {}
                Err(e) => panic!("{case}, {how}: another error: {e}"),
                Ok(_) => panic!("{case}, {how}: the store of format 14 opened"),
            }
            assert_eq!(changes(&before, &files(&copy)), Vec::<String>::new(), "{case}, {how}: the refused open changed the folder");
        }
        let words = Store::open(&copy, opts(case)).err().unwrap().to_string();
        assert!(words.contains("format version 14") && words.contains("format version 15") && words.contains("magpie-server upgrade") && words.contains("Nothing was changed"), "{words}");
        std::fs::remove_dir_all(&copy)?;
    }
    Ok(())
}

/// Each release fixture by the upgrade that a person runs (`upgrade::run`): the answers are the expected ones, the
/// spans with the test attribute have the new column, the old files are not touched, an undo gives the fixture
/// back byte for byte, and after a second upgrade and a finalize the answers are the same.
#[test]
fn each_release_fixture_is_upgraded_in_place() -> Result<()> {
    if !NEXT {
        return Ok(());
    }
    let read = |dir: &Path, case: &str| -> Result<((String, String), u64)> {
        let st = Store::open(dir, Options { read_only: true, ..opts(case) })?;
        Ok((answers(&st)?, testing::x_next_count(&st)?))
    };
    for case in all_cases() {
        let copy = copy_of(case, "run");
        let before = files(&copy);
        let report = magpiedb::upgrade::run(&copy, &opts(case))?;
        assert!((report.from, report.to, report.kind.as_str(), report.generation) == (14, 15, "rebuild", 2) && report.old_copy_bytes > 0, "{case}: {report:?}");
        let apart = match case {
            "apart-drop" => Some("drop"),
            "apart-delete" => Some("delete"),
            "damaged" => Some("plain"),
            _ => None,
        };
        assert_eq!(report.apart.as_deref(), apart, "{case}: {report:?}");
        if case == "tail-filter" {
            assert!(report.tail_records == 2 && report.deletes_by_filter == 1 && report.deletes_not_run == 0, "{report:?}");
        }
        let (got, next) = read(&copy, case)?;
        assert!(got == want(case), "{case}: the answers after the upgrade are not the expected ones:\n{}\n{}", got.0, got.1);
        assert_eq!(next, seed_next(case), "{case}: spans with the column of the new format");
        // The old files: every file of the fixture but the record is there, with its bytes.
        let after = files(&copy);
        let old: Vec<String> = changes(&before, &after).into_iter().filter(|c| !c.contains("gen-0000000002") && !c.contains("store.json")).collect();
        assert_eq!(old, Vec::<String>::new(), "{case}: the upgrade changed old files");
        // An undo: the fixture again, byte for byte.
        let back = magpiedb::upgrade::undo(&copy, false)?;
        assert!((back.from, back.to, back.writes_lost) == (15, 14, 0), "{case}: {back:?}");
        assert_eq!(changes(&before, &files(&copy)), Vec::<String>::new(), "{case}: after the undo the folder is not the fixture");
        // Again, and the finalize.
        magpiedb::upgrade::run(&copy, &opts(case))?;
        magpiedb::upgrade::finalize(&copy)?;
        let (got, next) = read(&copy, case)?;
        assert!(got == want(case) && next == seed_next(case), "{case}: the answers after the second upgrade and the finalize");
        // A writer of the upgraded store.
        let st = Store::open(&copy, opts(case))?;
        assert!(answers(&st)? == want(case), "{case}: a writer of the upgraded store");
        st.close()?;
        std::fs::remove_dir_all(&copy)?;
    }
    Ok(())
}

/// `v14-tail-filter` and a step that changes what a query means (B7): the delete by filter of the tail, which
/// matches, is NOT run: its traces are there, the record after it is applied, the report counts it, and the log of
/// the new generation has no word of the filter. (Without the change the delete runs: the expected file, above.)
#[test]
fn a_delete_by_filter_in_the_tail_of_a_fixture_is_not_run_when_queries_change() -> Result<()> {
    if !NEXT {
        return Ok(());
    }
    let copy = copy_of("tail-filter", "queries");
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let (log2, gen) = (log.clone(), copy.join("gen-0000000002"));
    testing::UPGRADE_HOOK.with_borrow_mut(|h| {
        *h = Some(std::rc::Rc::new(move |step: &str| {
            if step == "recover" {
                for e in std::fs::read_dir(gen.join("wal")).unwrap() {
                    log2.borrow_mut().extend(std::fs::read(e.unwrap().path()).unwrap());
                }
            }
        }))
    });
    testing::QUERIES_CHANGE.set(true);
    let report = magpiedb::upgrade::run(&copy, &opts("tail-filter"));
    testing::QUERIES_CHANGE.set(false);
    testing::UPGRADE_HOOK.with_borrow_mut(|h| *h = None);
    let report = report?;
    assert!(report.deletes_not_run == 1 && report.tail_records == 2, "{report:?}");
    let has = |text: &str| log.borrow().windows(text.len()).any(|w| w == text.as_bytes());
    assert!(has(r#"{"Delete":{"traceIds":[]}}"#) && has("m12") && !has(r#""Delete":{"filter""#), "the log of the new generation");
    let st = Store::open(&copy, Options { read_only: true, ..opts("tail-filter") })?;
    let got = answers(&st)?.0;
    // The traces of the service that the filter names (m00, m03) are there, and the spans after the delete (m12);
    // the expected file (the delete ran) has m12 and not m00.
    assert!(got.contains(r#""traceId":"m00""#) && got.contains(r#""traceId":"m03""#) && got.contains(r#""traceId":"m12""#), "the delete of the tail ran:\n{got}");
    assert!(!want("tail-filter").0.contains(r#""traceId":"m00""#) && want("tail-filter").0.contains(r#""traceId":"m12""#), "the fixture is not what the test says");
    drop(st);
    std::fs::remove_dir_all(&copy)?;
    Ok(())
}

/// A store whose record says format 14 and whose commit payload says another number is not a source of an
/// upgrade: it is refused before the first byte, and nothing changes.
#[test]
fn a_store_of_two_numbers_is_not_upgraded() -> Result<()> {
    if !NEXT {
        return Ok(());
    }
    let copy = copy_of("clean", "two-numbers");
    let meta = copy.join("traces").join("meta.json");
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta)?).unwrap();
    let mut p: serde_json::Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
    p["schema_version"] = 13.into();
    m["payload"] = p.to_string().into();
    std::fs::write(&meta, serde_json::to_vec(&m).unwrap())?;
    let before = files(&copy);
    let e = magpiedb::upgrade::run(&copy, &opts("clean")).unwrap_err().to_string();
    assert!(e.contains("format version 13") && e.contains("format version 14") && e.contains("two formats"), "{e}");
    assert_eq!(changes(&before, &files(&copy)), Vec::<String>::new(), "the refused upgrade changed the folder");
    std::fs::remove_dir_all(&copy)?;
    Ok(())
}

/// `upgrade::check` of a store of format 14: the numbers of the upgrade, and no file made or changed (it holds no
/// lock: the lock file of the fixture is not touched either).
#[test]
fn check_of_a_release_fixture_only_reads() -> Result<()> {
    if !NEXT {
        return Ok(());
    }
    for case in all_cases() {
        let copy = copy_of(case, "check");
        let before = files(&copy);
        let c = magpiedb::upgrade::check(&copy, &opts(case))?;
        assert_eq!((c.from, c.to, c.needed, c.kind.as_str(), c.generation, c.old_copy_bytes), (14, 15, true, "rebuild", 1, 0), "{case}");
        assert!(c.source_bytes > 0 && c.need_bytes.is_some_and(|n| n > c.source_bytes) && c.enough_room && c.leftovers.is_empty(), "{case}: {c:?}");
        assert_eq!(changes(&before, &files(&copy)), Vec::<String>::new(), "{case}: check changed the folder");
        // With no room, the check says so and the upgrade is refused before a byte.
        testing::FREE_BYTES.set(Some(4096));
        let c = magpiedb::upgrade::check(&copy, &opts(case));
        let e = magpiedb::upgrade::run(&copy, &opts(case));
        testing::FREE_BYTES.set(None);
        assert!(!c?.enough_room && e.unwrap_err().to_string().contains("DISK_FULL"), "{case}");
        assert_eq!(changes(&before, &files(&copy)), Vec::<String>::new(), "{case}: an upgrade with no room changed the folder");
        std::fs::remove_dir_all(&copy)?;
    }
    Ok(())
}

/// A log sink that keeps only the number of its last record.
#[derive(Default)]
struct Last(std::sync::Mutex<Option<u64>>);

impl magpiedb::LogSink for Last {
    fn start(&self) -> std::io::Result<magpiedb::SinkHolds> {
        Ok(self.0.lock().unwrap().map_or(magpiedb::SinkHolds::Nothing, magpiedb::SinkHolds::UpTo))
    }
    fn keep(&self, _first: u64, last: u64, _records: &magpiedb::LogRecords<'_>) -> std::io::Result<()> {
        *self.0.lock().unwrap() = Some(last);
        Ok(())
    }
}

/// An undo that loses writes and goes back to ANOTHER format (gate C, the third must of the sink): the copy of
/// the sink holds records of format 15, and the store has format 14 again. The refusal names the one way out (a
/// new backup and a new, empty copy) and says that a restore from the copy is wrong. A new copy is taken.
#[test]
fn after_an_undo_to_another_format_a_restore_from_the_copy_is_refused() -> Result<()> {
    if !NEXT {
        return Ok(());
    }
    let copy = copy_of("tail-filter", "undo-format");
    let sink = std::sync::Arc::new(Last::default());
    let with_sink = || Options { log_sink: Some(sink.clone() as std::sync::Arc<dyn magpiedb::LogSink>), ..opts("tail-filter") };
    let before = files(&copy);
    magpiedb::upgrade::run(&copy, &with_sink())?;
    let st = Store::open(&copy, with_sink())?;
    st.write(vec![magpiedb::Span::new("after", "s", "llm_call", 1_764_000_000_000)])?;
    st.close()?;
    assert_eq!(magpiedb::upgrade::undo(&copy, true)?.writes_lost, 1);
    let marked = files(&copy);
    assert_eq!(changes(&before, &marked), vec![".magpie-undo.json is new".to_string()]);
    for (what, o) in [("the sink that holds the lost record", with_sink()), ("a restore from a copy (strict_log)", Options { strict_log: true, ..opts("tail-filter") })] {
        let e = magpiedb::upgrade::run(&copy, &o).err().unwrap_or_else(|| panic!("{what}: the upgrade ran")).to_string();
        assert!(e.contains("One way out") && e.contains("a new, empty copy") && e.contains("Do NOT restore the store from the copy") && e.contains("format version 15") && e.contains("format version 14"), "{what}: {e}");
        assert_eq!(changes(&marked, &files(&copy)), Vec::<String>::new(), "{what}: the refused upgrade changed the folder");
    }
    // With no sink and no strict_log the upgrade runs, and the mark stays for the next open with a sink.
    magpiedb::upgrade::run(&copy, &opts("tail-filter"))?;
    assert!(copy.join(".magpie-undo.json").exists());
    assert!(Store::open(&copy, with_sink()).err().expect("the copy still holds the lost record").to_string().contains("the copy holds lost writes"));
    let new_sink = std::sync::Arc::new(Last::default());
    Store::open(&copy, Options { log_sink: Some(new_sink as std::sync::Arc<dyn magpiedb::LogSink>), ..opts("tail-filter") })?.close()?;
    assert!(!copy.join(".magpie-undo.json").exists(), "the open with a new copy removes the mark");
    std::fs::remove_dir_all(&copy)?;
    Ok(())
}
