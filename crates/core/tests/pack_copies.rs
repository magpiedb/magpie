//! The tight pack, gate 9a: the copies of a store with packs that live in `crates/core` (ANU-157;
//! docs/pack-design.md section 10; docs/agent-pack-copies.md).
//!
//! One test for each row of section 10, each against THE CONTROL: the same writes into a store with no packs.
//! THE STOP RULE of the gate: a copy that does not open, or has another text.
//!
//! - `CommitPoint::files` names each pack file of the commit.
//! - `Store::disk_bytes` is the sum of the files, with the named packs and without the files in work.
//! - A backup has the packs; a purge between its read of `meta.json` and its opens changes nothing of that.
//! - A restore of a backup opens for writing and gives every text.
//! - An upgrade in place carries the packs: a hard link, a copy, or live spans for a pack that is not carried.
//!
//! The races are in `tests/pack_copies_race.rs`, the stops of an upgrade in `tests/pack_copies_stops.rs`.
#![allow(dead_code)] // the helpers of the support files: each test file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackWhich};
use magpiedb::upgrade::{finalize, rebuild_same, undo};
use magpiedb::*;
use tantivy::directory::MmapDirectory;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");
include!("pack_copies_support/common.rs");

#[test]
fn the_files_of_a_commit_name_each_pack_that_its_payload_names() {
    let _one = alone();
    let mut p = Pair::new("files", true, true);
    let last: Arc<Mutex<Option<CommitPoint>>> = Arc::default();
    let keep = last.clone();
    p.packed().on_commit(move |cp| *keep.lock().unwrap() = Some(cp.clone())).unwrap();
    let files = |p: &Pair| -> (Vec<PathBuf>, Vec<(u64, u32, String)>) {
        p.packed().commit().unwrap();
        let cp = last.lock().unwrap().clone().expect("a commit");
        (cp.files().unwrap(), cp.packs().unwrap())
    };
    traffic(&mut p, &mut Rng(11), "a", 8);
    // No pack: no name of `packs/`.
    let (before, packs) = files(&p);
    assert!(packs.is_empty() && before.iter().all(|f| !f.starts_with("packs")), "{before:?}");
    let live = p.model.traces();
    p.publish(&live[..live.len() / 2]);
    p.publish(&live[live.len() / 2..]);
    let (after, packs) = files(&p);
    let named = testing::packs(p.packed());
    assert_eq!(named.len(), 2);
    assert_eq!(packs, named.iter().map(|n| (n.0, n.1, n.2.clone())).collect::<Vec<_>>(), "id, generation and file of each pack");
    let in_packs: Vec<&PathBuf> = after.iter().filter(|f| f.starts_with("packs")).collect();
    assert_eq!(in_packs, named.iter().map(|n| Path::new("packs").join(&n.2)).collect::<Vec<_>>().iter().collect::<Vec<_>>());
    // Every name is a file of the store folder, with the length that the commit says.
    for f in &after {
        assert!(p.dirs[0].join(f).is_file(), "{f:?} is named and is not there");
    }
    // A pack that is made again: the commit names the new file, never the old one.
    p.delete(&live[0]);
    p.commit();
    let again = testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape())).unwrap();
    assert_eq!(again.again, vec![(0, 1)], "{again:?}");
    let (now, packs) = files(&p);
    let named_now = testing::packs(p.packed());
    assert_eq!(packs.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), vec![(0, 1), (1, 0)]);
    assert!(now.contains(&Path::new("packs").join(&named_now[0].2)) && !now.contains(&Path::new("packs").join(&named[0].2)), "{now:?}");
    p.same("after the pack was made again");
    // A name of a pack comes from a file of the store and is joined onto a folder by whoever copies: a commit whose
    // payload names another form is an error, never a path.
    let cp = last.lock().unwrap().clone().unwrap();
    let meta = String::from_utf8(cp.spans_meta.clone()).unwrap();
    for bad in ["../0-1-0123456789abcdef.pack", "0-1-0123456789abcdef.pack/../x", "0-1-0123456789ABCDEF.pack", "1-1-0123456789abcdef.pack", "0-1-0123456789abcdef"] {
        assert!(meta.contains(&named_now[0].2));
        let wrong = CommitPoint { spans_meta: meta.replace(&named_now[0].2, bad).into_bytes(), ..cp.clone() };
        assert!(wrong.files().is_err() && wrong.packs().is_err(), "a commit that names the pack file {bad:?} gave names");
    }
}

