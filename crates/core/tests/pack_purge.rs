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

/// The small frames of the tests, for the packs that a purge makes again. And one test of this file at a time: a
/// test reads counts of the whole process (the searches of packs), and one sets a wrong writer for its thread.
fn small_again() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    testing::PACK_THREAD[3].store(1, Relaxed);
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn generations(p: &Pair) -> Vec<(u64, u32)> {
    testing::packs(p.packed()).into_iter().map(|n| (n.0, n.1)).collect()
}

fn again(p: &Pair, which: PackWhich) -> testing::PackAgainReport {
    testing::pack_again(p.packed(), which, Some(small_shape())).unwrap()
}

/// `n` runs of `steps` steps, each run in an hour of its own, committed.
fn runs(p: &mut Pair, seed: u64, tag: &str, n: usize, steps: usize, first_hour: i64) -> Vec<String> {
    let mut rng = Rng(seed);
    let mut ids = Vec::new();
    for t in 0..n {
        let trace = format!("{tag}{t}");
        let mut spans = run(&mut rng, &trace, steps, 0);
        // All spans of a run in its hour: a drop by time takes whole runs.
        for (i, s) in spans.iter_mut().enumerate() {
            s.started_at = (first_hour + t as i64) * HOUR + i as i64 * 1000;
            s.ended_at = Some(s.started_at + 9);
        }
        p.write(spans, false);
        ids.push(trace);
    }
    p.commit();
    ids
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
    let _one = small_again();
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

/// Section 9, drop by time: the documents go, and the answers are those of the control at once. A pack with no live
/// row leaves the payload at the commit of the drop, and its file goes after it. A pack that keeps a row stays as it
/// is, and the purge makes it again.
#[test]
fn a_drop_lets_a_pack_with_no_live_row_go_at_its_commit() {
    let _one = small_again();
    for pieces in [true, false] {
        let mut p = Pair::with(&format!("drop-{pieces}"), Options { durability: Durability::Os, ..options(pieces) }, None, true);
        let [old_word, mid_word, new_word, ..] = PLANTED;
        // Pack 0: the hours 0 to 3, all old. Pack 1: the hours 10 to 13, of which the drop takes two. Pack 2: later.
        let mut old = runs(&mut p, 5, "a", 3, 6, 0);
        p.write(planted_run("olds", 3 * HOUR, old_word, &["x", "x", "x"], "nothing"), false);
        old.push("olds".into());
        let all_old: Vec<&str> = old.iter().map(String::as_str).collect();
        let first = pack(&p, &plan_of(&all_old));
        let mut mid = runs(&mut p, 6, "b", 3, 6, 10);
        p.write(planted_run("mids", 10 * HOUR + 5000, mid_word, &["x", "x", "x"], "nothing"), false);
        mid.push("mids".into());
        let second = pack(&p, &plan_of(&mid.iter().map(String::as_str).collect::<Vec<_>>()));
        let late = runs(&mut p, 7, "c", 2, 6, 20);
        p.write(planted_run("news", 21 * HOUR, new_word, &["x", "x", "x"], "nothing"), false);
        pack(&p, &plan_of(&[late[0].as_str(), late[1].as_str(), "news"]));
        assert_eq!(generations(&p), vec![(0, 0), (1, 0), (2, 0)]);
        p.same("three packs");
        let root = p.dirs[0].clone();

        // The drop: every span before hour 12. Pack 0 has no live row after it, pack 1 keeps the hours 12 and 13.
        for st in p.stores.as_ref().unwrap() {
            let report = st.drop_before(12 * HOUR).unwrap();
            assert!(report.spans_dropped > 20 && report.traces_dropped == 7, "{report:?}");
        }
        p.model.spans.retain(|_, copies| copies[0].started_at >= 12 * HOUR);
        assert_eq!(generations(&p), vec![(1, 0), (2, 0)], "pack 0 left the commit at the drop, pack 1 is not made again by it");
        only_named_files("dropped", &p);
        assert!(!pack_folder(&p).join(&first.file).exists() && pack_folder(&p).join(&second.file).exists());
        let rule = p.same("dropped, no pack made again");
        assert!(rule.dead_rows >= 15, "pack 1 has the rows of two dropped runs: {rule:?}");
        for word in [old_word, mid_word] {
            assert_eq!(count_word(&p, word), 0, "{word} is found by no search at once");
        }
        assert_eq!(count_word(&p, new_word), 3);
        // The text of pack 1 is still in its file, and the text of pack 0 is in dead documents of the index at most.
        let (places, _) = found(&root, &[mid_word]);
        assert!(places.iter().any(|x| x.starts_with("a row of a pack")), "{places:?}");
        let (places, _) = found(&root, &[old_word]);
        assert!(!places.iter().any(|x| x.contains("pack")), "the file of a pack with no live row is gone: {places:?}");

        // A reopen right after the drop: the same.
        p.reopen();
        assert_eq!(generations(&p), vec![(1, 0), (2, 0)]);
        p.same("dropped and opened again");

        // The purge: pack 1 is made again, and no file has a dropped text.
        let report = p.packed().purge_deleted().unwrap();
        p.control().purge_deleted().unwrap();
        assert_eq!((report.packs_made_again, report.packs_removed), (1, 0), "{report:?}");
        assert_eq!(generations(&p), vec![(1, 1), (2, 0)]);
        let (places, looked) = found(&root, &[old_word, mid_word]);
        assert!(places.is_empty(), "pieces {pieces}: a dropped text is in a file after the purge: {places:#?}");
        assert!(looked.packs == 2, "{looked:?}");
        p.same("dropped and purged");
        only_named_files("purged", &p);

        // A drop that takes every row of the two packs that are left: both go, and the folder is empty.
        for st in p.stores.as_ref().unwrap() {
            st.drop_before(40 * HOUR).unwrap();
        }
        p.model.spans.clear();
        assert_eq!(generations(&p), vec![]);
        only_named_files("all dropped", &p);
        p.same("all dropped");
        // The next pack gets a new id: an id is never used again.
        let more = runs(&mut p, 8, "d", 2, 5, 50);
        pack(&p, &plan_of(&[more[0].as_str(), more[1].as_str()]));
        assert_eq!(generations(&p), vec![(3, 0)]);
        p.same("a pack after all were dropped");
    }
}

/// Section 9: a pack is made again when more than a third of its rows are dead. Rows that an earlier round emptied do
/// not count, or it never ends. A pack with no live row leaves. The answers are those of the control at every step.
#[test]
fn a_pack_with_more_than_a_third_of_its_rows_dead_is_made_again() {
    let _one = small_again();
    for pieces in [true, false] {
        let mut p = Pair::new(&format!("third-{pieces}"), pieces, true);
        // 9 runs of 6 rows in pack 0 (54 rows), 3 runs in pack 1.
        let a = runs(&mut p, 11, "a", 9, 6, 0);
        pack(&p, &plan_of(&a.iter().map(String::as_str).collect::<Vec<_>>()));
        let b = runs(&mut p, 12, "b", 3, 6, 20);
        pack(&p, &plan_of(&b.iter().map(String::as_str).collect::<Vec<_>>()));
        let status = |p: &Pair| {
            let s = testing::pack_status(p.packed()).unwrap();
            (s.rows, s.rows_live, s.rows_dead, s.rows_emptied)
        };
        assert_eq!(status(&p), (72, 72, 0, 0));
        // Three of nine runs deleted: exactly a third of pack 0. Not more than a third: nothing happens.
        for t in &a[..3] {
            p.delete(t);
        }
        p.commit();
        assert_eq!(status(&p), (72, 54, 18, 0));
        let report = again(&p, PackWhich::Rule);
        assert!(report.again.is_empty() && report.let_go.is_empty(), "exactly a third is not more than a third: {report:?}");
        assert_eq!(generations(&p), vec![(0, 0), (1, 0)]);
        p.same("a third dead");
        // One span more is replaced: its old row is dead too. Now the pack is made again, and only this pack.
        let mut x = span_of(&p, &a[4], 2);
        x.output = "another output".into();
        p.write(vec![x], true);
        p.commit();
        p.same("more than a third dead, not made again yet");
        let report = again(&p, PackWhich::Rule);
        assert_eq!((report.again.clone(), report.let_go.clone(), report.rows_emptied), (vec![(0, 1)], vec![], 19), "{report:?}");
        assert!(report.bytes_after < report.bytes_before, "{report:?}");
        assert_eq!(generations(&p), vec![(0, 1), (1, 0)]);
        assert_eq!(status(&p), (72, 53, 0, 19));
        p.same("made again");
        only_named_files("made again", &p);
        // The 19 empty rows are not dead: with 12 more dead rows of 54 (under a third) nothing happens, for ever.
        for t in &a[3..4] {
            p.delete(t);
        }
        p.commit();
        for _ in 0..3 {
            let report = again(&p, PackWhich::Rule);
            assert!(report.again.is_empty(), "an emptied row counted as dead: {report:?}");
        }
        assert_eq!(status(&p).3, 19);
        // Every row of pack 1 dies: it leaves, with no new file.
        for t in &b {
            p.delete(t);
        }
        p.commit();
        p.same("pack 1 has no live row, not let go yet");
        let report = again(&p, PackWhich::Rule);
        assert_eq!((report.again.clone(), report.let_go.clone()), (vec![], vec![1]), "{report:?}");
        assert_eq!(generations(&p), vec![(0, 1)]);
        only_named_files("let go", &p);
        p.same("pack 1 let go");
        // The third generation, by the purge rule (every dead row), and a reopen.
        let report = again(&p, PackWhich::EveryDead);
        assert_eq!(report.again, vec![(0, 2)], "{report:?}");
        p.reopen();
        assert_eq!(generations(&p), vec![(0, 2)]);
        let rule = p.same("the third generation, opened again");
        assert_eq!(rule.rows, 54);
        only_named_files("opened again", &p);
        let s = testing::pack_status(p.packed()).unwrap();
        assert_eq!((s.rows_dead, s.rows_emptied + s.rows_live), (0, 54), "{s:?}");
    }
}

fn span_of(p: &Pair, trace: &str, i: usize) -> Span {
    p.model.spans[&(trace.to_string(), format!("{trace}-s{i:02}"))][0].clone()
}

/// Design 3.12: a pack whose lists were made by an older tokenizer is read. Its texts are right, a text condition
/// uses no list of it (the text of each row says), and the rule of the background makes it again.
#[test]
fn a_pack_of_an_older_tokenizer_is_read_and_made_again() {
    let _one = small_again();
    let mut p = Pair::new("old-words", true, true);
    let a = runs(&mut p, 21, "a", 4, 7, 0);
    // The writer of this thread says "tokenizer 0" in the footer (a test switch of the writer).
    magpiedb::internals::pack::write::testing::plant(40);
    let made = pack(&p, &plan_of(&a.iter().map(String::as_str).collect::<Vec<_>>()));
    magpiedb::internals::pack::write::testing::plant(0);
    let file = std::fs::read(pack_folder(&p).join(&made.file)).unwrap();
    let footer = |bytes: &[u8]| magpiedb::internals::pack::format::Footer::read(bytes.len() as u64, |at, n| Ok(bytes[at as usize..at as usize + n].to_vec())).unwrap();
    assert_eq!(footer(&file).tokenizer + 1, magpiedb::internals::pack::format::TOKENIZER, "the file has an older number");
    // A later number is still refused: only an older one is read.
    assert!(magpiedb::internals::pack::format::Footer::read(1, |_, _| Ok(vec![])).is_err());
    let b = runs(&mut p, 22, "b", 2, 7, 30);
    pack(&p, &plan_of(&[b[0].as_str(), b[1].as_str()]));
    p.reopen();
    p.same("a pack of an older tokenizer and one of this build");
    // Text conditions: the counts of the control, and no row of the old pack is answered by a list.
    let word = span_of(&p, &a[1], 0).input.split(' ').find(|w| w.starts_with("sysw")).unwrap().to_string();
    let asks = |p: &Pair| {
        let mut n = 0;
        for text in [Text::Words(word.clone()), Text::Phrase(word.clone()), Text::Contains(word[1..].to_string()), Text::Prefix(word[..word.len() - 1].to_string())] {
            let has = Filter { text: Some(text.clone()), ..Default::default() };
            let not = Filter { not: Some(Box::new(has.clone())), ..Default::default() };
            for f in [has, not] {
                let want = p.control().count(&f).unwrap();
                assert_eq!(p.packed().count(&f).unwrap(), want, "{text:?}");
                n += want;
            }
        }
        n
    };
    let before = testing::pack_search_counts();
    assert!(asks(&p) > 20);
    let after = testing::pack_search_counts();
    // Only the pack of trace group b can answer by its lists, and it has no row with the word.
    let old_only = Filter { text: Some(Text::Words(word.clone())), to: Some(20 * HOUR), ..Default::default() };
    let before_old = testing::pack_search_counts();
    assert_eq!(p.packed().count(&old_only).unwrap(), p.control().count(&old_only).unwrap());
    let after_old = testing::pack_search_counts();
    assert_eq!(after_old[6] - before_old[6], 0, "a list of a pack of an older tokenizer answered a row");
    assert!(after_old[7] - before_old[7] > 0, "the texts of its rows were not looked at");
    assert!(after[7] > before[7]);
    // The rule of the background makes it again, with the tokenizer of this build, and only it.
    let report = again(&p, PackWhich::Rule);
    assert_eq!((report.again.clone(), report.rows_emptied), (vec![(0, 1)], 0), "{report:?}");
    assert_eq!(generations(&p), vec![(0, 1), (1, 0)]);
    let new = testing::packs(p.packed())[0].2.clone();
    assert_eq!(footer(&std::fs::read(pack_folder(&p).join(new)).unwrap()).tokenizer, magpiedb::internals::pack::format::TOKENIZER);
    p.same("made again with the tokenizer of this build");
    let before_new = testing::pack_search_counts();
    assert_eq!(p.packed().count(&old_only).unwrap(), p.control().count(&old_only).unwrap());
    let after_new = testing::pack_search_counts();
    assert!(after_new[6] - before_new[6] > 0, "the lists of the new file answer");
    assert!(asks(&p) > 20);
    assert!(again(&p, PackWhich::Rule).again.is_empty(), "a pack of this build is not made again");
    only_named_files("made again", &p);
}

/// Section 7.1: a reader that follows the writer, and a read that is open in the writer's own store, over a delete
/// and a purge. Each has the packs of ITS commit: the old generation with the old searcher, never the new file
/// with a searcher that still shows the deleted span.
#[test]
fn a_reader_over_a_purge_has_the_packs_of_its_commit() {
    let _one = small_again();
    // A read-only store moves on by itself after a moment. On a busy machine it can be there before the test has read its
    // old commit: then the test says nothing, and begins again with a new store.
    assert!((0..20).any(|_| a_reader_over_a_purge()), "the reader never stayed at its commit for the reads of the test");
}

/// False: the reader moved on before every read of its old commit was made.
fn a_reader_over_a_purge() -> bool {
    let mut p = Pair::new("reader", true, true);
    let a = runs(&mut p, 31, "a", 6, 6, 0);
    pack(&p, &plan_of(&a.iter().map(String::as_str).collect::<Vec<_>>()));
    let reader = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts[0].clone() }).unwrap();
    same_reads("a reader before the delete", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    let before = p.model.clone();
    let whole = lines(p.control().export(&ExportQuery::default()).unwrap());
    // An export of the writer's store that is open over the delete and the purge: it reads its own snapshot.
    let open_export = p.packed().export(&ExportQuery::default()).unwrap();
    p.delete(&a[0]);
    p.delete(&a[3]);
    p.commit();
    let report = p.packed().purge_deleted().unwrap();
    p.control().purge_deleted().unwrap();
    assert_eq!(report.packs_made_again, 1);
    assert_eq!(lines(open_export), whole, "an export that was open before the purge has every text of its snapshot");
    // The reader still shows its old commit, with the deleted spans: their texts are those of the old file, which it
    // holds open. Never an empty text.
    let all: usize = before.spans.values().map(|c| c.len()).sum();
    for ((t, s), copies) in &before.spans {
        let got = reader.get_span(t, s).unwrap();
        // (It can stand at the commit of the delete too: the old pack, and fewer spans.)
        if testing::packs(&reader)[0].1 != 0 || reader.count(&Filter::default()).unwrap() != all as u64 {
            return false;
        }
        let got = got.unwrap();
        assert!(copies.iter().any(|c| c.input == got.input && c.output == got.output), "the reader of the old commit gives another text for {s}");
    }
    reader.refresh().unwrap();
    assert_eq!(testing::packs(&reader)[0].1, 1);
    same_reads("a reader after the purge", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    testing::pack_rule(&reader).unwrap();
    // A reader that opens now.
    let fresh = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts[0].clone() }).unwrap();
    same_reads("a reader that opens after the purge", &reads(&fresh, &p.model), &reads(p.control(), &p.model));
    true
}

