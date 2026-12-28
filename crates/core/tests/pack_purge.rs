//! The tight pack, gate 8: packs made again, the purge, the drop of whole packs, a pack of an older tokenizer
//! (ANU-157; docs/pack-design.md 3.12, 3.14, sections 9 and 13; docs/agent-pack-purge.md). Only in a build with
//! the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_purge`
//!
//! THE STOP RULE OF THE GATE: the planted text in any file. A made-up text is planted, its trace is deleted (or
//! its span replaced, or dropped by time), the store is purged, and then every part of every file of the store
//! folder is unpacked and searched (`pack_purge_support/scan.rs`).
//!
//! THE SECOND RULE: a delete, a replace or a drop of a packed span gives the answers of the control (the same
//! writes into a store with no packs) AT ONCE, before any pack is made again.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)] // the helpers of `pack_job_support/common.rs`: each file uses some

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan, PackWhich};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");

fn plan() -> PackPlan {
    PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
}

fn plan_of(traces: &[&str]) -> PackPlan {
    PackPlan { traces: Some(traces.iter().map(|t| t.to_string()).collect()), ..plan() }
}

fn pack(p: &Pair, plan: &PackPlan) -> testing::Published {
    p.commit();
    match testing::pack_now(p.packed(), plan, None).unwrap() {
        PackOutcome::Done(done) => done,
        other => panic!("the job did not publish: {other:?}"),
    }
}

fn pack_folder(p: &Pair) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs")
}

/// The names in `packs/`, sorted: files and folders.
fn pack_files(p: &Pair) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(pack_folder(p)).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    names.sort();
    names
}

/// `packs/` has the files that the commit names, and no other.
fn only_named_files(when: &str, p: &Pair) {
    let mut named: Vec<String> = testing::packs(p.packed()).into_iter().map(|n| n.2).collect();
    named.sort();
    assert_eq!(pack_files(p), named, "{when}: the files of packs/ and the packs of the commit");
}

/// The small frames of the tests, for the packs that a purge makes again.
fn small_again() {
    testing::PACK_THREAD[3].store(1, Relaxed);
}

/// A run whose texts hold planted words: `shared` in its first input, which every later step sends again; `own[i]`
/// in the output of step i; and a word in an attribute and in the error of its first step (facts: they stay in the
/// index).
fn planted_run(trace: &str, at: i64, shared: &str, own: &[&str], fact: &str) -> Vec<Span> {
    let mut rng = Rng(trace.len() as u64 * 7919 + 5);
    let mut history = format!("{} system rules {shared} and more. ", words(&mut rng, "ps", 60));
    let mut out = Vec::new();
    for (i, word) in own.iter().enumerate() {
        let mut s = Span::new(trace, format!("{trace}-s{i:02}"), if i % 3 == 2 { "tool_call" } else { "model_generation" }, at + i as i64 * 1000);
        s.ended_at = Some(s.started_at + 9);
        s.parent_span_id = (i > 0).then(|| format!("{trace}-s00"));
        s.session_id = Some("s1".into());
        s.user_id = Some("u1".into());
        let said = format!("{} then {word} was said. ", words(&mut rng, &format!("{trace}o{i}"), 25));
        (s.input, s.output) = (history.clone(), said.clone());
        if i == 0 {
            s.attributes = Some(serde_json::json!({ "note": format!("an attribute with {fact} in it") }));
            (s.status, s.error) = (Status::Error, Some(format!("it failed: {fact}")));
        }
        history.push_str(&said);
        out.push(s);
    }
    out
}

/// A count of the spans with this word, in both stores: the same, and given.
fn count_word(p: &Pair, word: &str) -> u64 {
    let f = Filter { text: Some(Text::Words(word.to_string())), ..Default::default() };
    let not = Filter { not: Some(Box::new(f.clone())), ..Default::default() };
    let (a, b) = (p.packed().count(&f).unwrap(), p.control().count(&f).unwrap());
    assert_eq!(a, b, "the count of {word}");
    assert_eq!(p.packed().count(&not).unwrap(), p.control().count(&not).unwrap(), "the count of not {word}");
    a
}