#[test]
fn disk_bytes_is_the_sum_of_the_files_with_the_named_packs() {
    let _one = alone();
    for pieces in [false, true] {
        let mut p = Pair::new(&format!("bytes-{pieces}"), pieces, true);
        let last: Arc<Mutex<Option<CommitPoint>>> = Arc::default();
        let keep = last.clone();
        p.packed().on_commit(move |cp| *keep.lock().unwrap() = Some(cp.clone())).unwrap();
        traffic(&mut p, &mut Rng(21), "a", 10);
        let live = p.model.traces();
        // What `disk_bytes` holds next to the files of the two folders (the write log): the same before and after.
        let other = |st: &Store, dir: &Path| st.disk_bytes().unwrap() - folder_bytes(dir) - folder_bytes(&dir.join("traces"));
        p.packed().commit().unwrap();
        let log = other(p.packed(), &p.dirs[0]);
        p.publish(&live[..4]);
        p.publish(&live[4..7]);
        // A swap can leave a segment mostly dead, and the writer then writes it again in the background
        // (D-pack-fs-8). The folder is measured when that is done: until then it holds files of two states.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while testing::joining(p.packed()) && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!testing::joining(p.packed()), "pieces {pieces}: the rewrite after the swaps did not end");
        let named = testing::packs(p.packed());
        let packs: u64 = named.iter().map(|n| n.3).sum();
        assert!(packs > 0 && named.len() == 2);
        let sum = |p: &Pair| folder_bytes(&p.dirs[0]) + folder_bytes(&p.dirs[0].join("traces")) + log;
        assert_eq!(p.packed().disk_bytes().unwrap(), sum(&p) + packs, "pieces {pieces}: the two folders, the log and the two packs");
        // The length that the commit names is the length of the file.
        for n in &named {
            assert_eq!(std::fs::metadata(p.dirs[0].join("packs").join(&n.2)).unwrap().len(), n.3);
        }
        // Files in work are not counted: a temporary file of a job, a folder of the check, a pack that no commit names.
        let folder = p.dirs[0].join("packs");
        std::fs::write(folder.join("9-0-00000000deadbeef.pack"), vec![7u8; 10_000]).unwrap();
        std::fs::write(folder.join("9-0-00000000deadbeef.pack.source.tmp"), vec![7u8; 20_000]).unwrap();
        std::fs::create_dir(folder.join("pack-check-1.tmp")).unwrap();
        std::fs::write(folder.join("pack-check-1.tmp").join("x"), vec![7u8; 30_000]).unwrap();
        assert_eq!(p.packed().disk_bytes().unwrap(), sum(&p) + packs, "pieces {pieces}: with files in work in packs/");
        // A read-only store counts the packs of the commit that it shows.
        let reader = Store::open(&p.dirs[0], Options { read_only: true, ..Default::default() }).unwrap();
        assert_eq!(reader.disk_bytes().unwrap(), folder_bytes(&p.dirs[0]) + folder_bytes(&p.dirs[0].join("traces")) + packs, "pieces {pieces}: a read-only store");
        drop(reader);
        // A store on folders (`open_on`, a bucket): the files of the commit that it shows, with its packs.
        let cp = last.lock().unwrap().clone().unwrap();
        let of_commit: u64 = cp.files().unwrap().iter().map(|f| std::fs::metadata(p.dirs[0].join(f)).unwrap().len()).sum::<u64>() + (cp.spans_meta.len() + cp.traces_meta.len()) as u64;
        let on = Store::open_on(MmapDirectory::open(&p.dirs[0]).unwrap(), MmapDirectory::open(p.dirs[0].join("traces")).unwrap()).unwrap();
        assert_eq!(on.disk_bytes().unwrap(), of_commit, "pieces {pieces}: a store on folders");
        assert!(cp.files().unwrap().iter().filter(|f| f.starts_with("packs")).count() == 2);
        drop(on);
        // A pack that is made again: the bytes of the new file.
        p.delete(&live[0]);
        p.commit();
        let again = testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape())).unwrap();
        assert_eq!(again.again.len(), 1);
        let packs_now: u64 = testing::packs(p.packed()).iter().map(|n| n.3).sum();
        assert_eq!(packs_now, packs - again.bytes_before + again.bytes_after);
        let log = p.packed().disk_bytes().unwrap() - folder_bytes(&p.dirs[0]) - folder_bytes(&p.dirs[0].join("traces")) - packs_now;
        assert!(log < 1 << 20, "pieces {pieces}: {log} bytes are not of the two folders and not of the packs");
        // The open of a writer removes the files in work: the count is the same.
        let before = p.packed().disk_bytes().unwrap();
        p.reopen();
        assert_eq!(names(&folder), testing::packs(p.packed()).iter().map(|n| n.2.clone()).collect::<Vec<_>>());
        // The open of a store with packs can write a segment again in the background (`dead_text_look`): its files come
        // and go between the two looks. So the count is asked until the store is quiet, for a minute at most.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let log = loop {
            let log = p.packed().disk_bytes().unwrap().checked_sub(folder_bytes(&p.dirs[0]) + folder_bytes(&p.dirs[0].join("traces")) + packs_now);
            if (log.is_some_and(|l| l < 1 << 20) && !testing::joining(p.packed())) || std::time::Instant::now() >= end {
                break log;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(log.is_some_and(|l| l < 1 << 20) && before > packs_now, "pieces {pieces}: after a new open, {log:?} bytes are not of the two folders and not of the packs");
    }
}

