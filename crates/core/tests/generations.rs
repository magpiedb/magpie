//! Gate L of the upgrade in place (docs/DESIGN-UPGRADE.md B3, B12; Linear ANU-118): the two layouts of a store.
//!
//! A store folder holds its live files in itself (every new store, a backup, a download), or in the generation
//! folder `gen-<10 digits>` that its record names (after an upgrade in place). In the second layout the store folder
//! still holds a WHOLE OLD STORE: the copy that `--undo` goes back to. So a path that joins a file name onto the
//! store folder, and not onto the live folder (`door::live`), reads another store with no error. Each test here has
//! an old store of other content in the store folder for that reason.
//!
//! No user can make a generation yet (gate R builds the upgrade). The tests make one by hand (`into_generation`), or
//! with the test switch `testing::GEN_LAYOUT`, which makes every new store of a thread that way, with a decoy.

use std::path::{Path, PathBuf};

use magpiedb::{testing, ExportQuery, Options, Result, Score, ScoreExportQuery, Span, Store, TraceQuery};
use tantivy::directory::MmapDirectory;

mod folder;
use folder::{changes, copy_dir, files};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-gen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, ..Options::default() }
}

fn read_only() -> Options {
    Options { read_only: true, ..manual() }
}

fn span(t: &str, s: &str, at: i64, input: &str) -> Span {
    let mut x = Span::new(t, s, "agent_run", at);
    x.input = input.into();
    x.user_id = Some(format!("user-{t}"));
    x
}

/// The store of the tests, as a crash leaves it: three traces and a score in a commit, and one trace, one more span
/// of the first trace and a score only in the write log. The answer: the folder.
fn store_with_a_tail(name: &str) -> Result<PathBuf> {
    let (live, d) = (dir(&format!("{name}-live")), dir(name));
    let st = Store::open(&live, manual())?;
    st.write((0..3).map(|i| span(&format!("t{i}"), "root", 1_000 + i, &format!("the question number {i} about refunds"))).collect::<Vec<_>>())?;
    st.write_scores(vec![Score::new("t1", "quality", 0.5, 3_000)])?;
    st.commit()?;
    st.write(vec![span("t9", "root", 9_000, "only in the log"), span("t0", "child", 1_500, "a late child")])?;
    st.write_scores(vec![Score::new("t9", "quality", 0.25, 9_500)])?;
    // The files as they are now: the log is written when `write` returns.
    copy_dir(&testing_live(&live), &d);
    if live != testing_live(&live) {
        // The whole test file runs in the generation layout too (MAGPIE_TESTING_GEN_LAYOUT=1): the copy above is of
        // the live files, and it gets the record of a store with its files in its own folder.
        std::fs::write(d.join("store.json"), root_record())?;
    }
    let _ = std::fs::remove_file(d.join(".magpie-writer.lock"));
    st.close()?;
    std::fs::remove_dir_all(&live)?;
    Ok(d)
}

fn testing_live(d: &Path) -> PathBuf {
    magpiedb::internals::live_folder(d).unwrap()
}

/// A closed store of OTHER content: the old store in the store folder of a generation store.
fn other_store(name: &str) -> Result<PathBuf> {
    let (made, d) = (dir(&format!("{name}-made")), dir(name));
    let st = Store::open(&made, manual())?;
    st.write((0..5).map(|i| span(&format!("old{i}"), "root", 50 + i, "the old store, before the upgrade")).collect::<Vec<_>>())?;
    st.close()?;
    copy_dir(&testing_live(&made), &d);
    std::fs::remove_dir_all(&made)?;
    let _ = std::fs::remove_file(d.join("store.json"));
    let _ = std::fs::remove_file(d.join(".magpie-writer.lock"));
    Ok(d)
}