/// The stop rule, on a store with no traffic: a deleted trace and a replaced span, pieces on and off.
#[test]
fn the_planted_text_is_in_no_file_after_a_purge() {
    small_again();
    for pieces in [true, false] {
        let tag = format!("planted-{pieces}");
        let mut p = Pair::with(&tag, Options { durability: Durability::Os, ..options(pieces) }, None, true);
        let mut rng = Rng(31);
        for t in 0..4 {
            let spans = run(&mut rng, &format!("t{t}"), 7, t as i64 * HOUR / 2);
            p.write(spans, false);
            p.commit();
        }
        // The trace that is deleted: five of the words. The trace with a span that is replaced: two more, in the
        // output of that span and at the end of its input. The last word stays, in a trace that lives.
        let [shared, o0, o1, fact, replaced_out, replaced_in, o2, kept] = PLANTED;
        p.write(planted_run("secret", 3 * HOUR, shared, &[o0, o1, o2, o1], fact), false);
        let mut mixed = planted_run("mixed", 4 * HOUR, kept, &["plain", "plain", "plain", "plain", "plain"], "nothing");
        mixed[2].input.push_str(&format!(" and at its end {replaced_in}."));
        mixed[2].output = format!("an output with {replaced_out} in it");
        let old = mixed[2].clone();
        p.write(mixed, false);
        p.commit();
        let gone = [shared, o0, o1, o2, fact, replaced_out, replaced_in];
        let root = p.dirs[0].clone();

        let made = pack(&p, &plan());
        assert!(made.traces.contains(&"secret".to_string()) && made.traces.contains(&"mixed".to_string()));
        p.same("packed");
        assert_eq!(count_word(&p, shared), 4);
        assert_eq!(count_word(&p, replaced_out), 1);

        // The delete and the replace: the answers of the control at once, before any pack is made again.
        for st in p.stores.as_ref().unwrap() {
            let report = st.delete_traces(&DeleteTraces::TraceIds(vec!["secret".into()])).unwrap();
            assert_eq!(report.traces_deleted, 1);
        }
        p.model.spans.retain(|k, _| k.0 != "secret");
        let mut new = old.clone();
        (new.input, new.output) = ("a new input with no secret".into(), "a new output".into());
        p.write(vec![new], true);
        p.commit();
        let rule = p.same("deleted and replaced, no pack made again");
        assert_eq!(rule.dead_rows, 5, "four rows of the deleted trace and the row of the replaced span");
        assert_eq!(testing::packs(p.packed())[0].1, 0, "no pack is made again by a delete");
        for word in gone {
            assert_eq!(count_word(&p, word), 0, "{word} is found by no search at once");
        }
        assert_eq!(count_word(&p, kept), 4);
        // The dead rows still hold their text: the look sees it in the pack. (So the look does read a pack.)
        let (places, looked) = found(&root, &gone);
        assert!(places.iter().any(|x| x.starts_with("a row of a pack")), "{places:?}");
        assert!(places.iter().any(|x| x.starts_with("a word of a pack")), "{places:?}");
        assert!(looked.packs == 1 && looked.pack_rows > 30 && looked.zstd_frames > 10 && looked.terms > 100 && looked.documents > 30, "{looked:?}");

        // The purge.
        let report = p.packed().purge_deleted().unwrap();
        p.control().purge_deleted().unwrap();
        assert_eq!((report.packs_made_again, report.packs_removed, report.pack_rows_emptied), (1, 0, 5), "{report:?}");
        assert!(report.pack_bytes_after < report.pack_bytes_before, "{report:?}");
        let (places, looked) = found(&root, &gone);
        assert!(places.is_empty(), "pieces {pieces}: the planted text is in a file after the purge: {places:#?}");
        assert!(looked.packs == 1 && looked.pack_rows > 30, "{looked:?}");
        // The word that lives is still there: the look would see a word in a pack that was made again.
        let (places, _) = found(&root, &[kept]);
        assert!(places.iter().any(|x| x.starts_with("a row of a pack")) && places.iter().any(|x| x.starts_with("a word of a pack")), "{places:?}");
        let rule = p.same("purged");
        assert_eq!(rule.dead_rows, 5, "the rows keep their numbers: five rows have no document");
        let status = testing::pack_status(p.packed()).unwrap();
        assert_eq!((status.rows_dead, status.rows_emptied, status.packs), (0, 5, 1), "{status:?}");
        assert_eq!(testing::packs(p.packed())[0].1, 1, "the pack has its next generation");
        only_named_files("purged", &p);
        assert_eq!(count_word(&p, kept), 4);

        // A second purge has nothing to do: an emptied row is not dead.
        let again = p.packed().purge_deleted().unwrap();
        assert_eq!((again.packs_made_again, again.packs_removed), (0, 0), "{again:?}");
        assert_eq!(testing::packs(p.packed())[0].1, 1);

        // After a new open.
        p.reopen();
        let (places, _) = found(&root, &gone);
        assert!(places.is_empty(), "pieces {pieces}: the planted text is in a file after a new open: {places:#?}");
        p.same("purged and opened again");
        only_named_files("opened again", &p);
        let status = testing::pack_status(p.packed()).unwrap();
        assert_eq!((status.rows_dead, status.rows_emptied), (0, 5), "the commit keeps the count of emptied rows: {status:?}");
    }
}