#[test]
fn a_backup_has_the_packs_and_a_restore_of_it_gives_every_text() {
    let _one = alone();
    for pieces in [true, false] {
        let mut p = Pair::new(&format!("backup-{pieces}"), pieces, true);
        fill(&mut p, 31);
        let rule = p.same("before the backup");
        assert!(rule.packed > 0 && rule.packs == 2 && rule.dead_rows > 0, "{rule:?}");
        // Files in work lie next to the packs: none of them is copied.
        let folder = p.dirs[0].join("packs");
        std::fs::write(folder.join("7-0-0123456789abcdef.pack"), b"a pack that no commit names").unwrap();
        std::fs::write(folder.join("7-0-0123456789abcdef.pack.source.tmp"), b"texts of a job in work").unwrap();
        let to = p._dir.join("copy");
        let report = p.packed().backup(&to).unwrap();
        let named = testing::packs(p.packed());
        assert_eq!(names(&to.join("packs")), named.iter().map(|n| n.2.clone()).collect::<Vec<_>>(), "pieces {pieces}: the copy has the named packs and no other file");
        for n in &named {
            assert_eq!(std::fs::read(to.join("packs").join(&n.2)).unwrap(), std::fs::read(folder.join(&n.2)).unwrap(), "pieces {pieces}: pack {} byte for byte", n.0);
        }
        assert_eq!((report.spans, report.traces), (p.packed().span_count(), p.packed().trace_count()), "pieces {pieces}");
        // The lists of Tantivy's files do not name a pack: Tantivy must never remove one.
        let managed = std::fs::read_to_string(to.join(".managed.json")).unwrap();
        assert!(!managed.contains(".pack"), "{managed}");
        // Read-only, then a RESTORE: the copy opens for writing, gives every text, and takes writes and packs.
        let copy = Store::open(&to, Options { read_only: true, ..Default::default() }).unwrap_or_else(|e| panic!("pieces {pieces}: the copy does not open: {e}"));
        same_reads(&format!("pieces {pieces}, the copy read-only"), &reads(&copy, &p.model), &reads(p.control(), &p.model));
        drop(copy);
        let restored = Store::open(&to, p.opts[0].clone()).unwrap_or_else(|e| panic!("pieces {pieces}: the copy does not open for writing: {e}"));
        testing::pack_rule(&restored).unwrap();
        assert_eq!(testing::packs(&restored), named, "pieces {pieces}: the restored store names the packs of the commit");
        same_reads(&format!("pieces {pieces}, the restore"), &reads(&restored, &p.model), &reads(p.control(), &p.model));
        as_written(&format!("pieces {pieces}, the restore"), &restored, &p.model);
        // It goes on as a store: a write, a pack of it, a purge. The same in the pair.
        let more = run(&mut Rng(77), "later", 5, 9 * HOUR);
        restored.write(more.clone()).unwrap();
        restored.commit().unwrap();
        p.write(more, false);
        p.commit();
        testing::publish_packs(&restored, &["later".to_string()], Some(small_shape())).unwrap();
        restored.purge_deleted().unwrap();
        testing::pack_rule(&restored).unwrap();
        same_reads(&format!("pieces {pieces}, the restore after a write, a pack and a purge"), &reads(&restored, &p.model), &reads(p.control(), &p.model));
        drop(restored);
        // The store was not changed by any of it.
        p.same("after the backup and the restore");
    }
}