/// The stop rule with a job at that moment: a job reads the planted trace into a new pack, the trace is deleted and
/// the store purged from another thread. The purge waits for the end of the job, and then no file has the text:
/// not the pack of the job, not its temporary files, not its segment.
#[test]
fn a_purge_next_to_a_job_that_writes_the_planted_text() {
    let _one = small_again();
    for at_step in [11, 10, 1, 2, 12] {
        let mut p = Pair::with(&format!("job-{at_step}"), Options { durability: Durability::Os, ..options(true) }, None, true);
        let a = runs(&mut p, 41, "a", 3, 6, 0);
        let [shared, o0, o1, fact, ..] = PLANTED;
        p.write(planted_run("secret", 5 * HOUR, shared, &[o0, o1, o0], fact), false);
        p.commit();
        let gone = [shared, o0, o1, fact];
        let root = p.dirs[0].clone();
        let packed = p.packed();
        let (said, heard) = std::sync::mpsc::channel();
        let purged = AtomicU64::new(0);
        let out = std::thread::scope(|scope| {
            let mut purge = None;
            let mut look = |step: u64| {
                if step != at_step {
                    return;
                }
                purge = Some(scope.spawn(|| {
                    packed.delete_traces(&DeleteTraces::TraceIds(vec!["secret".into()])).unwrap();
                    said.send(()).unwrap();
                    let report = packed.purge_deleted().unwrap();
                    purged.store(1, Relaxed);
                    report
                }));
                // The delete is done, and the purge has begun or begins. It WAITS for this job: it does not return
                // while the job is here, with its files in the folder. (A purge of this small store takes a few ms.)
                heard.recv().unwrap();
                std::thread::sleep(Duration::from_millis(300));
                assert_eq!(purged.load(Relaxed), 0, "step {at_step}: the purge returned while a job still had its files");
            };
            let out = testing::pack_now(packed, &plan(), Some(&mut look)).unwrap();
            (out, purge.unwrap().join().unwrap())
        });
        assert!(matches!(out.0, PackOutcome::Cancelled(_)), "step {at_step}: the job was not cancelled: {:?}", out.0);
        let (places, looked) = found(&root, &gone);
        assert!(places.is_empty(), "step {at_step}: the planted text is in a file after the purge: {places:#?}");
        assert!(looked.files > 20, "{looked:?}");
        assert!(pack_files(&p).is_empty(), "step {at_step}: a file of the job is left: {:?}", pack_files(&p));
        p.control().delete_traces(&DeleteTraces::TraceIds(vec!["secret".into()])).unwrap();
        p.model.spans.retain(|k, _| k.0 != "secret");
        p.same("purged next to a job");
        // The next job packs what is left.
        let made = pack(&p, &plan());
        assert_eq!(made.traces.len(), a.len());
        p.same("packed after it");
    }
}