fn root_record() -> String {
    format!(r#"{{"format":"magpie-store","compat":{}}}"#, magpiedb::internals::SCHEMA_VERSION)
}

fn gen_record(g: u64) -> String {
    format!(r#"{{"format":"magpie-store","compat":{},"generation":{g}}}"#, magpiedb::internals::SCHEMA_VERSION)
}

fn gen_name(g: u64) -> String {
    format!("gen-{g:010}")
}

/// Makes `to` a store in the generation layout, by hand: the files of the store `from` (the root layout) go into
/// `to/gen-<g>/`, the files of `old` (a store of other content, no record) stay in `to` itself, and the record names
/// the generation.
fn into_generation(from: &Path, old: &Path, to: &Path, g: u64) {
    copy_dir(old, to);
    let live = to.join(gen_name(g));
    copy_dir(from, &live);
    for name in ["store.json", ".magpie-writer.lock"] {
        let _ = std::fs::remove_file(live.join(name));
    }
    std::fs::write(to.join("store.json"), gen_record(g)).unwrap();
}

/// Every answer of a store: its spans and scores as the export writes them (sorted), and its traces with previews.
fn answers(st: &Store) -> Result<String> {
    let mut lines: Vec<String> = Vec::new();
    for chunk in st.export(&ExportQuery::default())?.chain(st.export_scores(&ScoreExportQuery::default())?) {
        lines.extend(chunk?.lines().map(String::from));
    }
    lines.sort();
    for t in st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(200), ..Default::default() })?.traces {
        lines.push(serde_json::to_string(&t).unwrap());
    }
    lines.push(format!("spans {} traces {}", st.span_count(), st.trace_count()));
    Ok(lines.join("\n"))
}

fn folder(p: PathBuf) -> MmapDirectory {
    MmapDirectory::open(p).unwrap()
}

/// The files of a store folder that are not of its live generation `g`: the old store, as `files` gives it.
fn old_files(d: &Path, g: u64) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
    let live = PathBuf::from(gen_name(g));
    files(d).into_iter().filter(|(p, _)| !p.starts_with(&live) && p != Path::new("store.json") && p != Path::new(".magpie-writer.lock")).collect()
}