#[test]
fn a_purge_between_the_read_and_the_open_of_a_backup() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    for pieces in [true, false] {
        let mut p = Pair::new(&format!("backup-purge-{pieces}"), pieces, true);
        traffic(&mut p, &mut Rng(41), "a", 8);
        let mut planted = run(&mut Rng(42), "secret", 6, 2 * HOUR);
        for s in planted.iter_mut() {
            s.input = format!("the rules with {} in them. {}", PLANTED[0], s.input);
            s.output = format!("an answer with {} in it", PLANTED[1]);
        }
        p.write(planted, false);
        p.commit();
        let live = p.model.traces();
        p.publish(&live);
        p.delete("secret");
        p.commit();
        let old = testing::packs(p.packed());
        assert_eq!(old.len(), 1);
        // The backup has read both `meta.json`: they name generation 0. Now the purge makes the pack again and
        // removes that file. The backup must read `meta.json` again and copy generation 1.
        let to = p._dir.join("copy");
        let ran = Arc::new(AtomicU64::new(0));
        // (The hook is `'static`, and the store lives until the end of the test: the backup below is over long before.)
        let st: &'static Store = unsafe { &*(p.packed() as *const Store) };
        let flag = ran.clone();
        testing::BACKUP_READ.with_borrow_mut(|b| {
            *b = Some(Box::new(move || {
                let report = st.purge_deleted().unwrap();
                assert_eq!(report.packs_made_again, 1, "{report:?}");
                flag.store(1, Relaxed);
            }))
        });
        let report = magpiedb::backup(&p.dirs[0], &to).unwrap_or_else(|e| panic!("pieces {pieces}: the backup failed: {e}"));
        assert_eq!(ran.load(Relaxed), 1, "the purge ran inside the backup");
        let new = testing::packs(p.packed());
        assert_eq!((new[0].0, new[0].1), (0, 1));
        assert!(!p.dirs[0].join("packs").join(&old[0].2).exists(), "the purge removed the file of generation 0");
        assert_eq!(names(&to.join("packs")), vec![new[0].2.clone()], "pieces {pieces}: the copy has the file of generation 1");
        assert_eq!(report.spans, p.packed().span_count());
        // The copy opens and every text is the text of the control. The purged text is in no file of the copy.
        let copy = Store::open(&to, p.opts[0].clone()).unwrap_or_else(|e| panic!("pieces {pieces}: the copy does not open: {e}"));
        testing::pack_rule(&copy).unwrap();
        same_reads(&format!("pieces {pieces}, the copy"), &reads(&copy, &p.model), &reads(p.control(), &p.model));
        as_written(&format!("pieces {pieces}, the copy"), &copy, &p.model);
        drop(copy);
        let (places, looked) = found(&to, &[PLANTED[0], PLANTED[1]]);
        assert!(places.is_empty(), "pieces {pieces}: the purged text is in the copy: {places:#?}");
        assert!(looked.packs == 1 && looked.pack_rows > 0, "{looked:?}");
        p.same("after the backup");
    }
}

/// The same moment with a ROUND of packs made again in the place of the purge. A round changes `meta.json` of the
/// span index and the pack file alone: every segment file of the commit that the backup read is still there, and
/// only the pack file is gone at its open. The backup must read `meta.json` again for it too.
#[test]
fn a_pack_made_again_between_the_read_and_the_open_of_a_backup() {
    let _one = alone();
    for pieces in [true, false] {
        let mut p = Pair::new(&format!("backup-round-{pieces}"), pieces, true);
        traffic(&mut p, &mut Rng(43), "a", 8);
        let live = p.model.traces();
        p.publish(&live);
        p.delete(&live[1]);
        p.commit();
        let old = testing::packs(p.packed());
        let segments = |dir: &Path| -> Vec<String> { names(dir).into_iter().filter(|n| n.len() > 33 && n.as_bytes()[32] == b'.').collect() };
        let segments_before = segments(&p.dirs[0]);
        let to = p._dir.join("copy");
        let ran = Arc::new(AtomicU64::new(0));
        // (The hook is `'static`, and the store lives until the end of the test: the backup below is over long before.)
        let st: &'static Store = unsafe { &*(p.packed() as *const Store) };
        let flag = ran.clone();
        testing::BACKUP_READ.with_borrow_mut(|b| {
            *b = Some(Box::new(move || {
                let again = testing::pack_again(st, PackWhich::EveryDead, Some(small_shape())).unwrap();
                assert_eq!(again.again, vec![(0, 1)], "{again:?}");
                flag.store(1, Relaxed);
            }))
        });
        let report = magpiedb::backup(&p.dirs[0], &to).unwrap_or_else(|e| panic!("pieces {pieces}: the backup failed: {e}"));
        assert_eq!(ran.load(Relaxed), 1, "the round ran inside the backup");
        // The test needs this: no segment file went, so the pack file is the first one that is gone.
        assert!(segments_before.iter().all(|f| p.dirs[0].join(f).exists()), "pieces {pieces}: a segment file of the commit went with the round");
        assert!(!p.dirs[0].join("packs").join(&old[0].2).exists(), "the round removed the file of generation 0");
        let new = testing::packs(p.packed());
        assert_eq!(names(&to.join("packs")), vec![new[0].2.clone()], "pieces {pieces}: the copy has the file of generation 1");
        assert_eq!(report.spans, p.packed().span_count());
        let copy = Store::open(&to, p.opts[0].clone()).unwrap_or_else(|e| panic!("pieces {pieces}: the copy does not open: {e}"));
        testing::pack_rule(&copy).unwrap();
        assert_eq!(testing::packs(&copy), new);
        same_reads(&format!("pieces {pieces}, the copy"), &reads(&copy, &p.model), &reads(p.control(), &p.model));
        as_written(&format!("pieces {pieces}, the copy"), &copy, &p.model);
        drop(copy);
        p.same("after the backup");
    }
}

