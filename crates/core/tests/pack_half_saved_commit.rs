//! The fifth integration of the packs (ANU-157): a save of `meta.json` that half worked (F230 of main) in a store with
//! packs, and the kept segments of a copy next to an upgrade (gates 7 and 9a). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_half_saved_commit`
//!
//! After such a save the caller gets an error, the memory has the commit of before, and the disk has the new one. So
//! nothing may remove a pack file by what the memory says: the new `meta.json` can name it.
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan, PackWhich};
use magpiedb::upgrade::rebuild_same;
use magpiedb::*;

include!("pack_job_support/common.rs");

/// One test at a time: the fault, the shape of the packs and the switches of an upgrade are of the whole process.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    testing::PACK_THREAD[3].store(1, Relaxed);
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn live(p: &Pair) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap()
}

/// The next save of `meta.json` in the traces index, or in the span index, half works: the file has its new name, and
/// the flush of its folder fails.
fn fault(p: &Pair, traces: bool) {
    let folder = if traces { live(p).join("traces") } else { live(p) };
    *testing::FAIL_FOLDER_FLUSH.lock().unwrap() = Some(folder);
}

fn pack_files(p: &Pair) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(live(p).join("packs")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    names.sort();
    names
}

/// The names of the packs that the `meta.json` on the disk names, of the files `had`.
fn named_on_disk(p: &Pair, had: &[String]) -> Vec<String> {
    let meta = std::fs::read_to_string(live(p).join("meta.json")).unwrap();
    had.iter().filter(|n| meta.contains(n.as_str())).cloned().collect()
}

/// Waits for the merges of the store with packs. A swap can leave a segment mostly dead, and the writer then writes it
/// again in the background (D-pack-fs-8). The end of such a merge saves `meta.json` too, so without this wait the
/// fault of a test can meet that save and not the one that the test names.
fn settle(p: &Pair) {
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while testing::joining(p.packed()) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!testing::joining(p.packed()), "the merges of the store did not end");
}

/// After the fault: it was met, the writer has failed, and every pack that the disk names is there. Then the next
/// open: each accepted span one time (every read is the read of the control and what was written), the files of
/// `packs/` are the packs of the commit, and the store goes on: a write, a pack, a purge. Returns the packs after the
/// open: (id, generation).
fn after(when: &str, p: &mut Pair) -> Vec<(u64, u32)> {
    assert!(testing::FAIL_FOLDER_FLUSH.lock().unwrap().is_none(), "{when}: no save met the fault");
    assert!(matches!(p.packed().health(), Health::Failed(_)), "{when}: {:?}", p.packed().health());
    // A purge of the failed store is an error, and it takes nothing away.
    assert!(p.packed().purge_deleted().is_err(), "{when}: a purge of a failed store");
    let [st, control] = p.stores.take().unwrap();
    assert!(st.close().is_err(), "{when}: the close of a failed store");
    control.close().unwrap();
    let there = pack_files(p);
    let meta = std::fs::read_to_string(live(p).join("meta.json")).unwrap();
    assert_eq!(meta.matches(".pack").count(), named_on_disk(p, &there).len(), "{when}: the commit on the disk names a pack file that is not there: {there:?}");
    p.stores = Some([Store::open(&p.dirs[0], p.opts[0].clone()).unwrap_or_else(|e| panic!("{when}: {e}")), Store::open(&p.dirs[1], p.opts[1].clone()).unwrap()]);
    p.same(&format!("{when}, after the open"));
    let count = |st: &Store| st.count(&Filter::default()).unwrap();
    assert_eq!(count(p.packed()), count(p.control()), "{when}: the number of spans");
    let packs = testing::packs(p.packed());
    let mut named: Vec<String> = packs.iter().map(|n| n.2.clone()).collect();
    named.sort();
    assert_eq!(pack_files(p), named, "{when}: the files of packs/ and the packs of the commit");
    let mut rng = Rng(99);
    p.write(run(&mut rng, "later", 5, 9 * HOUR), false);
    p.publish(&["later".to_string()]);
    p.delete("later");
    p.commit();
    p.packed().purge_deleted().unwrap();
    p.same(&format!("{when}, the work after it"));
    packs.into_iter().map(|n| (n.0, n.1)).collect()
}