fn file_bytes(d: &Path) -> u64 {
    std::fs::read_dir(d).unwrap().map(|e| e.unwrap().metadata().unwrap()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

/// The same store in the two layouts, side by side: every way to open it gives the same answers, before and after
/// the write log is applied, and the old store in the store folder of the generation layout is not read and not
/// changed. The numbers that a tool reads from the files are the same too (the room of an open, the bytes).
#[test]
fn a_store_in_a_generation_answers_as_in_the_root() -> Result<()> {
    testing::GEN_LAYOUT.set(false); // made by hand here, with an old store of our own
    let (base, old) = (store_with_a_tail("answers-base")?, other_store("answers-old")?);
    let (root, gen) = (dir("answers-root"), dir("answers-gen"));
    copy_dir(&base, &root);
    into_generation(&base, &old, &gen, 2);
    let live = gen.join(gen_name(2));
    assert_eq!(testing_live(&gen), live);
    let before = old_files(&gen, 2);

    // The room that an open for writing needs: it counts the write log of the LIVE files (the old store has none).
    let room = |d: &Path| magpiedb::internals::open_room(d, Some(1 << 20)).unwrap().1;
    assert_eq!(room(&gen), room(&root), "open_room read the log of the store folder, not of the generation");
    assert!(room(&root) > room(&old), "the tail must count, or the line above proves nothing");

    // Read-only, before any writer: the last commit (the tail is only in the log).
    let (a, b) = (Store::open(&root, read_only())?, Store::open(&gen, read_only())?);
    let committed = answers(&a)?;
    assert_eq!(answers(&b)?, committed);
    assert!(committed.contains("spans 3 traces 3"), "{committed}");
    // The bytes of the store: the live files, not the old store. (The root layout has its record of 37 bytes more.)
    assert_eq!(b.disk_bytes()?, file_bytes(&live) + file_bytes(&live.join("traces")));
    assert_eq!(a.disk_bytes()?, b.disk_bytes()? + root_record().len() as u64);
    drop((a, b));
    // On folders: the generation folder and its traces/. The store folder itself is refused (its files are the old
    // store), with the name of the folder to give.
    let on = Store::open_on(folder(live.clone()), folder(live.join("traces")))?;
    assert_eq!(answers(&on)?, committed);
    drop(on);
    let e = Store::open_on(folder(gen.clone()), folder(gen.join("traces"))).err().expect("open_on took the store folder of a generation store").to_string();
    assert!(e.contains("gen-0000000002"), "{e}");
    // The index folders, for the tools of the repo.
    for sub in ["", "traces"] {
        let docs = |d: &Path| magpiedb::internals::open_index(d.join(sub)).unwrap().reader().unwrap().searcher().num_docs();
        assert_eq!(docs(&gen), docs(&root), "open_index of {sub:?}");
    }

    // A writer: it applies the log of the live files, and writes more.
    let more = |d: &Path| -> Result<String> {
        let st = Store::open(d, manual())?;
        let replayed = answers(&st)?;
        assert!(replayed.contains("spans 5 traces 4"), "{replayed}");
        st.write(vec![span("t10", "root", 10_000, "after the open")])?;
        st.delete_trace("t2")?;
        st.commit()?;
        let all = answers(&st)?;
        st.close()?;
        Ok(format!("{replayed}\n{all}"))
    };
    assert_eq!(more(&gen)?, more(&root)?);
    let (a, b) = (Store::open(&root, read_only())?, Store::open(&gen, read_only())?);
    assert_eq!(answers(&b)?, answers(&a)?);
    drop((a, b));
    // Nothing of the store folder itself was read as the store, and nothing of it changed: the old store, byte for
    // byte. No file of the store is new in the store folder (a log file, a spool, a segment).
    assert_eq!(changes(&before, &old_files(&gen, 2)), Vec::<String>::new());
    assert_eq!(std::fs::read_to_string(gen.join("store.json"))?, gen_record(2), "the record is never changed by an open");
    for d in [base, old, root, gen] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// What an upgrade that did not finish left (a generation folder ABOVE the live one) goes at the next open for
/// writing, and only there. The old copy (the files of the store folder, and a generation BELOW the live one) stays,
/// byte for byte. A read-only open and a refused open remove nothing.
#[test]
fn leftovers_above_the_live_generation_go_and_the_old_copy_stays() -> Result<()> {
    testing::GEN_LAYOUT.set(false);
    let (base, old) = (store_with_a_tail("left-base")?, other_store("left-old")?);
    let leftover = |d: &Path, g: u64| {
        std::fs::create_dir_all(d.join(gen_name(g)).join("traces")).unwrap();
        std::fs::write(d.join(gen_name(g)).join("meta.json"), b"half of a build").unwrap();
        std::fs::write(d.join(gen_name(g)).join("traces").join("x.store"), b"half of a build").unwrap();
    };

    // The root layout (generation 1): every generation folder is above it.
    let root = dir("left-root");
    copy_dir(&base, &root);
    leftover(&root, 2);
    leftover(&root, 7);
    std::fs::create_dir_all(root.join("gen-2"))?; // not the name of a generation: not ours to remove
    drop(Store::open(&root, read_only())?);
    assert!(root.join(gen_name(2)).exists() && root.join(gen_name(7)).exists(), "a read-only open removed a leftover");
    drop(Store::open(&root, manual())?);
    assert!(!root.join(gen_name(2)).exists() && !root.join(gen_name(7)).exists(), "a writer left a leftover");
    assert!(root.join("gen-2").exists());

    // Generation 3 is live. Below it: the old files of the store folder, and generation 2 (an older copy that was
    // not removed yet). Above it: 4 and 12.
    let gen = dir("left-gen");
    into_generation(&base, &old, &gen, 3);
    copy_dir(&old, &gen.join(gen_name(2)));
    leftover(&gen, 4);
    leftover(&gen, 12);
    let kept = |d: &Path| -> std::collections::BTreeMap<_, _> { old_files(d, 3).into_iter().filter(|(p, _)| !p.starts_with(gen_name(4)) && !p.starts_with(gen_name(12))).collect() };
    let before = kept(&gen);
    assert!(before.contains_key(&PathBuf::from(gen_name(2)).join("meta.json")));
    drop(Store::open(&gen, read_only())?);
    assert!(gen.join(gen_name(4)).exists() && gen.join(gen_name(12)).exists(), "a read-only open removed a leftover");
    let st = Store::open(&gen, manual())?;
    assert!(answers(&st)?.contains("spans 5 traces 4"));
    st.close()?;
    assert!(!gen.join(gen_name(4)).exists() && !gen.join(gen_name(12)).exists(), "a writer left a leftover");
    assert_eq!(changes(&before, &old_files(&gen, 3)), Vec::<String>::new(), "the old copy was changed");

    // A refused open removes nothing: the leftover rule runs after the door.
    let refused = dir("left-refused");
    into_generation(&base, &old, &refused, 3);
    leftover(&refused, 4);
    std::fs::write(refused.join("store.json"), gen_record(3).replace(&format!(":{},", magpiedb::internals::SCHEMA_VERSION), ":4294967295,"))?;
    let all = files(&refused);
    assert!(Store::open(&refused, manual()).is_err());
    assert_eq!(changes(&all, &files(&refused)), Vec::<String>::new());
    for d in [base, old, root, gen, refused] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// A leftover that the open cannot remove is an error that names it, and the store does not open: a later upgrade
/// would build into a folder with files of an older try.
#[cfg(unix)]
#[test]
fn a_leftover_that_cannot_be_removed_stops_the_open() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    testing::GEN_LAYOUT.set(false);
    let base = store_with_a_tail("stuck-base")?;
    let stuck = base.join(gen_name(2));
    std::fs::create_dir_all(&stuck)?;
    std::fs::write(stuck.join("meta.json"), b"half of a build")?;
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555))?;
    if std::fs::write(stuck.join("probe"), b"").is_ok() {
        // This user may write everywhere (root): the case cannot be made.
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755))?;
        return Ok(std::fs::remove_dir_all(&base)?);
    }
    let e = Store::open(&base, manual()).err().map(|e| e.to_string());
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755))?;
    let e = e.expect("the store opened over a leftover that it could not remove");
    assert!(e.contains("cannot be removed") && e.contains(&gen_name(2)), "{e}");
    // With the permissions back it opens, with every write.
    let st = Store::open(&base, manual())?;
    assert!(answers(&st)?.contains("spans 5 traces 4"));
    st.close()?;
    assert!(!stuck.exists());
    Ok(std::fs::remove_dir_all(&base)?)
}