/// The live copies of every span id that has more than one: the only rows that an upgrade may read for a preview.
fn copies_of_several(m: &Model) -> u64 {
    m.spans.values().map(|c| c.len() as u64).filter(|n| *n > 1).sum()
}

#[test]
fn an_upgrade_in_place_carries_the_packs() {
    let _one = alone();
    for pieces in [true, false] {
        for links in [true, false] {
            let ctx = format!("pieces {pieces}, hard links {links}");
            let mut p = Pair::new(&format!("upgrade-{pieces}-{links}"), pieces, true);
            fill(&mut p, 51);
            let rule = p.same(&format!("{ctx}, before"));
            let named = testing::packs(p.packed());
            let status = shape_of(&testing::pack_status(p.packed()).unwrap());
            assert!(status.5 > 0, "{ctx}: the case has emptied rows: {status:?}");
            let (before, then) = (reads(p.packed(), &p.model), p.model.clone());
            // The upgrade, with the store closed.
            testing::UPGRADE_NO_LINKS.store(!links, Relaxed);
            let report = closed(&mut p, |dir, opts| rebuild_same(dir, opts)).unwrap_or_else(|e| panic!("{ctx}: the upgrade failed: {e}"));
            testing::UPGRADE_NO_LINKS.store(false, Relaxed);
            let did: Vec<u64> = testing::UPGRADE_PACKS.iter().map(|n| n.load(Relaxed)).collect();
            let old_files = hashes_of_old(&p.dirs[0]);
            assert!(report.steps.contains(&"carry-packs".to_string()), "{ctx}: {:?}", report.steps);
            assert_eq!((did[0], did[1], did[2]), if links { (2, 0, 0) } else { (0, 2, 0) }, "{ctx}: packs by a link, by a copy, not carried");
            assert_eq!(did[3], rule.packed, "{ctx}: every packed span was carried");
            // NO TEXT IS READ, but the first characters of the copies of a span id that has several and gives a preview.
            let several = copies_of_several(&then);
            assert!(did[4] <= several && did[5] <= did[4], "{ctx}: previews read from a pack, frames unpacked: {did:?}, and {several} copies of ids with several");
            // The new folder has the files under their names: a second name of the same file, or a copy.
            let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
            assert_ne!(live, p.dirs[0], "{ctx}: the store is in a new generation folder");
            assert_eq!(names(&live.join("packs")), named.iter().map(|n| n.2.clone()).collect::<Vec<_>>(), "{ctx}");
            for n in &named {
                let (a, b) = (p.dirs[0].join("packs").join(&n.2), live.join("packs").join(&n.2));
                assert_eq!(same_file(&a, &b), links, "{ctx}: pack {} is one file with two names", n.0);
                assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
            }
            // The store names the same packs: id, generation, file, bytes; the rows live, dead and EMPTIED.
            assert_eq!(testing::packs(p.packed()), named, "{ctx}");
            assert_eq!(shape_of(&testing::pack_status(p.packed()).unwrap()), status, "{ctx}: the status of the packs");
            assert_eq!(p.same(&format!("{ctx}, after the upgrade")), rule, "{ctx}: rule I4 counts the same");
            same_reads(&format!("{ctx}: the store before and after"), &reads(p.packed(), &p.model), &before);
            // The next round finds nothing to do: an emptied row is not a dead row in the new folder.
            let again = testing::pack_again(p.packed(), PackWhich::Rule, Some(small_shape())).unwrap();
            assert!(again.again.is_empty() && again.let_go.is_empty(), "{ctx}: {again:?}");
            // The next pack gets the next id: no id is used twice.
            let more = run(&mut Rng(78), "later", 5, 9 * HOUR);
            p.write(more, false);
            p.commit();
            p.publish(&["later".to_string()]);
            let ids: Vec<u64> = testing::packs(p.packed()).iter().map(|n| n.0).collect();
            assert_eq!(ids, vec![0, 1, 2], "{ctx}: the id of the next pack went over");
            p.same(&format!("{ctx}, after a new pack"));
            // A pack that is made again in the NEW folder is a new file there. The old folder is not changed.
            let gone = p.model.traces().into_iter().find(|t| t.starts_with("bt")).expect("a trace of the second pack");
            p.delete(&gone);
            p.commit();
            let again = testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape())).unwrap();
            assert!(!again.again.is_empty(), "{ctx}: {again:?}");
            p.same(&format!("{ctx}, after a pack made again in the new folder"));
            same_files(&format!("{ctx}: the old copy after a pack was made again in the new folder"), &hashes_of_old(&p.dirs[0]), &old_files);
            // UNDO: the old folder is the store again, with its packs and every text of then.
            let lost = closed(&mut p, |dir, _| undo(dir, true)).unwrap_or_else(|e| panic!("{ctx}: the undo failed: {e}"));
            assert!(lost.writes_lost > 0);
            assert_eq!(magpiedb::internals::live_folder(&p.dirs[0]).unwrap(), p.dirs[0], "{ctx}: the store is the old folder");
            assert_eq!(testing::packs(p.packed()), named, "{ctx}: after the undo");
            testing::pack_rule(p.packed()).unwrap();
            // The control has the writes that the undo lost: compare with the reads of before the upgrade.
            same_reads(&format!("{ctx}: after the undo"), &reads(p.packed(), &then), &before);
            as_written(&format!("{ctx}: after the undo"), p.packed(), &then);
        }
    }
}

