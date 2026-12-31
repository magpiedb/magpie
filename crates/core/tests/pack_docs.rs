//! The tight pack, gate 3: reading documents (ANU-157; docs/pack-design.md sections 4, 6, 7 and 13;
//! docs/agent-pack-docs.md). Run it:
//!
//! `cargo test --release -p magpiedb --test pack_docs`
//!
//! THE RULE OF THESE TESTS: a control store gets the same writes and never a pack. After the test-only publish
//! (`testing::publish_packs`) every read that gives a text is the same in both, byte for byte. The stop rule of the
//! gate is one empty or wrong text. A lost or a damaged pack file is an error with words of its own, never a text.
//!
//! More seeds: `PACK_DOCS_SEEDS=24..400`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

include!("pack_job_support/common.rs");

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("PACK_DOCS_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("PACK_DOCS_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..24,
    }
}

/// The property test of the gate. Random writes with pieces on and off, the test-only publish of some traces, then
/// every read path against the control; a reopen; writes to packed traces (late spans, replaced packed spans, deleted
/// packed traces); a second pack; a reopen; a read-only store. Rule I4 after each step.
#[test]
fn every_reader_gives_the_bytes_of_the_control() {
    let mut totals = [0u64; 8];
    let mut totals_merged = 0;
    for seed in seeds() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (seed + 1).wrapping_mul(0xD1B5_4A32_D192_ED03));
        let (pieces, cut_all) = (seed % 3 != 0, seed % 2 == 0);
        let mut p = Pair::new(&format!("prop{seed}"), pieces, cut_all);
        let traces = 5 + rng.below(8);
        traffic(&mut p, &mut rng, "a", traces);
        p.same(&format!("seed {seed}, before a pack"));
        assert_eq!(testing::pack_counts(p.packed()), [0; 4], "seed {seed}: a store with no pack reads no pack");

        // The first pack: some traces, or all.
        let all = p.model.traces();
        let chosen: Vec<String> = all.iter().filter(|_| !rng.one_in(3)).cloned().collect();
        let first = p.publish(&chosen);
        let rule = p.same(&format!("seed {seed}, after the first pack"));
        assert_eq!(rule.packed, u64::from(first.rows), "seed {seed}: each row of a new pack has its document");
        assert_eq!((rule.dead_rows, rule.packs), (0, u64::from(first.pack.is_some())), "seed {seed}");
        assert!(first.over.is_empty(), "seed {seed}: no trace of this test is over a limit: {:?}", first.over);
        p.reopen();
        p.same(&format!("seed {seed}, the first pack after a reopen"));

        // Writes to packed traces: late spans, replaced and copied packed spans, deleted packed traces. A commit that
        // touches a packed trace can need an old preview again (reader 6).
        traffic(&mut p, &mut rng, "b", 3);
        let alive: Vec<String> = chosen.iter().filter(|t| p.model.spans.keys().any(|k| &k.0 == *t)).take(4).cloned().collect();
        for t in &alive {
            let late = run(&mut rng, t, 2, 9 * HOUR).into_iter().map(|mut s| {
                s.span_id = format!("late-{}", s.span_id);
                s
            });
            p.write(late.collect(), false);
            // A span before every other one of the trace: now it gives the preview of the trace.
            let mut early = Span::new(t.clone(), format!("{t}-early"), "model_generation", -5 * HOUR);
            (early.input, early.output) = (words(&mut rng, "early", 90), words(&mut rng, "early", 90));
            p.write(vec![early], false);
            p.commit();
        }
        let rule = p.same(&format!("seed {seed}, after writes to packed traces"));
        totals[0] += rule.packed;
        totals[1] += rule.dead_rows;

        // The second pack: every trace. A trace of the first pack with new live spans gets rows in the second one.
        let second = p.publish(&p.model.traces());
        let rule = p.same(&format!("seed {seed}, after the second pack"));
        assert_eq!(rule.packed, rule.documents, "seed {seed}: every live span is packed now");
        assert_eq!(rule.packs, u64::from(first.pack.is_some()) + u64::from(second.pack.is_some()), "seed {seed}");
        p.reopen();
        // Every third seed: the segments with a deleted document are written again (a merge). The two numbers of a
        // packed span go with it, and nothing else of it comes back.
        if seed % 3 == 1 {
            for st in p.stores.as_ref().unwrap() {
                st.purge_deleted().unwrap();
            }
            totals_merged += 1;
        }
        let rule = p.same(&format!("seed {seed}, both packs after a reopen"));
        totals[2] += rule.packed;
        totals[3] += rule.rows;
        totals[4] += rule.dead_rows;
        totals[5] += rule.packs;
        let counts = testing::pack_counts(p.packed());
        totals[6] += counts[1];
        totals[7] += counts[2];

        // A read-only store on the same folder, while the writer is open: the same reads.
        let reader = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts[0].clone() }).unwrap();
        same_reads(&format!("seed {seed}, a read-only store"), &reads(&reader, &p.model), &reads(p.control(), &p.model));
        testing::pack_rule(&reader).unwrap();
        drop(reader);
        testing::CUT_ALL.set(false);
    }
    println!("pack_docs: packed documents after the late writes {}, dead rows then {}; at the end: packed documents {}, rows {}, dead rows {}, packs {}, frames unpacked {}, rows read {}", totals[0], totals[1], totals[2], totals[3], totals[4], totals[5], totals[6], totals[7]);
    assert!(totals_merged > 0 || seeds() != (0..24));
    if seeds() == (0..24) {
        // The cases must be there: a test with no dead row, or with one frame for each pack, tests less than it says.
        assert!(totals[2] >= 500 && totals[4] >= 20 && totals[5] >= 40 && totals[6] >= 5 * totals[5], "the property test lost its cases: {totals:?}");
    }
}