/// A store with two packs, a run that is live, and its control. The durability of a product: the log is kept.
fn two_packs(tag: &str, pieces: bool) -> Pair {
    let opts = Options { durability: Durability::Os, ..options(pieces) };
    let mut p = Pair::with(tag, opts, None, false);
    let mut rng = Rng(17);
    for (i, t) in ["a", "b", "c", "d", "live"].iter().enumerate() {
        p.write(run(&mut rng, t, 6, i as i64 * HOUR), false);
    }
    p.publish(&["a".to_string(), "b".into()]);
    p.publish(&["c".to_string(), "d".into()]);
    assert_eq!(testing::packs(p.packed()).len(), 2);
    settle(&p);
    p
}

/// A COMMIT of writes and of a delete of a packed run, with the fault in each index.
#[test]
fn a_commit_that_half_saved_loses_no_span_and_no_pack() {
    let _one = alone();
    for (pieces, traces) in [(true, true), (true, false), (false, true), (false, false)] {
        let when = format!("pieces {pieces}, the fault in the traces index {traces}");
        let mut p = two_packs("int5-commit", pieces);
        p.write(run(&mut Rng(5), "new", 6, 7 * HOUR), false);
        p.delete("a");
        // (The delete commits. The write after it waits for the commit that meets the fault.)
        p.write(run(&mut Rng(6), "new2", 6, 7 * HOUR), false);
        let mut again = p.model.spans[&("c".to_string(), "c-s01".to_string())][0].clone();
        again.output = "another made-up text".into();
        p.write(vec![again], true); // a packed span replaced: it is live now
        settle(&p);
        fault(&p, traces);
        assert!(p.packed().commit().is_err(), "{when}");
        p.control().commit().unwrap();
        assert_eq!(after(&when, &mut p), vec![(0, 0), (1, 0)], "{when}");
    }
}

/// A PUBLISH (gate 5). The swap commit is of the span index alone; with a write that waits, a commit of both comes
/// before it. The job says an error, and its file stays: the commit on the disk may name it.
#[test]
fn a_publish_that_half_saved_loses_no_span_and_no_pack() {
    let _one = alone();
    for (waits, traces) in [(false, false), (true, true), (true, false)] {
        for pieces in [true, false] {
            let when = format!("pieces {pieces}, a write waits {waits}, the fault in the traces index {traces}");
            let mut p = two_packs("int5-publish", pieces);
            let plan = PackPlan { traces: Some(vec!["live".into()]), quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) };
            let late = run(&mut Rng(8), "late", 4, 8 * HOUR);
            // At step 2 the pack is made and the writer is not asked yet.
            let st = p.packed();
            let mut look = |step: u64| {
                if step == 2 {
                    if waits {
                        st.write(late.clone()).unwrap();
                    }
                    fault(&p, traces);
                }
            };
            let done = testing::pack_now(st, &plan, Some(&mut look));
            assert!(!matches!(done, Ok(PackOutcome::Done(_))), "{when}: {done:?}");
            if waits {
                p.control().write(late.clone()).unwrap();
                p.control().commit().unwrap();
                for s in late {
                    p.model.spans.insert((s.trace_id.clone(), s.span_id.clone()), vec![s]);
                }
            }
            // With no write that waits the fault is in the swap commit: the disk has it, with its pack.
            let want: Vec<(u64, u32)> = if waits { vec![(0, 0), (1, 0)] } else { vec![(0, 0), (1, 0), (2, 0)] };
            assert_eq!(after(&when, &mut p), want, "{when}");
        }
    }
}

/// A PURGE AND A ROUND that make a pack again (gate 8): the commit that names the new generation half saves. The purge
/// is an error. Its sweep of `packs/` (the repair of the review of gate 8) must not take the new file: the memory
/// does not name it, and the disk does.
#[test]
fn a_purge_that_half_saved_its_packs_loses_no_pack() {
    let _one = alone();
    for (pieces, purge) in [(true, true), (true, false), (false, true), (false, false)] {
        let when = format!("pieces {pieces}, a purge {purge}");
        let mut p = two_packs("int5-purge", pieces);
        p.delete("a");
        p.commit();
        settle(&p);
        // The merges of a purge save `meta.json` too. The fault must meet the commit after them: it is set when the file
        // of the new generation is there.
        let (folder, over) = (live(&p).join("packs"), AtomicBool::new(false));
        let done = std::thread::scope(|scope| {
            scope.spawn(|| {
                let new = || std::fs::read_dir(&folder).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("0-1-"));
                while !new() && !over.load(Relaxed) {
                    std::thread::yield_now();
                }
                fault(&p, false);
            });
            let done = match purge {
                true => p.packed().purge_deleted().map(drop),
                false => testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape())).map(drop),
            };
            over.store(true, Relaxed);
            done
        });
        assert!(done.is_err(), "{when}: the caller was told that it went well");
        assert_eq!(after(&when, &mut p), vec![(0, 1), (1, 0)], "{when}");
    }
}