#[test]
fn a_purge_after_an_upgrade_removes_the_old_copy_with_its_packs() {
    let _one = alone();
    testing::PACK_THREAD[3].store(1, Relaxed);
    for pieces in [true, false] {
        let ctx = format!("pieces {pieces}");
        let mut p = Pair::new(&format!("upgrade-purge-{pieces}"), pieces, true);
        traffic(&mut p, &mut Rng(61), "a", 8);
        let mut planted = run(&mut Rng(62), "secret", 6, 2 * HOUR);
        for s in planted.iter_mut() {
            s.input = format!("the rules with {} in them. {}", PLANTED[0], s.input);
            s.output = format!("an answer with {} in it", PLANTED[1]);
        }
        p.write(planted, false);
        p.commit();
        let live = p.model.traces();
        p.publish(&live);
        closed(&mut p, |dir, opts| rebuild_same(dir, opts)).unwrap_or_else(|e| panic!("{ctx}: the upgrade failed: {e}"));
        p.same(&format!("{ctx}, after the upgrade"));
        // Both folders hold the text now, each under a name of its own.
        let (places, _) = found(&p.dirs[0], &[PLANTED[0], PLANTED[1]]);
        assert!(places.iter().any(|x| x.contains("gen-")) && places.iter().any(|x| !x.contains("gen-")), "{ctx}: {places:#?}");
        p.delete("secret");
        p.commit();
        let report = p.packed().purge_deleted().unwrap_or_else(|e| panic!("{ctx}: the purge failed: {e}"));
        assert_eq!(report.packs_made_again, 1, "{ctx}: {report:?}");
        // The old copy is gone, with its folder of packs: no file under the store folder has the text.
        assert!(!p.dirs[0].join("packs").exists() && !p.dirs[0].join("meta.json").exists(), "{ctx}: the old copy is still there: {:?}", names(&p.dirs[0]));
        let (places, looked) = found(&p.dirs[0], &[PLANTED[0], PLANTED[1]]);
        assert!(places.is_empty(), "{ctx}: the purged text is in a file: {places:#?}");
        assert!(looked.packs == 1 && looked.pack_rows > 0, "{ctx}: {looked:?}");
        p.same(&format!("{ctx}, after the purge"));
        p.reopen();
        p.same(&format!("{ctx}, after the purge and a new open"));
        // No old copy: an undo is refused, and a finalize has nothing to do.
        let e = closed(&mut p, |dir, _| undo(dir, true)).unwrap_err().to_string();
        assert!(e.contains("old copy"), "{e}");
    }
}

#[test]
fn a_finalize_after_an_upgrade_removes_the_old_packs_and_keeps_the_new_ones() {
    let _one = alone();
    let mut p = Pair::new("upgrade-finalize", true, true);
    fill(&mut p, 71);
    let named = testing::packs(p.packed());
    closed(&mut p, |dir, opts| rebuild_same(dir, opts)).unwrap();
    assert!(p.dirs[0].join("packs").is_dir());
    let report = closed(&mut p, |dir, _| finalize(dir)).unwrap();
    assert!(report.old_copy_bytes > 0);
    assert!(!p.dirs[0].join("packs").exists(), "the folder of the old packs is left: {:?}", names(&p.dirs[0]));
    let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
    assert_eq!(names(&live.join("packs")), named.iter().map(|n| n.2.clone()).collect::<Vec<_>>());
    p.same("after the finalize");
    // A second upgrade, from a generation folder to the next one, carries them again.
    closed(&mut p, |dir, opts| rebuild_same(dir, opts)).unwrap();
    assert_eq!(testing::packs(p.packed()), named);
    p.same("after a second upgrade");
}