/// A fixed store for the tests below: 6 runs of 8 steps with texts that grow, all packed, with many frames.
fn fixed(tag: &str, pieces: bool) -> (Pair, testing::Published) {
    let mut p = Pair::new(tag, pieces, true);
    let mut rng = Rng(77);
    for t in 0..6 {
        let spans = run(&mut rng, &format!("t{t}"), 8, t as i64 * HOUR / 2);
        p.write(spans, false);
        p.commit();
    }
    let done = p.publish(&p.model.traces());
    assert_eq!(done.traces.len(), 6);
    (p, done)
}

fn pack_path(p: &Pair, file: &str) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs").join(file)
}

/// Section 4: what a packed document is. Both numbers, no text and no field of pieces (rule I4 reads every word list),
/// the facts as they were. And the payload names the pack: id, generation, file name, length.
#[test]
fn a_packed_document_has_its_two_numbers_and_no_text() {
    for pieces in [true, false] {
        let (p, done) = fixed(&format!("doc{pieces}"), pieces);
        let rule = p.same("all packed");
        assert_eq!((rule.packed, rule.documents, rule.dead_rows, rule.packs), (48, 48, 0, 1));
        assert_eq!(rule.rows, u64::from(done.rows));
        // The file is in `packs/`, with the name and the length that the commit names.
        let named = testing::packs(p.packed());
        assert_eq!(named.len(), 1);
        let (id, generation, file, len) = named[0].clone();
        assert_eq!((id, generation, &file), (done.pack.unwrap(), 0, &done.file));
        assert_eq!(std::fs::metadata(pack_path(&p, &file)).unwrap().len(), len);
        assert_eq!(len, done.bytes);
        let hex = file.strip_prefix("0-0-").and_then(|r| r.strip_suffix(".pack")).expect("the form of section 4");
        assert!(hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()), "{file}");
        // A filter of facts and the sums see a packed span as before.
        for kind in ["model_generation", "tool_call"] {
            let f = Filter { kind: Some(kind.into()), ..Default::default() };
            assert_eq!(p.packed().count(&f).unwrap(), p.control().count(&f).unwrap());
        }
        let sums = |st: &Store| json(&st.aggregate(&Filter::default(), GroupBy::Field(StrField::Kind), &[Metric::InputTokens, Metric::OutputTokens, Metric::DurationMs]).unwrap());
        assert_eq!(sums(p.packed()), sums(p.control()));
        // The text left the index: the documents of the control hold it, these do not.
        // (`documents` reads a packed span whole, through `Texts`: each text is one value then.)
        let stored = |st: &Store| -> usize { testing::documents(st).unwrap().iter().map(|d| ["input", "output"].iter().filter(|name| d.stored.iter().any(|(n, _)| n == *name)).count()).sum() };
        assert!(stored(p.control()) > 40);
        assert_eq!(stored(p.packed()), stored(p.control()));
    }
}