/// A DROP BY TIME that lets a whole pack go (gate 8), with the fault in each index. The open ends the drop.
#[test]
fn a_drop_that_half_saved_loses_no_pack_that_is_named() {
    let _one = alone();
    for traces in [true, false] {
        let when = format!("a drop, the fault in the traces index {traces}");
        let mut p = two_packs("int5-drop", true);
        // Every run that starts before the fourth day goes: all but these.
        p.write(run(&mut Rng(3), "young", 5, 100 * HOUR), false);
        p.publish(&["young".to_string()]);
        settle(&p);
        fault(&p, traces);
        let cut = 96 * HOUR;
        assert!(p.packed().drop_before(cut).is_err(), "{when}");
        p.control().drop_before(cut).unwrap();
        p.model.spans.retain(|k, _| k.0 == "young");
        let packs = after(&when, &mut p);
        assert!(packs.contains(&(2, 0)), "{when}: {packs:?}");
    }
}

/// THE KEPT SEGMENTS OF A COPY (gate 7, finding 1) next to an upgrade in place that reads every row (D-pack-int4-2): a
/// store and its copy in one process each delete another run at the same delete number, while a third folder, a copy
/// too, is upgraded. Every answer is the one of its own store, and the upgrade takes nothing of the account.
#[test]
fn a_store_its_copy_and_an_upgrade_of_a_copy_do_not_share_segments() {
    let _one = alone();
    let mut p = two_packs("int5-copies", true);
    let word = Filter { text: Some(Text::words("made-up common")), ..Default::default() };
    for t in ["x", "y"] {
        let spans: Vec<Span> = (0..3)
            .map(|i| {
                let mut s = Span::new(t, format!("{t}{i}"), "tool_call", 6 * HOUR + i);
                s.input = format!("a made-up common text {t} {i} {}", "word ".repeat(100));
                s
            })
            .collect();
        p.write(spans, false);
    }
    p.publish(&["x".to_string(), "y".into()]);
    let opts = p.opts[0].clone();
    let copies = ["copy", "third"].map(|n| p._dir.join(n));
    for to in &copies {
        p.packed().backup(to).unwrap();
    }
    // Both open now, from the same files: so their next deletes have the same number (planted: with one table for the
    // process and no new open here, this test passed).
    p.reopen();
    let copy = Store::open(&copies[0], opts.clone()).unwrap();
    let over = AtomicBool::new(false);
    let asked = AtomicU64::new(0);
    // Both ask before the deletes: what a search keeps of a segment is there.
    assert_eq!((p.packed().count(&word).unwrap(), copy.count(&word).unwrap()), (6, 6));
    p.packed().delete_trace("x").unwrap();
    copy.delete_trace("y").unwrap();
    p.packed().commit().unwrap();
    copy.commit().unwrap();
    std::thread::scope(|scope| {
        for (st, run) in [(p.packed(), "y"), (&copy, "x")] {
            let (over, asked, word) = (&over, &asked, &word);
            scope.spawn(move || {
                while !over.load(Relaxed) {
                    let q = SearchQuery { filter: word.clone(), limit: 10, ..Default::default() };
                    let got: BTreeSet<String> = st.search_query(&q).unwrap().spans.into_iter().map(|s| s.trace_id).collect();
                    assert_eq!((st.count(word).unwrap(), got), (3, BTreeSet::from([run.to_string()])));
                    asked.fetch_add(1, Relaxed);
                }
            });
        }
        testing::UPGRADE_UNPACK.store(u64::MAX, Relaxed);
        let upgraded = (0..3).try_for_each(|_| rebuild_same(&copies[1], &opts).map(drop).and_then(|()| upgrade::undo(&copies[1], false).map(drop)));
        let last = upgraded.and_then(|()| rebuild_same(&copies[1], &opts).map(drop));
        testing::UPGRADE_UNPACK.store(0, Relaxed);
        while asked.load(Relaxed) < 20 {
            std::thread::sleep(Duration::from_millis(1));
        }
        over.store(true, Relaxed);
        last.unwrap();
    });
    let third = Store::open(&copies[1], opts).unwrap();
    assert_eq!(third.count(&word).unwrap(), 6);
    println!("AN UPGRADE NEXT TO A STORE AND ITS COPY: {} rounds of questions", asked.load(Relaxed));
    for st in [third, copy] {
        st.close().unwrap();
    }
}