#[test]
fn a_pack_that_is_not_carried_becomes_live_spans() {
    let _one = alone();
    for pieces in [true, false] {
        for (not, want) in [(1u64, vec![1u64]), (u64::MAX, vec![])] {
            let ctx = format!("pieces {pieces}, not carried {not:x}");
            let mut p = Pair::new(&format!("upgrade-unpack-{pieces}-{}", want.len()), pieces, true);
            fill(&mut p, 81);
            let rule = p.same(&format!("{ctx}, before"));
            let before = reads(p.packed(), &p.model);
            testing::UPGRADE_UNPACK.store(not, Relaxed);
            let done = closed(&mut p, |dir, opts| rebuild_same(dir, opts));
            testing::UPGRADE_UNPACK.store(0, Relaxed);
            done.unwrap_or_else(|e| panic!("{ctx}: the upgrade failed: {e}"));
            let did: Vec<u64> = testing::UPGRADE_PACKS.iter().map(|n| n.load(Relaxed)).collect();
            assert_eq!((did[0], did[2]), (want.len() as u64, 2 - want.len() as u64), "{ctx}: carried, not carried");
            assert!(did[5] > 0, "{ctx}: the rows of a pack that is not carried are read from its frames");
            assert_eq!(testing::packs(p.packed()).iter().map(|n| n.0).collect::<Vec<_>>(), want, "{ctx}: the packs of the new store");
            let after = p.same(&format!("{ctx}, after the upgrade"));
            assert!(after.packed < rule.packed && after.documents == rule.documents, "{ctx}: {after:?} after {rule:?}");
            assert_eq!(after.packed == 0, want.is_empty(), "{ctx}");
            same_reads(&format!("{ctx}: the store before and after"), &reads(p.packed(), &p.model), &before);
            let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
            assert_eq!(names(&live.join("packs")).len(), want.len(), "{ctx}: no file of a pack that is not carried in the new folder");
            // The rows that became live spans are packed again by a job: the id of the next pack is not used twice.
            let all = p.model.traces();
            p.publish(&all);
            let ids: Vec<u64> = testing::packs(p.packed()).iter().map(|n| n.0).collect();
            assert!(ids.contains(&2) && !ids.contains(&0), "{ctx}: {ids:?}");
            p.same(&format!("{ctx}, packed again"));
        }
    }
}

#[test]
fn an_upgrade_refuses_a_carried_span_that_names_another_row() {
    let _one = alone();
    let mut p = Pair::new("upgrade-wrong-row", true, true);
    fill(&mut p, 91);
    // Both looks at the files are on a CLOSED store: the close waits for the merges, and a merge changes segment files.
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let before = hashes(&p.dirs[0]);
    // The test switch: one carried span goes into the new generation with the row after its own.
    testing::UPGRADE_CHANGE.set(3);
    let done = rebuild_same(&p.dirs[0], &p.opts[0]);
    testing::UPGRADE_CHANGE.set(0);
    let e = done.map(|r| r.steps).unwrap_err().to_string();
    assert!(e.contains("does not hold what the source holds"), "{e}");
    same_files("the store is the source, and no file of it changed", &hashes(&p.dirs[0]), &before);
    p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
    assert_eq!(magpiedb::internals::live_folder(&p.dirs[0]).unwrap(), p.dirs[0]);
    p.same("after the refused upgrade");
}

#[test]
fn an_upgrade_refuses_a_store_with_a_lost_or_a_cut_pack_and_changes_nothing() {
    let _one = alone();
    for cut in [false, true] {
        let mut p = Pair::new(&format!("upgrade-lost-{cut}"), true, true);
        fill(&mut p, 95);
        let named = testing::packs(p.packed());
        for st in p.stores.take().unwrap() {
            st.close().unwrap();
        }
        let file = p.dirs[0].join("packs").join(&named[1].2);
        let bytes = std::fs::read(&file).unwrap();
        match cut {
            true => std::fs::write(&file, &bytes[..bytes.len() - 9]).unwrap(),
            false => std::fs::remove_file(&file).unwrap(),
        }
        let before = hashes(&p.dirs[0]);
        let e = rebuild_same(&p.dirs[0], &p.opts[0]).unwrap_err().to_string();
        assert!(e.contains(&named[1].2), "cut {cut}: the error names the file: {e}");
        same_files(&format!("cut {cut}: a refused upgrade"), &hashes(&p.dirs[0]), &before);
        assert!(names(&p.dirs[0]).iter().all(|n| !n.starts_with("gen-")), "cut {cut}: {:?}", names(&p.dirs[0]));
        // With the file back, the same store upgrades.
        std::fs::write(&file, &bytes).unwrap();
        rebuild_same(&p.dirs[0], &p.opts[0]).unwrap();
        p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
        p.same(&format!("cut {cut}: after the upgrade"));
    }
}