/// The payload: a later commit carries the list on (section 4), also a commit that changes only the traces index
/// first, a merge, and an open that applies a log.
#[test]
fn every_later_commit_names_the_packs() {
    let (mut p, done) = fixed("carry", true);
    let named = testing::packs(p.packed());
    let mut rng = Rng(5);
    for round in 0..4 {
        p.write(run(&mut rng, &format!("new{round}"), 3, 20 * HOUR), false);
        p.commit();
        assert_eq!(testing::packs(p.packed()), named, "round {round}");
    }
    p.reopen();
    assert_eq!(testing::packs(p.packed()), named, "after a reopen");
    p.delete("t0");
    p.commit();
    assert_eq!(testing::packs(p.packed()), named, "after a delete");
    let rule = p.same("after later commits");
    assert_eq!(rule.dead_rows, 8, "the rows of the deleted trace are dead: no live document names them");
    // The next pack gets the next id, never an old one.
    let next = p.publish(&p.model.traces());
    assert_eq!(next.pack, Some(done.pack.unwrap() + 1));
    assert_eq!(testing::packs(p.packed()).len(), 2);
    p.same("after the next pack");
}

/// Packs off: a store that never published has no folder `packs/`, and its payloads have no word of a pack.
#[test]
fn a_store_with_no_pack_has_no_new_file_and_no_new_byte_in_its_payload() {
    let mut p = Pair::new("off", true, true);
    let mut rng = Rng(3);
    traffic(&mut p, &mut rng, "x", 6);
    p.reopen();
    let live = magpiedb::internals::live_folder(&p.dirs[0]).unwrap();
    assert!(!live.join("packs").exists());
    for meta in [live.join("meta.json"), live.join("traces").join("meta.json")] {
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(meta).unwrap()).unwrap();
        let payload = meta["payload"].as_str().expect("a commit of the store");
        assert!(!payload.contains("pack"), "{payload}");
    }
    assert_eq!(testing::packs(p.packed()), vec![]);
    let rule = testing::pack_rule(p.packed()).unwrap();
    assert_eq!((rule.packed, rule.packs, rule.rows), (0, 0, 0));
    // A publish of no trace, and of a trace that is not there, changes nothing.
    let none = testing::publish_packs(p.packed(), &["no such trace".to_string()], None).unwrap();
    assert_eq!((none.pack, none.rows), (None, 0));
    assert!(!live.join("packs").join("x").exists() && testing::packs(p.packed()).is_empty());
}

/// Reader 12 and step 8 of 6.2: an hour that is written again (a rebuild) has packed and live spans. The packed ones
/// stay as they are; before the condition "has no `pk_row`" they came back with an empty text.
#[test]
fn a_rebuild_of_an_hour_leaves_its_packed_spans() {
    let (mut p, _) = fixed("rebuild", true);
    let before = testing::pack_rule(p.packed()).unwrap();
    // From now on every write marks its hour dirty: the commit writes the hour again.
    p.commit();
    testing::dirty(p.packed(), 1);
    let mut rng = Rng(11);
    for t in 0..6 {
        let late = run(&mut rng, &format!("t{t}"), 3, t as i64 * HOUR / 2 + 100).into_iter().map(|mut s| {
            s.span_id = format!("late-{}", s.span_id);
            s
        });
        p.write(late.collect(), false);
    }
    p.commit();
    assert!(testing::rebuild_counts(p.packed())[1] >= 6, "the test must rebuild hours: {:?}", testing::rebuild_counts(p.packed()));
    let after = p.same("after the rebuild of hours with packed spans");
    assert_eq!((after.packed, after.dead_rows), (before.packed, 0), "every packed document is still there, and still packed");
    assert_eq!(after.documents, before.documents + 18);
    testing::dirty(p.packed(), 0);
    p.reopen();
    p.same("the rebuilt hours after a reopen");
}

