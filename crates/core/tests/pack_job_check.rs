//! The tight pack, gate 5: the check before a publish (ANU-157; docs/pack-design.md 5.3; docs/agent-pack-job.md).
//! Only in a build with the test format.
//!
//! A job that makes a wrong pack file, or wrong documents, publishes nothing: no commit, no file left, the traces
//! stay live with every text, and the status shows the error. Step 6 of the check (the documents of the new segment)
//! is the only guard, with rule I4, against two documents that name one row: no reader sees that fault.
//!
//! The switch of the wrong documents is for the whole process (`testing::publish_wrong`): this file has one test.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan};
use magpiedb::*;

include!("pack_job_support/common.rs");

/// Each wrong document of `testing::publish_wrong` with the check on, and what step 6 says of it.
const WRONG_DOCUMENTS: [(u64, &str); 9] = [
    (101, "words in the list of the field \"input\""),
    (102, "two documents name the row 0"),
    (103, "names the row 4000000000"),
    (104, "has the pack numbers []"),
    (105, "words in the list of the field \"w_in\""),
    (106, "values in the column p_in"),
    (107, "does not have the facts of its source document"),
    (108, "has the pack numbers [7]"),
    (109, "does not have the facts of its source document"),
];

/// Wrong pack writers (`pack::write::testing::plant`), each with a word of what the check of the file says. The
/// tests of the check itself are `tests/pack_write.rs`: here, that a job with such a writer publishes nothing.
const WRONG_WRITERS: [u32; 4] = [1, 5, 9, 13];

#[test]
fn a_job_whose_check_fails_publishes_nothing() {
    let mut p = Pair::new("check", true, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
        p.commit();
    }
    let plan = PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) };
    let folder = magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs");
    // No file of a job is left in the folder of the span index either, with no commit between (F2 of the review).
    let index = || std::fs::read_dir(folder.parent().unwrap()).unwrap().filter(|e| e.as_ref().unwrap().file_type().unwrap().is_file()).count();
    let index_before = index();
    let files = || std::fs::read_dir(&folder).map_or(0, |d| d.count());
    let mut failed = 0;
    let nothing_changed = |p: &Pair, what: &str, failed: u64, says: &str| {
        let rule = p.same(what);
        assert_eq!((rule.packed, rule.packs), (0, 0), "{what}: something was published");
        assert_eq!(files(), 0, "{what}: a file of the job is left in packs/");
        assert_eq!(index(), index_before, "{what}: a file of the job is left in the folder of the span index");
        let status = testing::pack_status(p.packed()).unwrap();
        assert_eq!((status.jobs_failed, status.jobs_done), (failed, 0), "{what}");
        assert!(status.last_error.as_ref().is_some_and(|e| e.contains(says)), "{what}: the status shows the error: {:?}", status.last_error);
    };
    // 1. Wrong documents, a right file: step 6.
    for (how, says) in WRONG_DOCUMENTS {
        testing::publish_wrong(how);
        let out = testing::pack_now(p.packed(), &plan, None).unwrap();
        testing::publish_wrong(0);
        match &out {
            PackOutcome::Failed(why) => assert!(why.contains("step 6") && why.contains(says), "wrong documents {how}: {why}"),
            other => panic!("wrong documents {how}: the job did not fail: {other:?}"),
        }
        failed += 1;
        nothing_changed(&p, &format!("wrong documents {how}"), failed, says);
    }
    // 2. A wrong file: steps 1 to 5.
    let mut seen = 0;
    for bug in WRONG_WRITERS {
        magpiedb::internals::pack::write::testing::plant(bug);
        let out = testing::pack_now(p.packed(), &plan, None).unwrap();
        magpiedb::internals::pack::write::testing::plant(0);
        match &out {
            PackOutcome::Failed(why) => {
                assert!(why.contains("the pack was not published"), "wrong writer {bug}: {why}");
                failed += 1;
                seen += 1;
                nothing_changed(&p, &format!("wrong writer {bug}"), failed, "the pack was not published");
            }
            // A bug that these texts do not wake makes a right file.
            PackOutcome::Done(_) => panic!("wrong writer {bug}: the job published. Take a bug that these texts wake"),
            other => panic!("wrong writer {bug}: {other:?}"),
        }
    }
    assert_eq!(seen, WRONG_WRITERS.len());
    // 3. With right documents and a right writer the same job publishes.
    match testing::pack_now(p.packed(), &plan, None).unwrap() {
        PackOutcome::Done(made) => assert_eq!(made.rows, 48),
        other => panic!("{other:?}"),
    }
    let rule = p.same("after the right job");
    assert_eq!((rule.packed, rule.packs, rule.dead_rows), (48, 1, 0));
    assert_eq!(files(), 1);
}