/// The build store of an upgrade commits many times, and keeps the facts of few traces: a trace gets its summary in
/// several commits, from carried spans of earlier commits whose kept texts the writer let go. The previews of every
/// trace and session are those of the control (`reads` asks them).
#[test]
fn an_upgrade_whose_build_commits_often_has_every_preview() {
    let _one = alone();
    for pieces in [true, false] {
        let ctx = format!("pieces {pieces}");
        let mut p = Pair::new(&format!("upgrade-commits-{pieces}"), pieces, true);
        fill(&mut p, 57);
        // Long runs over hour lines: the walk goes by start, so the spans of one run come in many parts.
        let mut rng = Rng(58);
        for t in 0..6 {
            let spans = run(&mut rng, &format!("long{t}"), 9, t * 1000);
            let spans: Vec<Span> = spans.into_iter().enumerate().map(|(i, mut s)| {
                s.started_at = (i as i64 % 5) * HOUR + t * 1000 + i as i64;
                s.ended_at = Some(s.started_at + 4);
                s
            }).collect();
            p.write(spans, false);
        }
        p.commit();
        let long: Vec<String> = (0..6).map(|t| format!("long{t}")).collect();
        p.publish(&long);
        let rule = p.same(&format!("{ctx}, before"));
        let before = reads(p.packed(), &p.model);
        let commits = || testing::COMMIT_TIMES[0].load(Relaxed);
        let at = commits();
        closed(&mut p, |dir, opts| {
            testing::UPGRADE_PART_ROWS.set(5);
            let done = rebuild_same(dir, &Options { max_queued_bytes: 2_000, trace_cache_spans: 4, ..opts.clone() });
            testing::UPGRADE_PART_ROWS.set(0);
            assert!(commits() - at >= 12, "{ctx}: the build made {} commits: the test needs many", commits() - at);
            done
        })
        .unwrap_or_else(|e| panic!("{ctx}: the upgrade failed: {e}"));
        let did: Vec<u64> = testing::UPGRADE_PACKS.iter().map(|n| n.load(Relaxed)).collect();
        // (Each part of the walk keeps frames of its own, so a row is one frame at most. Copies only: `copies_of_several`.)
        let several = copies_of_several(&p.model);
        assert!(did[3] == rule.packed && did[4] <= several && did[5] <= did[4], "{ctx}: carried spans, previews from a row of the source, frames of the source: {did:?}, and {several} copies of ids with several");
        assert_eq!(p.same(&format!("{ctx}, after the upgrade")), rule);
        same_reads(&format!("{ctx}: the store before and after"), &reads(p.packed(), &p.model), &before);
    }
}

/// A pack with no live row is not carried: nothing names its rows. The new folder has no file of it, and the old
/// one keeps it for an undo.
#[test]
fn a_pack_with_no_live_row_is_not_carried() {
    let _one = alone();
    let mut p = Pair::new("upgrade-dead-pack", true, true);
    fill(&mut p, 33);
    // Every trace of the second pack is deleted, and no round ran since: the commit still names the pack.
    for t in p.model.traces().into_iter().filter(|t| t.starts_with("bt")) {
        p.delete(&t);
    }
    p.commit();
    let named = testing::packs(p.packed());
    let status = testing::pack_status(p.packed()).unwrap();
    assert!(named.len() == 2 && status.rows_live > 0, "{named:?} {status:?}");
    let before = reads(p.packed(), &p.model);
    closed(&mut p, |dir, opts| rebuild_same(dir, opts)).unwrap();
    assert_eq!(testing::UPGRADE_PACKS[0].load(Relaxed), 1, "one pack is carried");
    assert_eq!(testing::packs(p.packed()), named[..1].to_vec(), "the new store names the pack with live rows");
    let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
    assert_eq!(names(&live.join("packs")), vec![named[0].2.clone()]);
    assert_eq!(names(&p.dirs[0].join("packs")).len(), 2, "the old copy keeps both files");
    p.same("after the upgrade");
    same_reads("the store before and after", &reads(p.packed(), &p.model), &before);
    // The next pack does not take the id of the pack that was left behind.
    let more = run(&mut Rng(79), "later", 4, 9 * HOUR);
    p.write(more, false);
    p.publish(&["later".to_string()]);
    assert_eq!(testing::packs(p.packed()).iter().map(|n| n.0).collect::<Vec<_>>(), vec![0, 2]);
    p.same("after a new pack");
}

/// A rebuild of an hour makes a pending span again from its record, and the record of a carried span has no text.
/// Nothing in an upgrade makes an hour dirty. With the test hook that does, the upgrade refuses, and the store is
/// the source: never a packed span with no text.
#[test]
fn an_upgrade_never_writes_an_hour_of_carried_spans_again() {
    let _one = alone();
    let mut p = Pair::new("upgrade-dirty", true, true);
    fill(&mut p, 97);
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let before = hashes(&p.dirs[0]);
    testing::DIRTY.set(1);
    let e = rebuild_same(&p.dirs[0], &p.opts[0]).unwrap_err().to_string();
    testing::DIRTY.set(0);
    assert!(e.contains("a packed span of it would lose its text"), "{e}");
    same_files("a refused upgrade", &hashes(&p.dirs[0]), &before);
    assert!(names(&p.dirs[0]).iter().all(|n| !n.starts_with("gen-")), "{:?}", names(&p.dirs[0]));
    p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap(), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
    p.same("after the refused upgrade");
}