/// Reader 11 and step 7 of 6.2: a packed span is replaced, with the same text, with another text, with none. The old
/// document goes, its row is dead, and the new document is live and owns its text.
#[test]
fn a_packed_span_that_is_replaced() {
    for pieces in [true, false] {
        let (mut p, _) = fixed(&format!("replace{pieces}"), pieces);
        let pick = |p: &Pair, t: &str, i: usize| p.model.spans[&(t.to_string(), format!("{t}-s{i:02}"))][0].clone();
        let same = pick(&p, "t1", 4);
        let mut other = pick(&p, "t2", 5);
        other.input = format!("{} and more words at its end", other.input);
        let mut none = pick(&p, "t3", 6);
        (none.input, none.output) = (String::new(), String::new());
        p.write(vec![same, other, none], true);
        p.commit();
        let rule = p.same("after the replaced spans");
        assert_eq!((rule.dead_rows, rule.packed, rule.documents), (3, 45, 48));
        p.reopen();
        p.same("the replaced spans after a reopen");
    }
}

/// Step 5 of 6.2: right after the publish the writer knows nothing of the packed traces. A span with the old prompt
/// owns its text: a pointer into a pack would be a lost text.
#[test]
fn a_span_with_the_old_prompt_right_after_the_publish_owns_its_text() {
    let (mut p, _) = fixed("prompt", true);
    for t in ["t0", "t4"] {
        let mut again = p.model.spans[&(t.to_string(), format!("{t}-s06"))][0].clone();
        again.span_id = format!("{t}-again");
        again.started_at += 1;
        p.write(vec![again.clone()], false); // no commit and no reopen between the publish and this write
        let mut second = again;
        second.span_id = format!("{t}-again2");
        p.write(vec![second], false);
    }
    p.commit();
    p.same("spans with the old prompt after the publish");
    p.reopen();
    p.same("the same after a reopen");
}