/// A backup of a store in the generation layout is a store with its files in its own folder: no generation folder,
/// the record of a new store, and the answers of the source. Of a running writer and of a closed store. And the
/// check for writes that are only in the log reads the log of the live files.
#[test]
fn a_backup_of_a_generation_is_a_root_store() -> Result<()> {
    testing::GEN_LAYOUT.set(false);
    let (base, old) = (store_with_a_tail("backup-base")?, other_store("backup-old")?);
    let gen = dir("backup-gen");
    into_generation(&base, &old, &gen, 2);
    let is_root_store = |copy: &Path, want: &str| -> Result<()> {
        assert_eq!(std::fs::read_to_string(copy.join("store.json"))?, root_record());
        let names: Vec<String> = std::fs::read_dir(copy)?.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.starts_with("gen-")) && names.iter().any(|n| n == "meta.json"), "{names:?}");
        let st = Store::open(copy, read_only())?;
        assert_eq!(answers(&st)?, want);
        drop(st);
        // And it opens for writing.
        Store::open(copy, manual())?.close()
    };
    // The writer of the store ended with writes that are only in the log of the generation: refused, with the words
    // of that case, and nothing is copied. (The old store in the store folder has no such write.)
    let to = dir("backup-copy-1");
    let e = magpiedb::backup(&gen, &to).err().expect("a backup that misses the writes of the log").to_string();
    assert!(e.contains("only in the write log"), "{e}");
    assert!(!to.exists());
    // While a writer runs.
    let st = Store::open(&gen, manual())?;
    let want = answers(&st)?;
    let report = st.backup(&to)?;
    assert_eq!((report.spans, report.traces), (5, 4));
    is_root_store(&to, &want)?;
    st.close()?;
    // Of the closed store.
    let to2 = dir("backup-copy-2");
    let report = magpiedb::backup(&gen, &to2)?;
    assert_eq!((report.spans, report.traces), (5, 4));
    is_root_store(&to2, &want)?;
    for d in [base, old, gen, to, to2] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The test switch: a new store is made in generation 2 with a decoy in its store folder, and after writes, commits,