/// The check before the commit (5.3, steps 1 to 5) guards a pack that is made again: a writer that keeps the text of
/// a dead row (a test switch of the writer) makes a file that the check refuses. Nothing changes, no file is left,
/// and the purge says that it failed.
#[test]
fn a_wrong_pack_that_is_made_again_is_refused_by_the_check() {
    let _one = small_again();
    let mut p = Pair::new("wrong-again", true, true);
    let a = runs(&mut p, 51, "a", 4, 6, 0);
    pack(&p, &plan_of(&a.iter().map(String::as_str).collect::<Vec<_>>()));
    p.delete(&a[1]);
    p.commit();
    let before = testing::packs(p.packed());
    magpiedb::internals::pack::write::testing::plant(41);
    let round = testing::pack_again(p.packed(), PackWhich::EveryDead, Some(small_shape()));
    let purge = p.packed().purge_deleted();
    magpiedb::internals::pack::write::testing::plant(0);
    let why = round.expect_err("a pack whose dead rows keep their text was published").to_string();
    assert!(why.contains("pack"), "{why}");
    assert!(purge.is_err(), "a purge said that it is done, and a dead row has its text");
    assert_eq!(testing::packs(p.packed()), before, "the commit names the pack of before");
    only_named_files("a refused pack", &p);
    p.same("after a refused pack");
    // With a right writer the purge goes through.
    let report = p.packed().purge_deleted().unwrap();
    p.control().purge_deleted().unwrap();
    assert_eq!(report.packs_made_again, 1);
    p.same("purged");
}