/// Section 7.1: a snapshot is a searcher and its packs. A read-only store that was open before the publish follows
/// it: after its reload every span has its text, and the pack it reads is the one of its own commit.
#[test]
fn a_reader_that_follows_the_writer_gets_the_packs_of_its_commit() {
    let mut p = Pair::new("follow", true, true);
    let mut rng = Rng(21);
    for t in 0..5 {
        p.write(run(&mut rng, &format!("t{t}"), 6, t as i64 * HOUR), false);
    }
    p.commit();
    let reader = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts[0].clone() }).unwrap();
    same_reads("a reader before the pack", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    assert!(testing::packs(&reader).is_empty());
    let done = p.publish(&p.model.traces()[..3]);
    reader.refresh().unwrap();
    assert_eq!(testing::packs(&reader).len(), 1);
    same_reads("a reader after the first pack", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    assert_eq!(testing::pack_rule(&reader).unwrap().packed, u64::from(done.rows));
    p.write(run(&mut rng, "t9", 4, 3 * HOUR), false);
    p.publish(&p.model.traces());
    reader.refresh().unwrap();
    assert_eq!(testing::packs(&reader).len(), 2);
    same_reads("a reader after the second pack", &reads(&reader, &p.model), &reads(p.control(), &p.model));
    let rule = testing::pack_rule(&reader).unwrap();
    assert_eq!(rule.packed, rule.documents);
}

/// Section 7.1, in the writer's own store: a read that began before a publish ends with the texts of its snapshot. An
/// export that was opened before the first pack reads the old documents; one that was opened after it holds that
/// pack, also when the next pack is published and the segments are written again while it runs.
#[test]
fn an_export_that_is_open_over_a_publish_gives_its_snapshot() {
    let mut p = Pair::new("open", true, true);
    let mut rng = Rng(31);
    for t in 0..6 {
        p.write(run(&mut rng, &format!("t{t}"), 7, t as i64 * HOUR), false);
        p.commit();
    }
    let want = lines(p.control().export(&ExportQuery::default()).unwrap());
    let before = p.packed().export(&ExportQuery::default()).unwrap();
    p.publish(&p.model.traces()[..3]);
    let between = p.packed().export(&ExportQuery::default()).unwrap();
    p.publish(&p.model.traces());
    p.delete("t5");
    p.commit();
    p.packed().purge_deleted().unwrap();
    assert_eq!(testing::packs(p.packed()).len(), 2);
    let after = p.packed().export(&ExportQuery::default()).unwrap();
    assert!(lines(before) == want, "an export from before the first pack");
    assert!(lines(between) == want, "an export from between the two packs");
    assert!(lines(after) == lines(p.control().export(&ExportQuery::default()).unwrap()), "an export of the store as it is now");
}

fn io_error(e: &Error) -> (std::io::ErrorKind, String) {
    match e {
        Error::Io(e) => (e.kind(), e.to_string()),
        other => panic!("not an error of a file: {other}"),
    }
}

/// A LOST pack file. The store that had it open still reads it (the snapshot holds the file). Every later open says
/// which file is gone, and opens nothing: a store never shows a span whose text it cannot give.
#[test]
fn a_lost_pack_file_stops_the_open_with_its_name() {
    let (mut p, done) = fixed("lost", true);
    let path = pack_path(&p, &done.file);
    let kept = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    // The open store has the file open: its reads are still right.
    p.same("the file is gone, the store is open");
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    testing::READ_WAIT_MS.store(300, Relaxed);
    for read_only in [false, true] {
        let Err(e) = Store::open(&p.dirs[0], Options { read_only, ..p.opts[0].clone() }) else { panic!("a store with a lost pack opened (read-only: {read_only})") };
        let (kind, text) = io_error(&e);
        assert_eq!(kind, std::io::ErrorKind::NotFound, "{text}");
        assert!(text.contains(&format!("pack file packs/{} is not there", done.file)) && text.contains("the store is damaged"), "{text}");
    }
    // The refused opens changed nothing: with the file back, the store opens and reads as before.
    std::fs::write(&path, &kept).unwrap();
    p.stores = Some(p.dirs.clone().map(|d| Store::open(d, p.opts[0].clone()).unwrap()));
    p.same("the file is back");
    testing::READ_WAIT_MS.store(10_000, Relaxed);
}

/// A file of another length than the commit names (cut, or with bytes after its end) stops the open too.
#[test]
fn a_pack_file_of_another_length_stops_the_open() {
    let (mut p, done) = fixed("cut", false);
    let path = pack_path(&p, &done.file);
    let kept = std::fs::read(&path).unwrap();
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    for bytes in [&kept[..kept.len() - 1], &kept[..kept.len() / 2], &[&kept[..], &[0u8][..]].concat()[..], &[][..]] {
        std::fs::write(&path, bytes).unwrap();
        let Err(e) = Store::open(&p.dirs[0], p.opts[0].clone()) else { panic!("a store with a pack of {} bytes opened", bytes.len()) };
        let (kind, text) = io_error(&e);
        assert_eq!(kind, std::io::ErrorKind::InvalidData, "{text}");
        assert!(text.contains(&format!("the store is damaged: pack file packs/{}", done.file)) && text.contains(&format!("and the commit names a file of {} bytes", kept.len())), "{text}");
    }
}

/// Every span of the store with packs: its texts are those of the control, or the read is an error that names the
/// damaged file. Never another text, never an empty one. Returns (right, errors).
fn right_or_an_error(when: &str, st: &Store, p: &Pair, file: &str) -> (usize, usize) {
    let (mut right, mut errors) = (0, 0);
    let mut check = |what: String, got: Result<String>, want: String| match got {
        Ok(text) => {
            assert!(text == want, "{when}: {what} gave another text than the control ({} and {} bytes)", text.len(), want.len());
            right += 1;
        }
        Err(e) => {
            let (kind, text) = io_error(&e);
            assert_eq!(kind, std::io::ErrorKind::InvalidData, "{when}: {what}: {text}");
            assert!(text.contains(&format!("the store is damaged: pack file packs/{file}")), "{when}: {what}: {text}");
            errors += 1;
        }
    };
    for (t, s) in p.model.spans.keys() {
        check(format!("get_span {t} {s}"), st.get_span(t, s).map(|x| format!("{x:?}")), format!("{:?}", p.control().get_span(t, s).unwrap()));
    }
    for t in p.model.traces() {
        check(format!("get_trace {t}"), st.get_trace(&t).map(|x| format!("{x:?}")), format!("{:?}", p.control().get_trace(&t).unwrap()));
        let f = Filter { trace_id: Some(t.clone()), ..Default::default() };
        let export = |st: &Store| st.export(&ExportQuery { filter: f.clone() }).and_then(|e| e.collect::<Result<String>>()).map(|text| {
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_unstable();
            lines.join("\n")
        });
        check(format!("export of {t}"), export(st), export(p.control()).unwrap());
        let page = |st: &Store| st.search_query(&SearchQuery { filter: f.clone(), limit: 100, preview_chars: Some(80), ..Default::default() }).map(|x| format!("{x:?}"));
        check(format!("previews of {t}"), page(st), page(p.control()).unwrap());
    }
    let traces = |st: &Store| st.find_traces(&TraceQuery { limit: 100, preview_chars: Some(500), ..Default::default() }).map(|x| format!("{x:?}"));
    check("find_traces with long previews".into(), traces(st), traces(p.control()).unwrap());
    (right, errors)
}

/// A DAMAGED pack file: one bit changed, at places all over the file. The store opens (nothing of a pack is read at
/// an open). A read whose frame, start text, directory or footer is damaged is an error that names the file; every
/// other read gives the right text. No read gives an empty or another text.
#[test]
fn a_damaged_pack_file_is_an_error_of_the_read_and_never_a_text() {
    let (mut p, done) = fixed("damaged", true);
    let path = pack_path(&p, &done.file);
    let good = std::fs::read(&path).unwrap();
    let control_dir = p.dirs[1].clone();
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    // The control stays open for the whole test; the damaged store is opened again for each change.
    let control = Store::open(&control_dir, p.opts[0].clone()).unwrap();
    let dummy = Store::open(Dir::new("dummy").join("s"), p.opts[0].clone()).unwrap();
    p.stores = Some([dummy, control]);
    let (mut all_right, mut some_wrong, mut all_wrong) = (0, 0, 0);
    let places: Vec<usize> = (0..good.len()).step_by((good.len() / 90).max(1)).chain(good.len() - 60..good.len()).collect();
    for (n, at) in places.iter().enumerate() {
        let mut bad = good.clone();
        bad[*at] ^= 1 << (n % 8);
        std::fs::write(&path, &bad).unwrap();
        let st = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts[0].clone() }).unwrap_or_else(|e| panic!("byte {at}: a damaged pack must not stop the open: {e}"));
        let (right, errors) = right_or_an_error(&format!("bit {} of byte {at}", n % 8), &st, &p, &done.file);
        match (right, errors) {
            (_, 0) => all_right += 1, // a change that no read sees: a list, a page, or a bit that zstd does not read
            (0, _) => all_wrong += 1,
            _ => some_wrong += 1,
        }
    }
    println!("pack_docs: {} changed bits: {all_right} seen by no read of a text, {some_wrong} an error of some reads (a frame), {all_wrong} an error of every read (the start text, the directory, the footer)", places.len());
    assert!(some_wrong >= 3 && all_wrong >= 10, "the changes must reach a frame and the parts of an open: {all_right} {some_wrong} {all_wrong}");
    // The good file again: every read is right.
    std::fs::write(&path, &good).unwrap();
    let st = Store::open(&p.dirs[0], Options { read_only: true, ..p.opts[0].clone() }).unwrap();
    assert_eq!(right_or_an_error("the good file", &st, &p, &done.file).1, 0);
}