/// a delete, a drop, a backup and opens of every kind the decoy is as its source, byte for byte. The check itself is
/// proven: a decoy with a file gone, changed or new is reported.
#[test]
fn the_decoy_is_untouched() -> Result<()> {
    testing::GEN_LAYOUT.set(true);
    let (d, to) = (dir("decoy"), dir("decoy-copy"));
    let st = Store::open(&d, manual())?;
    assert_eq!(std::fs::read_to_string(d.join("store.json"))?, gen_record(2));
    assert!(d.join(gen_name(2)).join("meta.json").exists() && d.join("meta.json").exists() && d.join("wal").exists());
    // Five traces in the first hour, fifteen in the third: a drop works on whole hours.
    st.write((0..20).map(|i| span(&format!("t{i}"), "root", if i < 5 { 1_000 + i } else { 10_000_000 + i }, "a question about refunds")).collect::<Vec<_>>())?;
    st.commit()?;
    st.write_scores(vec![Score::new("t1", "quality", 0.5, 3_000)])?;
    st.delete_trace("t10")?;
    st.drop_before(7_200_000)?;
    st.commit()?;
    st.backup(&to)?;
    let want = answers(&st)?;
    assert!(want.contains("spans 14 traces 14"), "{want}");
    st.close()?;
    assert_eq!(testing::decoy_changes(&d)?, Vec::<String>::new());
    // The store again, with its writes; the switch makes no second decoy and no new generation.
    for _ in 0..2 {
        let st = Store::open(&d, manual())?;
        assert_eq!(answers(&st)?, want);
        st.write(vec![span("more", "root", 50_000, "more")])?;
        st.delete_trace("more")?;
        st.close()?;
    }
    assert_eq!(answers(&Store::open(&d, read_only())?)?, want);
    assert_eq!(answers(&Store::open(&to, read_only())?)?, want);
    assert_eq!(testing::decoy_changes(&d)?, Vec::<String>::new());
    assert_eq!(testing::DECOY_CHANGED.load(std::sync::atomic::Ordering::SeqCst), 0);
    // The check sees a change of each kind. (No store is open: the close of one would panic.)
    let junk = d.join("traces").join("00000000000000000000000000000abc.store");
    let kept = std::fs::read(&junk)?;
    std::fs::remove_file(&junk)?;
    std::fs::write(d.join("wal").join("00000000000000000042.log"), b"new")?;
    let meta = std::fs::read(d.join("meta.json"))?;
    std::fs::write(d.join("meta.json"), b"{}")?;
    let found = testing::decoy_changes(&d)?;
    assert_eq!(found.len(), 3, "{found:?}");
    for word in ["gone", "a new file", "meta.json: changed"] {
        assert!(found.iter().any(|f| f.contains(word)), "{word}: {found:?}");
    }
    std::fs::write(&junk, kept)?;
    std::fs::write(d.join("meta.json"), meta)?;
    std::fs::remove_file(d.join("wal").join("00000000000000000042.log"))?;
    assert_eq!(testing::decoy_changes(&d)?, Vec::<String>::new());
    testing::GEN_LAYOUT.set(false);
    for x in [d, to] {
        std::fs::remove_dir_all(x)?;
    }
    Ok(())
}