/// A drop counts LIVE documents: a pack whose only document after the cutoff is deleted has no live row after the
/// drop, and leaves at its commit.
#[test]
fn a_drop_does_not_keep_a_pack_for_a_deleted_document() {
    let _one = small_again();
    let mut p = Pair::new("drop-deleted", true, true);
    let early = runs(&mut p, 61, "a", 3, 5, 0);
    let late = runs(&mut p, 62, "b", 1, 5, 20);
    // A long live trace in the same commits: the segments keep their dead documents.
    let keep: Vec<Span> = (0..120).map(|i| {
        let mut s = Span::new("keep", format!("keep-s{i:03}"), "tool_call", 40 * HOUR + i);
        (s.input, s.output) = (format!("the call {i}"), format!("its answer {i}"));
        s
    }).collect();
    p.write(keep, false);
    let mut ids: Vec<&str> = early.iter().map(String::as_str).collect();
    ids.push(late[0].as_str());
    pack(&p, &plan_of(&ids));
    p.delete(&late[0]);
    p.commit();
    assert!(p.packed().segments().unwrap().iter().any(|s| s.index == "spans" && s.deleted_docs > 0), "the test needs a deleted document in a segment");
    for st in p.stores.as_ref().unwrap() {
        st.drop_before(10 * HOUR).unwrap();
    }
    p.model.spans.retain(|_, copies| copies[0].started_at >= 10 * HOUR);
    assert_eq!(generations(&p), vec![], "the pack has no live row after the drop");
    only_named_files("dropped", &p);
    p.same("dropped");
}