/// A pack file of another pack under the right name (the same length is not the same file): the footer is compared
/// with the commit at the first read.
#[test]
fn another_pack_under_the_name_of_the_commit_is_refused() {
    let (mut p, done) = fixed("other", true);
    let path = pack_path(&p, &done.file);
    let mut bytes = std::fs::read(&path).unwrap();
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    // The checksum of the footer in the tail is another one: 4 bytes, 12 before the end.
    let at = bytes.len() - 12;
    bytes[at] ^= 0x55;
    std::fs::write(&path, &bytes).unwrap();
    let st = Store::open(&p.dirs[0], p.opts[0].clone()).unwrap();
    let e = st.get_span("t0", "t0-s01").unwrap_err();
    let (kind, text) = io_error(&e);
    assert_eq!(kind, std::io::ErrorKind::InvalidData);
    assert!(text.contains("its footer has the checksum") && text.contains("and the commit names a file with") && text.contains("span \"t0-s01\" of trace \"t0\""), "{text}");
    // A span with no text of its own is packed too: its read is the same error, not an empty span.
    assert!(st.get_trace("t3").is_err() && st.export(&ExportQuery::default()).and_then(|e| e.collect::<Result<String>>()).is_err());
    // A list with no text reads no pack.
    assert_eq!(st.search_query(&SearchQuery { limit: 100, ..Default::default() }).unwrap().spans.len(), 48);
}