/// A generation folder is not a store folder (U10): an open of `<store>/gen-N`, for writing or read-only, is
/// refused with the name of the store folder, and makes no file (no lock, no record) in the generation folder.
#[test]
fn a_generation_folder_is_not_a_store_folder() -> Result<()> {
    testing::GEN_LAYOUT.set(false);
    let (base, old) = (store_with_a_tail("notstore-base")?, other_store("notstore-old")?);
    let gen = dir("notstore-gen");
    into_generation(&base, &old, &gen, 2);
    let live = gen.join(gen_name(2));
    let before = files(&gen);
    for opts in [manual(), read_only()] {
        let e = Store::open(&live, opts).err().expect("a generation folder opened as a store").to_string();
        assert!(e.contains("generation folder") && e.contains(&gen.display().to_string()), "{e}");
    }
    assert!(magpiedb::backup(&live, dir("notstore-copy")).is_err());
    assert!(magpiedb::internals::open_index(&live).is_err());
    assert_eq!(changes(&before, &files(&gen)), Vec::<String>::new());
    assert!(!live.join(".magpie-writer.lock").exists() && !live.join("store.json").exists());
    // While the store is open too (a second writer by another door).
    let st = Store::open(&gen, manual())?;
    assert!(Store::open(&live, manual()).is_err() && Store::open(&live, read_only()).is_err());
    st.close()?;
    assert!(!live.join(".magpie-writer.lock").exists() && !live.join("store.json").exists());
    for d in [base, old, gen] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The probe of the design (B0.3) as a test: what this build does with the folders that a build with generations
/// can leave. A record that names a generation with no folder is a store that lost its files: refused by every
/// open, no byte changed, never a new store. A generation folder with no record is not a store. A record with no
/// generation next to a generation folder: the store is the store folder, and the folder is a leftover.
#[test]
fn a_build_of_14_and_a_folder_of_a_later_layout() -> Result<()> {
    testing::GEN_LAYOUT.set(false);
    let (base, old) = (store_with_a_tail("later-base")?, other_store("later-old")?);
    // The record names generation 2; the store folder holds a whole (old) store and no generation folder.
    let lost = dir("later-lost");
    copy_dir(&old, &lost);
    std::fs::write(lost.join("store.json"), gen_record(2))?;
    let before = files(&lost);
    for (how, e) in [
        ("a writer", Store::open(&lost, manual()).err()),
        ("a read-only open", Store::open(&lost, read_only()).err()),
        ("open_on", Store::open_on(folder(lost.clone()), folder(lost.join("traces"))).err()),
        ("a backup", magpiedb::backup(&lost, dir("later-copy")).err().map(Into::into)),
        ("open_index", magpiedb::internals::open_index(&lost).err()),
    ] {
        let e = e.unwrap_or_else(|| panic!("{how} took the old files of the store folder as the store")).to_string();
        assert!(e.contains("gen-0000000002"), "{how}: {e}");
        assert_eq!(changes(&before, &files(&lost)), Vec::<String>::new(), "{how}");
    }
    // The same with nothing else in the folder: not a new store.
    let only = dir("later-only");
    std::fs::create_dir_all(&only)?;
    std::fs::write(only.join("store.json"), gen_record(2))?;
    assert!(Store::open(&only, manual()).is_err());
    assert_eq!(files(&only).len(), 2, "the record and the lock file: {:?}", files(&only).keys());
    // A generation folder and no record: a folder with files that is not a store.
    let norec = dir("later-norec");
    copy_dir(&base, &norec.join(gen_name(2)));
    let before = files(&norec);
    let e = Store::open(&norec, manual()).err().expect("a folder with no record opened").to_string();
    assert!(e.contains("no store.json"), "{e}");
    assert_eq!(changes(&before, &files(&norec)), Vec::<String>::new());
    // A record with no generation, and a generation folder: the store is the store folder.
    let root = dir("later-root");
    copy_dir(&base, &root);
    copy_dir(&old, &root.join(gen_name(2)));
    let st = Store::open(&root, read_only())?;
    assert!(answers(&st)?.contains("spans 3 traces 3"));
    drop(st);
    let st = Store::open(&root, manual())?;
    assert!(answers(&st)?.contains("spans 5 traces 4"));
    st.close()?;
    for d in [base, old, lost, only, norec, root] {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