/// The limits of a trace (5.1) in the test publish: a trace with a row over 4 MiB stays live, whole, and reads as
/// before. The other traces are packed.
#[test]
fn a_trace_over_a_limit_stays_live() {
    let mut p = Pair::new("over", false, false);
    let mut big = Span::new("big", "big-s0", "model_generation", 10);
    big.input = "a long text of one row. ".repeat((4 << 20) / 24 + 10);
    let mut small = Span::new("big", "big-s1", "model_generation", 20);
    (small.input, small.output) = ("the small span of the big trace".into(), "its output".into());
    p.write(vec![big, small], false);
    let mut rng = Rng(8);
    p.write(run(&mut rng, "t0", 5, HOUR), false);
    let done = testing::publish_packs(p.packed(), &p.model.traces(), None).map_err(|e| e.to_string());
    p.commit();
    let done = done.unwrap();
    assert_eq!((done.traces.as_slice(), done.over.as_slice()), (&["t0".to_string()][..], &[("big".to_string(), "Row".to_string())][..]));
    let rule = testing::pack_rule(p.packed()).unwrap();
    assert_eq!((rule.packed, rule.documents), (5, 7));
    for st in p.stores.as_ref().unwrap() {
        assert_eq!(st.get_span("big", "big-s0").unwrap().unwrap().input.len(), ((4 << 20) / 24 + 10) * 24);
    }
    assert_eq!(format!("{:?}", p.packed().get_trace("t0").unwrap()), format!("{:?}", p.control().get_trace("t0").unwrap()));
    assert_eq!(p.packed().get_span("big", "big-s1").unwrap(), p.control().get_span("big", "big-s1").unwrap());
}

/// Reader 13: a packed span is no candidate of the scan (it has no recipe), so the second resolver never gets one.
/// Since gate 6b a text condition finds a packed span all the same: the search inside packs answers for it
/// (docs/agent-pack-store-search.md). Before, this test was `a_text_condition_reads_no_packed_span_yet` and held a
/// count of 0.
#[test]
fn a_text_condition_finds_a_packed_span_through_its_pack() {
    let (p, _) = fixed("scan", true);
    // A word that the texts of the store have: the control finds it.
    let text = &p.model.spans[&("t2".to_string(), "t2-s00".to_string())][0].input;
    let known = text.split(' ').find(|w| w.starts_with("sysw")).expect("a made-up word of the prompt");
    let word = Filter { text: Some(Text::Words(known.into())), ..Default::default() };
    let before = testing::pack_counts(p.packed());
    let (packed, control) = (p.packed().count(&word).unwrap(), p.control().count(&word).unwrap());
    assert!(control > 0, "the control finds {known:?}");
    assert_eq!(packed, control, "a text condition finds the packed spans that the control finds");
    // The answer came from the pack: it was opened. The scan of the live part read no row of it.
    let after = testing::pack_counts(p.packed());
    assert_eq!(after[0], before[0] + 1, "the search opened the pack");
    assert_eq!(after[2], before[2], "the scan read no row of a pack");
    // And `not` around the text: every span is packed, so the two answers add up to all of them.
    let not = Filter { not: Some(Box::new(word.clone())), ..Default::default() };
    assert_eq!(p.packed().count(&not).unwrap(), p.control().count(&not).unwrap());
    assert_eq!(p.packed().count(&not).unwrap() + packed, 48);
}
