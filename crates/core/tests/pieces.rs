//! The file format of pieces (ANU-72, docs/DESIGN-PIECES.md; schema 10, then 11), the cut with every piece own
//! (build step 2, asked by `Options::pieces`), and gates 1 and 2 of build step 3: the gap of 64 positions
//! with its guard, the list of pieces of a store, and the scan search (`testing::SCAN_SEARCH`).
//!
//! Build step 1: a text that is empty has no value, a query is tokenized with the plain analyzer, a phrase has a
//! limit, and the counter of piece numbers is in every commit. The analyzer itself is tested in `src/tokenizer.rs`.
//! Build step 2 (from `cut_texts` on): a long text is stored as one value for each piece, and every read gives it
//! back byte for byte; the index holds the words and positions of the whole text; the columns say what the
//! document has. The cut rules themselves are tested in `src/cut.rs`.

use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;
use tantivy::collector::Count;
use tantivy::schema::{IndexRecordOption, Value as _};
use tantivy::{postings::Postings as _, DocSet as _, TantivyDocument, Term};

/// A new folder. And every store that this thread opens cuts every long text, also one that nothing repeats: these tests
/// are about what comes after the cut (which texts are cut: `src/seen.rs`, `tests/repeated.rs`).
fn dir(tag: &str) -> std::path::PathBuf {
    testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-pieces-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

/// A word too long to index (256 bytes).
fn long_word() -> String {
    "k".repeat(256)
}

/// A text that is empty has no value in the index and in the document store (an empty value would be a gap of
/// 64 positions, with a mark as its word). It reads back as before: an empty text, `has_input` and
/// `has_output` right, previews from the spans that have a text.
#[test]
fn an_empty_text_has_no_value() -> Result<()> {
    let d = dir("empty");
    let st = Store::open(&d, manual())?;
    let spans = vec![sp("t", "root", 1, "", ""), sp("t", "a", 2, "question one", ""), sp("t", "b", 3, "", "answer two"), sp("t", "c", 4, "", ""), sp("u", "root", 5, "", "")];
    st.write(spans.clone())?;
    st.commit()?;
    for want in &spans {
        let got = st.get_span(&want.trace_id, &want.span_id)?.expect("the span");
        assert_eq!((&got.input, &got.output), (&want.input, &want.output), "{}", want.span_id);
    }
    assert_eq!(st.get_trace("t")?.iter().map(|s| (s.input.as_str(), s.output.as_str())).collect::<Vec<_>>(), [("", ""), ("question one", ""), ("", "answer two"), ("", "")]);
    assert_eq!((st.count(&text(Text::words("question")))?, st.count(&text(Text::phrase("answer two")))?), (1, 1));
    // The previews of a trace: its root has no text, so they come from the first span with an input and from the
    // span with an output that ended last (`has_input`, `has_output`).
    let traces = st.find_traces(&TraceQuery { limit: 10, preview_chars: Some(50), ..Default::default() })?.traces;
    let previews: Vec<_> = traces.iter().map(|t| (t.trace_id.as_str(), t.input_preview.as_deref(), t.output_preview.as_deref())).collect();
    assert_eq!(previews, [("u", Some(""), Some("")), ("t", Some("question one"), Some("answer two"))]);
    let page = st.search_query(&SearchQuery { limit: 10, sort: Sort::Oldest, preview_chars: Some(50), ..Default::default() })?.spans;
    assert_eq!(page.iter().map(|s| (s.input_preview.as_deref(), s.output_preview.as_deref())).collect::<Vec<_>>(), spans.iter().map(|s| (Some(s.input.as_str()), Some(s.output.as_str()))).collect::<Vec<_>>());
    st.close()?;

    // The files: no document has a value for a text that is empty, and no gap mark is a word of the index.
    let index = magpiedb::internals::open_index(&d)?;
    // (A reader with no watcher, here and below: the thread of the watcher loads the files one more time at its start and
    // makes a lock file for it, and on a busy machine that file came while the test removed its folder.)
    let s = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().map_err(Error::Index)?.searcher();
    let field = |n: &str| index.schema().get_field(n).unwrap();
    let (mut docs, mut values) = (0, Vec::new());
    for seg in s.segment_readers() {
        for name in ["input", "output", "error"] {
            let inv = seg.inverted_index(field(name)).map_err(Error::Index)?;
            for mark in [magpiedb::internals::GAP_MARK, magpiedb::internals::END_MARK] {
                assert!(inv.read_postings(&Term::from_field_text(field(name), mark), IndexRecordOption::Basic)?.is_none(), "{name}: the mark {mark:?} is in the index");
            }
        }
        let store = seg.get_store_reader(1).map_err(Error::Io)?;
        for doc in 0..seg.max_doc() {
            let d: TantivyDocument = store.get(doc).map_err(Error::Index)?;
            let n = |name: &str| d.get_all(field(name)).count();
            let id = d.get_first(field("span_id")).and_then(|v| v.as_str()).unwrap().to_string();
            values.push((d.get_first(field("trace_id")).and_then(|v| v.as_str()).unwrap().to_string(), id, n("input"), n("output")));
            docs += 1;
        }
    }
    values.sort();
    let want: Vec<_> = [("t", "a", 1, 0), ("t", "b", 0, 1), ("t", "c", 0, 0), ("t", "root", 0, 0), ("u", "root", 0, 0)].map(|(t, s, i, o)| (t.to_string(), s.to_string(), i, o)).into();
    assert_eq!((docs, values), (5, want));
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A query is tokenized with the plain analyzer. With the analyzer of the field, a query that ends with a word too
/// long to index would get the end mark as its last word: it would find only texts that end with such a word.
#[test]
fn a_query_that_ends_with_a_long_word() -> Result<()> {
    let d = dir("long");
    let st = Store::open(&d, manual())?;
    let big = long_word();
    let mut failed = sp("t", "e", 5, "", "");
    failed.error = Some(format!("timeout after {big}"));
    st.write(vec![
        sp("t", "a", 1, &format!("alpha beta {big}"), ""),          // ends with a long word: the index has the end mark
        sp("t", "b", 2, "alpha beta gamma", ""),                    // the same words, then a word
        sp("t", "c", 3, &format!("alpha beta {big} gamma"), ""),    // the long word in the middle
        sp("t", "d", 4, "alpha beta", &format!("delta {big}")),
        failed,
    ])?;
    st.commit()?;
    let count = |t: Text| st.count(&text(t));
    // The long word has a position and no entry: `alpha beta <long>` is `alpha` next to `beta`.
    assert_eq!(count(Text::phrase(format!("alpha beta {big}")))?, 4);
    assert_eq!(count(Text::words(format!("alpha beta {big}")))?, 4);
    assert_eq!(count(Text::phrase(format!("beta {big} gamma")))?, 1);
    assert_eq!(count(Text::phrase(format!("beta {big}")))?, 4);
    assert_eq!(count(Text::contains(format!("lpha beta {big}")))?, 4);
    assert_eq!(count(Text::prefix(format!("alpha bet {big}")))?, 4); // the long word is no word of the query: `bet` is the last one, the start of `beta`
    assert_eq!(count(Text::prefix(format!("alph beta {big}")))?, 0); // `alph` is not the last word: a whole word
    assert_eq!(count(Text::phrase(format!("delta {big}")))?, 1);
    assert_eq!(st.count(&Filter { error_text: Some(Text::phrase(format!("timeout after {big}"))), ..Default::default() })?, 1);
    // A long word alone is no word to search for, as before.
    for t in [Text::words(big.clone()), Text::phrase(big.clone()), Text::contains(big.clone()), Text::prefix(format!("{big} {big}"))] {
        let e = count(t).expect_err("a text with no word to search for");
        assert!(matches!(&e, Error::InvalidQuery(m) if m.contains("has no searchable words")), "{e}");
    }
    assert!(matches!(st.count(&Filter { error_text: Some(Text::words(big.clone())), ..Default::default() }), Err(Error::InvalidQuery(_))));
    st.close()?;
    // The files: the store indexes with the analyzer of the text fields. A text that ends with a long word has the
    // end mark, at the position of that word; no other text has it.
    let index = magpiedb::internals::open_index(&d)?;
    let s = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().map_err(Error::Index)?.searcher();
    let mut marks = Vec::new();
    for name in ["input", "output", "error"] {
        let field = index.schema().get_field(name).unwrap();
        for seg in s.segment_readers() {
            let Some(mut p) = seg.inverted_index(field).map_err(Error::Index)?.read_postings(&Term::from_field_text(field, magpiedb::internals::END_MARK), IndexRecordOption::WithFreqsAndPositions)? else { continue };
            let store = seg.get_store_reader(1).map_err(Error::Io)?;
            while p.doc() != tantivy::TERMINATED {
                let (mut at, d) = (Vec::new(), store.get::<TantivyDocument>(p.doc()).map_err(Error::Index)?);
                p.positions(&mut at);
                marks.push((name, d.get_first(index.schema().get_field("span_id").unwrap()).and_then(|v| v.as_str()).unwrap().to_string(), at));
                p.advance();
            }
        }
    }
    marks.sort();
    assert_eq!(marks, [("error", "e".to_string(), vec![2]), ("input", "a".to_string(), vec![2]), ("output", "d".to_string(), vec![1])]);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A phrase of 4,096 positions or more is refused: the limit bounds the work of one query (a number of its own
/// since schema 11: it does not follow the gap of an empty value, which is 64 positions and has its own guard,
/// `a_hole_of_63_64_65`). 4,095 positions are searched as before.
#[test]
fn a_phrase_has_a_limit() -> Result<()> {
    let d = dir("limit");
    let st = Store::open(&d, manual())?;
    let big = long_word();
    let words = |n: usize| (0..n).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
    let cjk = |n: usize| "错".repeat(n);
    // Few words on many positions: a word, then 63 words too long to index (the most that the guard of the gap
    // lets through), again and again; the last word is at the position `last`.
    let over_long = |last: usize| {
        let (mut t, mut at) = (String::new(), 0);
        while at < last {
            let skip = (last - at - 1).min(63);
            t.push_str(&format!("s{at} {}", format!("{big} ").repeat(skip)));
            at += skip + 1;
        }
        t + "last"
    };
    let mut failed = sp("t", "e", 4, "", "");
    failed.error = Some(words(4100));
    st.write(vec![sp("t", "a", 1, &words(4100), &cjk(4100)), sp("t", "b", 2, &over_long(4094), &over_long(4095)), failed])?;
    st.commit()?;
    let count = |t: Text| st.count(&text(t));
    let refused = |r: Result<u64>, what: &str| {
        let e = r.expect_err(what);
        assert!(matches!(&e, Error::InvalidQuery(m) if m.contains("a phrase of 4096 positions or more")), "{what}: {e}");
    };
    // words that follow each other
    assert_eq!(count(Text::phrase(words(4095)))?, 1);
    refused(count(Text::phrase(words(4096))), "a phrase of 4,096 words");
    refused(count(Text::phrase(words(4100))), "a phrase of 4,100 words");
    // 66 words with words too long to index between them: the positions count, not the words
    assert_eq!(count(Text::phrase(over_long(4094)))?, 1); // 4,095 positions
    refused(count(Text::phrase(over_long(4095))), "66 words on 4,096 positions"); // it is in the data
    // `contains` and `prefix` are phrases too
    assert_eq!((count(Text::contains(words(4095)))?, count(Text::prefix(over_long(4094)))?), (1, 1));
    refused(count(Text::contains(words(4096))), "contains");
    refused(count(Text::prefix(over_long(4095))), "prefix");
    // `words`: each part between spaces is a phrase of its own, so any number of words is fine
    assert_eq!(count(Text::words(words(4100)))?, 1);
    // a part with no space in it is one phrase: a run of Han characters
    assert_eq!(count(Text::words(cjk(4095)))?, 1);
    refused(count(Text::words(cjk(4096))), "a run of 4,096 Han characters");
    // the error text has the same rule
    let in_error = |t: Text| st.count(&Filter { error_text: Some(t), ..Default::default() });
    assert_eq!(in_error(Text::phrase(words(4095)))?, 1);
    refused(in_error(Text::phrase(words(4096))), "errorText");
    // a refused text refuses the whole filter tree, and a trace query
    refused(st.count(&Filter { or: Some(vec![text(Text::words("w1")), text(Text::phrase(words(4096)))]), ..Default::default() }), "in a tree");
    let any_span = TraceFilter { any_span: vec![text(Text::phrase(words(4096)))], ..Default::default() };
    let e = st.find_traces(&TraceQuery { filter: any_span, limit: 1, ..Default::default() }).err().expect("a trace query");
    assert!(matches!(&e, Error::InvalidQuery(m) if m.contains("a phrase of 4096 positions or more")), "{e}");
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// `next_piece` of the last commit of both indexes of a store: [spans, traces].
fn next_piece(d: &std::path::Path) -> [u64; 2] {
    [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")].map(|meta| {
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(meta).unwrap()).unwrap();
        let payload: serde_json::Value = serde_json::from_str(meta["payload"].as_str().expect("a commit of ours")).unwrap();
        payload["next_piece"].as_u64().expect("next_piece is in the payload")
    })
}

/// Spans with an input and an output that a store with `Options::pieces` on cuts: 2 pieces or more each. The texts
/// differ from span to span.
fn few(trace: &str, from: i64, n: i64) -> Vec<Span> {
    (from..from + n).map(|i| sp(trace, &format!("s{i}"), i, &made_up(i as u64, 600), &made_up(1000 + i as u64, 350))).collect()
}

/// A text of `words` made-up words (about 6 bytes each), the same for the same `seed`.
fn made_up(seed: u64, words: usize) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..words)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            format!("w{} ", x % 5000)
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// How many pieces a store with `Options::pieces` on cuts a text into (0: the text is not cut).
fn pieces_of(text: &str) -> u64 {
    if text.len() < internals::CUT_FROM { 0 } else { internals::Cutter::new(internals::TARGET).cut(text).pieces.len() as u64 }
}

/// The piece numbers that a store with `Options::pieces` on uses up for these spans.
fn numbers(spans: &[Span]) -> u64 {
    spans.iter().map(|s| pieces_of(&s.input) + pieces_of(&s.output)).sum()
}

/// The counter of piece numbers is in every commit of both indexes, and a store that opens goes on from it. A
/// store cuts texts only with `Options::pieces` on: each piece of a text that is written takes one number.
#[test]
fn next_piece_survives_a_reopen() -> Result<()> {
    let d = dir("counter");
    // with `Options::pieces` off: 0, in both indexes, also for long texts
    let st = Store::open(&d, Options { pieces: false, ..manual() })?;
    st.write(few("t", 0, 4))?;
    st.close()?;
    assert_eq!(next_piece(&d), [0, 0]);
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    // (A trace that has spans in the index does not share after a reopen: its texts are whole and take no number,
    // docs/DESIGN-PIECES.md 3.4. The pieces go to new traces.)
    // the texts of s10 and s11 written again later: the texts of s20 and s21 under their ids
    let mut changed = few("n", 20, 2);
    for (s, i) in changed.iter_mut().zip([10i64, 11]) {
        (s.span_id, s.started_at, s.ended_at) = (format!("s{i}"), i, Some(i + 1));
    }
    let (a, b) = (numbers(&few("n", 10, 5)), numbers(&changed));
    assert!(a >= 20 && b >= 8, "each text has 2 pieces or more: {a}, {b}");
    st.write(few("n", 10, 5))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [a, a]);
    st.upsert(few("n", 10, 2))?; // the same texts again: they keep their parts (gate 3c), no number
    st.commit()?;
    assert_eq!(next_piece(&d), [a, a]);
    // a replaced span with other texts takes new numbers
    st.upsert(changed)?;
    st.write(vec![sp("t", "short", 50, "a short text", "")])?; // a text that is not cut takes none
    st.close()?;
    assert_eq!(next_piece(&d), [a + b, a + b]);
    // a reopen goes on from the commit, also when this writer takes no number
    let st = Store::open(&d, Options { pieces: false, ..manual() })?;
    st.write(few("u", 20, 1))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [a + b, a + b]);
    st.close()?;
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    st.write(few("u2", 30, 1))?;
    st.commit()?;
    // an old trace after a reopen loads its table (gate 3d; it has no piece: its texts were written with pieces off)
    // and shares: its new text takes numbers too
    let all = a + b + numbers(&few("u2", 30, 1)) + numbers(&few("u", 31, 1));
    st.write(few("u", 31, 1))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [all, all]);
    // the commits that are not a commit of writes keep it: a delete of a trace, a drop by time, scores alone
    st.delete_traces(&DeleteTraces::TraceIds(vec!["u".into()]))?;
    assert_eq!(next_piece(&d), [all, all]);
    st.write_scores(vec![Score::new("t", "quality", 0.5, 1)])?;
    st.commit()?;
    assert_eq!(next_piece(&d), [all, all]);
    st.drop_before(3_600_000)?;
    assert_eq!((next_piece(&d), st.span_count()), ([all, all], 0));
    st.close()?;
    let st = Store::open(&d, Options { pieces: false, ..manual() })?;
    st.write(few("v", 40, 1))?;
    st.close()?;
    assert_eq!(next_piece(&d), [all, all]);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The crash in a drop or in a delete runs with no write log: then `open` makes no commit after the one that ends the drop, and
/// the number in that commit is the one that stays.
fn durability_of(place: &str) -> Durability {
    if place == "drop" || place == "delete" { Durability::None } else { Durability::Os }
}

/// The child half of `next_piece_survives_a_crash`. Does nothing unless that test started it.
#[test]
fn next_piece_survives_a_crash_child() -> Result<()> {
    let Ok(dir) = std::env::var("MAGPIE_PIECES_CHILD_DIR") else { return Ok(()) };
    let place = std::env::var("MAGPIE_PIECES_CHILD_WHERE").unwrap_or_default();
    testing::CUT_ALL.set(true); // as `dir`
    let st = Store::open(&dir, Options { commit_interval: None, durability: durability_of(&place), pieces: true, ..Default::default() })?;
    st.write(few("t", 0, 5))?;
    st.commit()?; // the numbers of 5 spans
    st.write(few("t", 10, 2))?; // in the log, in no commit
    match std::env::var("MAGPIE_PIECES_CHILD_WHERE").as_deref() {
        Ok("between") => {
            testing::ABORT_BETWEEN_COMMITS.store(true, std::sync::atomic::Ordering::Relaxed);
            st.commit()?;
        }
        // a drop commits the writes before it (both indexes: the numbers of 7 spans), then stops between its own two commits
        Ok("drop") => {
            testing::ABORT_IN_DROP.store(true, std::sync::atomic::Ordering::Relaxed);
            st.drop_before(3_600_000)?;
        }
        // a delete of one trace of two: the same, and the other trace stays
        Ok("delete") => {
            st.write(few("u", 20, 2))?;
            testing::ABORT_IN_DELETE.store(true, std::sync::atomic::Ordering::Relaxed);
            st.delete_traces(&DeleteTraces::TraceIds(vec!["t".into()]))?;
        }
        _ => std::process::abort(),
    }
    unreachable!("the commit did not stop the process");
}

/// A crash before a commit, and a crash between the two commits of a store commit (the traces index then holds a
/// number that the span index does not): the store opens with the number of the last commit of the span index. The
/// replay of the write log writes the spans of a trace that the index holds whole (it does not share,
/// docs/DESIGN-PIECES.md 7): the lost numbers are not taken again, and no document has them. A crash between the two commits of a drop: `open`
/// ends the drop with a commit of the span index alone, which keeps the number. A crash between the two commits
/// of a delete: the same, and the trace that was not deleted reads back. After each crash every span that
/// was written reads back, text for text (the replay of the write log cuts again; `repair` makes the summary and
/// its previews from the spans).
#[test]
fn next_piece_survives_a_crash() -> Result<()> {
    let (first, all) = (numbers(&few("t", 0, 5)), numbers(&few("t", 0, 5)) + numbers(&few("t", 10, 2)));
    assert!(first >= 20 && all > first);
    let other = all + numbers(&few("u", 20, 2));
    for place in ["before", "between", "drop", "delete"] {
        let d = dir(&format!("crash-{place}"));
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["next_piece_survives_a_crash_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_PIECES_CHILD_DIR", &d)
            .env("MAGPIE_PIECES_CHILD_WHERE", place)
            .output()?;
        assert!(!out.status.success(), "{place}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        let left = match place {
            "before" => [first, first],
            "between" => [first, all],
            "delete" => [other, other],
            _ => [all, all],
        };
        assert_eq!(next_piece(&d), left, "{place}: what the crash left");
        // `open` applies the log again and commits; with no log (the drop) it only ends the drop
        let st = Store::open(&d, Options { commit_interval: None, durability: durability_of(place), pieces: true, ..Default::default() })?;
        if place == "delete" {
            // `open` ends the delete: the spans of "t" go, the other trace reads back, and the number of the commit
            // stays in both indexes. The next pieces take the numbers after it.
            assert_eq!((st.span_count(), next_piece(&d)), (2, [other, other]), "{place}");
            assert!(st.get_trace("t")?.is_empty(), "{place}: the deleted trace is back");
            assert_eq!(st.get_trace("u")?, few("u", 20, 2), "{place}: the trace that stays");
            let more = few("v", 30, 1);
            st.write(more.clone())?;
            st.commit()?;
            assert_eq!(next_piece(&d), [other + numbers(&more); 2], "{place}: the numbers after the delete");
            assert_eq!(st.get_trace("v")?, more, "{place}");
            st.close()?;
            std::fs::remove_dir_all(&d)?;
            continue;
        }
        let kept = if place == "drop" { all } else { first };
        assert_eq!((st.span_count(), next_piece(&d)), (if place == "drop" { 0 } else { 7 }, [kept, kept]), "{place}");
        if place != "drop" {
            let want: Vec<Span> = few("t", 0, 5).into_iter().chain(few("t", 10, 2)).collect();
            assert_eq!(st.get_trace("t")?, want, "{place}: the spans after the crash");
            let lines: String = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
            assert_eq!(lines.lines().map(|l| serde_json::from_str::<Span>(l).unwrap()).collect::<Vec<_>>(), want, "{place}: the export after the crash");
            // the summary and its previews: those of a store that had no crash and cuts nothing
            let control_dir = dir(&format!("crash-{place}-control"));
            let control = Store::open(&control_dir, Options { pieces: false, ..manual() })?;
            control.write(want.clone())?;
            control.commit()?;
            for n in [KEPT_PREVIEW_CHARS, 5000] {
                let q = TraceQuery { limit: 5, preview_chars: Some(n), ..Default::default() };
                let (got, wanted) = (st.find_traces(&q)?.traces, control.find_traces(&q)?.traces);
                assert!(got == wanted && got.len() == 1 && got[0].input_preview.as_ref().is_some_and(|p| p.len() >= n.min(3000)), "{place}: the summary after the crash, with {n} characters");
            }
            control.close()?;
            std::fs::remove_dir_all(&control_dir)?;
        }
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// The terms of `r_piece` in the span index of a store folder (no store open).
fn testing_pointers(d: &std::path::Path) -> Result<u64> {
    let index = magpiedb::internals::open_index(d)?;
    let s = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().map_err(Error::Index)?.searcher();
    let field = index.schema().get_field("r_piece").unwrap();
    let mut n = 0;
    for seg in s.segment_readers() {
        n += seg.inverted_index(field).map_err(Error::Index)?.terms().num_terms() as u64;
    }
    Ok(n)
}

/// `Options::pieces` (ANU-72 change 3b-2): off, no field of pieces has a value and the counter stays 0; on, the
/// same spans give the same answers, with pointers (the texts repeat their pieces). Not a part of the format: each
/// store opens with the other value.
#[test]
fn the_option_makes_pointers_and_changes_no_answer() -> Result<()> {
    // (true only in a build with the test feature `pieces-default`: `a_release_refuses_the_test_feature`)
    assert_eq!(Options::default().pieces, testing::PIECES_DEFAULT);
    let text_of = |i: i64| (0..400).map(|w| format!("word{} ", (w * 7 + i) % 90)).collect::<String>(); // 2.6 KB, the same pieces in every span
    let mut seen = Vec::new();
    for pieces in [false, true] {
        let d = dir(&format!("option-{pieces}"));
        let st = Store::open(&d, Options { pieces, ..manual() })?;
        st.write((0..20).map(|i| sp("t", &format!("s{i}"), i, &text_of(0), &text_of(i % 2))))?;
        st.close()?;
        match pieces {
            false => assert_eq!(next_piece(&d), [0, 0], "pieces: {pieces}"),
            true => assert!(next_piece(&d)[0] > 0, "pieces: {pieces}"),
        }
        let st = Store::open(&d, Options { pieces: !pieces, read_only: true, ..manual() })?; // not a part of the format
        let spans: Vec<String> = st.get_trace("t")?.iter().map(|s| serde_json::to_string(s).unwrap()).collect();
        let counts = (st.count(&text(Text::phrase("word7 word14")))?, st.count(&text(Text::words("word1")))?, st.span_count());
        drop(st);
        let index = magpiedb::internals::open_index(&d)?;
        let s = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().map_err(Error::Index)?.searcher();
        // off: every field of pieces (schema 10 and 11) is empty: no term, no column value, no stored value
        let mut new_fields = 0;
        for name in ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out", "r_in_end", "r_out_end", "r_piece", "w_in", "w_out", "x_in", "x_out", "pv_in", "pv_out"].into_iter().filter(|_| !pieces) {
            let field = index.schema().get_field(name).expect("a field of schema 11");
            for seg in s.segment_readers() {
                let schema = index.schema();
                let entry = schema.get_field_entry(field);
                if entry.is_indexed() {
                    assert_eq!(seg.inverted_index(field).map_err(Error::Index)?.terms().num_terms(), 0, "{name}");
                }
                if entry.is_fast() {
                    assert!(seg.fast_fields().u64(name).is_ok_and(|c| (0..seg.max_doc()).all(|doc| c.first(doc).is_none())), "{name}");
                }
                let store = seg.get_store_reader(1).map_err(Error::Io)?;
                for doc in 0..seg.max_doc() {
                    assert_eq!(store.get::<TantivyDocument>(doc).map_err(Error::Index)?.get_all(field).count(), 0, "{name}");
                }
            }
            new_fields += 1;
        }
        let mut input_terms = 0;
        for seg in s.segment_readers() {
            let field = index.schema().get_field("input").unwrap();
            let mut p = seg.inverted_index(field).map_err(Error::Index)?.read_postings(&Term::from_field_text(field, "word7"), IndexRecordOption::WithFreqs)?.expect("the word");
            while p.doc() != tantivy::TERMINATED {
                input_terms += 1;
                p.advance();
            }
        }
        if pieces {
            // on: the texts repeat their pieces: pointers (and the own text of a span with a pointer has fewer words)
            assert!(testing_pointers(&d)? > 0, "pieces: true makes pointers");
        }
        seen.push((spans, counts, new_fields, input_terms));
        std::fs::remove_dir_all(&d)?;
    }
    assert_eq!((&seen[0].0, seen[0].1), (&seen[1].0, seen[1].1), "the same spans and answers with the option on");
    assert_eq!((seen[0].1, seen[0].2, seen[0].3), ((20, 20, 20), 15, 20));
    Ok(())
}

/// Changes the payload of the last commit of one index, and gives the file as it was.
fn change_payload(meta: &std::path::Path, change: impl Fn(&mut serde_json::Value)) -> String {
    let old = std::fs::read_to_string(meta).unwrap();
    let mut m: serde_json::Value = serde_json::from_str(&old).unwrap();
    let mut payload: serde_json::Value = serde_json::from_str(m["payload"].as_str().expect("a commit of ours")).unwrap();
    change(&mut payload);
    m["payload"] = serde_json::Value::String(payload.to_string());
    std::fs::write(meta, serde_json::to_string(&m).unwrap()).unwrap();
    old
}

/// A store is refused when ONE of its two indexes has another schema version, whichever it is. (The test in
/// `tests/scores.rs` changes both at once: a check that looked at one index only would pass it.)
#[test]
fn each_index_alone_refuses_another_schema() -> Result<()> {
    let d = dir("one-schema");
    let st = Store::open(&d, manual())?;
    st.write(few("t", 0, 3))?;
    st.close()?;
    for meta in [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")] {
        let old = change_payload(&meta, |p| p["schema_version"] = 9.into());
        for read_only in [false, true] {
            let e = Store::open(&d, Options { read_only, ..manual() }).err().unwrap_or_else(|| panic!("{} with schema 9 opened (read_only {read_only})", meta.display()));
            assert!(e.to_string().contains(&format!("format version 9, and this build of magpiedb reads format version {}", magpiedb::internals::SCHEMA_VERSION)), "{}: {e}", meta.display());
        }
        std::fs::write(&meta, old)?;
    }
    // with both files as they were, the store opens and has its spans
    let st = Store::open(&d, manual())?;
    assert_eq!(st.span_count(), 3);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Schema 13, the format before this build's (schema 14: packed postings and positions files, D-s2-1), is refused
/// when ONE index has it, whichever it is, by every way to open a store: a writer, a read-only store, and a store on
/// two folders (`Store::open_on`). Each names schema 13. (`each_index_alone_refuses_another_schema` does this for
/// schema 9 and has no `open_on`; the test in `tests/scores.rs` changes both indexes to schema 13 at once; the record
/// `store.json` with schema 13: `a_refused_open_changes_nothing` in `tests/compat.rs`; a whole store of schema 13,
/// plain files and every number 13: `a_store_of_schema_13_is_refused_and_not_changed` in `tests/packed.rs`.) No store
/// is migrated (D211, D255): Magpie has no release yet.
#[test]
fn schema13_rejected_per_index_and_open_api() -> Result<()> {
    let d = dir("schema-13-refused");
    let st = Store::open(&d, manual())?;
    st.write(few("t", 0, 3))?;
    st.close()?;
    let folder = |p: std::path::PathBuf| tantivy::directory::MmapDirectory::open(p).unwrap();
    for meta in [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")] {
        let old = change_payload(&meta, |p| p["schema_version"] = 13.into());
        let refusals = [
            ("a writer", Store::open(&d, manual()).err()),
            ("a read-only store", Store::open(&d, Options { read_only: true, ..manual() }).err()),
            ("open_on", Store::open_on(folder(magpiedb::testing::live(&d)), folder(magpiedb::testing::live(&d).join("traces"))).err()),
        ];
        for (how, e) in refusals {
            let e = e.unwrap_or_else(|| panic!("{how} opened a store whose {} says schema 13", meta.display()));
            assert!(e.to_string().contains(&format!("format version 13, and this build of magpiedb reads format version {}", magpiedb::internals::SCHEMA_VERSION)), "{how}, {}: {e}", meta.display());
        }
        std::fs::write(&meta, old)?;
    }
    // with both files as they were, each way opens the store
    assert_eq!(Store::open_on(folder(magpiedb::testing::live(&d)), folder(magpiedb::testing::live(&d).join("traces")))?.span_count(), 3);
    assert_eq!(Store::open(&d, Options { read_only: true, ..manual() })?.span_count(), 3);
    let st = Store::open(&d, manual())?;
    assert_eq!(st.span_count(), 3);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Schema 12 (D210, F72): no index of a store keeps bytes that no query reads. No field has fieldnorms (no query
/// of the store scores: every search runs with scoring off), and the five fields that every query reads as a range
/// (`started_at`, `tr_started_at`, `ss_started_at`, `ru_hour`, `sc_value`) are columns with no terms: Tantivy 0.27
/// answers a `RangeQuery` on a fast field from the column. Each of the five ranges is answered first; then the
/// segment files of both indexes are read.
#[test]
fn schema12_keeps_no_fieldnorms_and_no_terms_of_range_fields() -> Result<()> {
    const HOUR: i64 = 3_600_000;
    let d = dir("schema-12");
    let st = Store::open(&d, manual())?;
    st.write((0..6i64).map(|t| {
        let mut s = sp(&format!("t{t}"), "root", t * HOUR, "alpha words", "beta words");
        s.session_id = Some(format!("session{}", t % 2)); // session0 starts at 0, session1 at one hour
        s.error = (t == 3).then(|| "boom".to_string());
        s
    }))?;
    st.write_scores((0..6i64).map(|t| Score::new(format!("t{t}"), "q", t as f64 / 10.0, t * HOUR)))?;
    st.commit()?;
    // started_at
    assert_eq!(st.count(&Filter { from: Some(2 * HOUR), to: Some(4 * HOUR), ..Default::default() })?, 2);
    // tr_started_at
    let traces = |q: TraceQuery| st.find_traces(&TraceQuery { limit: 10, ..q }).map(|l| l.traces.into_iter().map(|t| t.trace_id).collect::<Vec<_>>());
    assert_eq!(traces(TraceQuery { filter: TraceFilter { from: Some(4 * HOUR), ..Default::default() }, ..Default::default() })?, ["t5", "t4"]);
    // sc_value (0.3 and 0.4 are in, 0.2 and 0.5 are out)
    let scored = TraceQuery { any_score: vec![ScoreFilter { name: "q".into(), min: Some(0.25), max: Some(0.45), ..Default::default() }], ..Default::default() };
    assert_eq!(traces(scored)?, ["t4", "t3"]);
    // ss_started_at
    let sessions = st.find_sessions(&SessionQuery { filter: SessionFilter { from: Some(HOUR), ..Default::default() }, limit: 10, ..Default::default() })?;
    assert_eq!(sessions.sessions.iter().map(|s| s.session_id.as_str()).collect::<Vec<_>>(), ["session1"]);
    // ru_hour: sums by hour come from the saved rows; a drop deletes the rows before its hour
    let by_hour = |st: &Store| st.aggregate(&Filter { from: Some(HOUR), to: Some(5 * HOUR), ..Default::default() }, GroupBy::Time { bucket_ms: HOUR }, &[Metric::ErrorCount]);
    let rows = by_hour(&st)?;
    assert_eq!(rows.iter().map(|r| (r.count, r.sums[0])).collect::<Vec<_>>(), [(1, 0), (1, 0), (1, 1), (1, 0)]);
    assert_eq!(st.drop_before(2 * HOUR)?.spans_dropped, 2);
    assert_eq!(by_hour(&st)?.len(), 3);
    st.close()?;

    let range_only = ["started_at", "tr_started_at", "ss_started_at", "ru_hour", "sc_value"];
    for folder in [d.clone(), d.join("traces")] {
        let index = magpiedb::internals::open_index(&folder).unwrap();
        let schema = index.schema();
        for name in range_only {
            let entry = schema.get_field_entry(schema.get_field(name).unwrap());
            assert!(entry.is_fast() && !entry.is_indexed(), "{name}: a column with no terms");
        }
        let searcher = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().unwrap().searcher();
        assert!(!searcher.segment_readers().is_empty(), "{}", folder.display());
        let mut columns = std::collections::BTreeMap::new();
        for seg in searcher.segment_readers() {
            for (field, entry) in schema.fields() {
                assert!(seg.fieldnorms_readers().get_field(field).unwrap().is_none(), "{}: fieldnorms of {}", folder.display(), entry.name());
            }
            for name in range_only {
                assert_eq!(seg.inverted_index(schema.get_field(name).unwrap()).unwrap().terms().num_terms(), 0, "{}: terms of {name}", folder.display());
                let values = match name {
                    "sc_value" => seg.fast_fields().f64(name).unwrap().values.num_vals(),
                    _ => seg.fast_fields().i64(name).unwrap().values.num_vals(),
                };
                *columns.entry(name).or_insert(0) += values;
            }
        }
        // the fields are in use: the spans have `started_at`, the traces index the other four
        let used: Vec<&str> = columns.into_iter().filter(|(_, n)| *n > 0).map(|(name, _)| name).collect();
        let want: &[&str] = if folder == d { &["started_at"] } else { &["ru_hour", "sc_value", "ss_started_at", "tr_started_at"] };
        assert_eq!(used, want, "{}", folder.display());
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Schema 13 (D282, F80): two id fields keep no word list, because no query reads them as terms. `parent_span_id`
/// is stored only (the export, `trace_spans`, `get_trace` and `get_span` read the stored value); `tr_root_span_id`
/// is a column only (the trace list, the `root` join and the sums of scores read the column). Every answer that
/// reads them is asked first, on traces with one root, with two spans with no parent, and with no span with no
/// parent; then the segment files of both indexes are read. `tr_id` keeps its terms: seven readers use them (F80).
#[test]
fn schema13_keeps_no_terms_of_parent_and_root_ids() -> Result<()> {
    let d = dir("schema-13");
    let st = Store::open(&d, manual())?;
    let with = |trace: &str, id: &str, at: i64, parent: Option<&str>| {
        let mut s = sp(trace, id, at, "alpha words", "beta words");
        (s.parent_span_id, s.name) = (parent.map(str::to_string), format!("{trace} {id}"));
        s
    };
    st.write(vec![
        with("one", "r", 10, None), with("one", "a", 11, Some("r")), with("one", "b", 12, Some("a")),
        with("two", "r2", 21, None), with("two", "r1", 20, None), with("two", "c", 22, Some("r1")), // two roots: the earliest
        with("none", "x", 31, Some("gone")), with("none", "y", 30, Some("x")), // no root: the earliest span
    ])?;
    st.write_scores(vec![Score::new("one", "q", 0.5, 40), Score::new("two", "q", 0.7, 41), Score::new("none", "q", 0.9, 42)])?;
    st.commit()?;
    // parent_span_id, stored: the full spans, the rows of a trace view, the export
    let parents = |spans: Vec<Span>| spans.into_iter().map(|s| (s.span_id, s.parent_span_id)).collect::<std::collections::BTreeMap<_, _>>();
    let want = |pairs: &[(&str, Option<&str>)]| pairs.iter().map(|(s, p)| (s.to_string(), p.map(str::to_string))).collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(parents(st.get_trace("one")?), want(&[("r", None), ("a", Some("r")), ("b", Some("a"))]));
    assert_eq!(parents(st.get_trace("none")?), want(&[("x", Some("gone")), ("y", Some("x"))]));
    let rows = st.trace_spans(&TraceSpansQuery { trace_id: "two".into(), limit: 10, cursor: None })?;
    assert_eq!(rows.spans.iter().map(|r| (r.span_id.as_str(), r.parent_span_id.as_deref())).collect::<Vec<_>>(), [("r1", None), ("r2", None), ("c", Some("r1"))]);
    let text: String = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
    let exported = parents(text.lines().map(|l| serde_json::from_str::<Span>(l).unwrap()).collect());
    assert_eq!(exported.values().filter(|p| p.is_some()).count(), 5, "{exported:?}");
    assert_eq!(exported.get("c"), Some(&Some("r1".to_string())));
    assert_eq!(st.get_span("none", "x")?.unwrap().parent_span_id.as_deref(), Some("gone"));
    // tr_root_span_id, a column: the trace list, a root filter (the join), sums of scores grouped by the root's name
    let list = st.find_traces(&TraceQuery { limit: 10, ..Default::default() })?;
    assert_eq!(list.traces.iter().map(|t| (t.trace_id.as_str(), t.root_span_id.as_str())).collect::<Vec<_>>(), [("none", "y"), ("two", "r1"), ("one", "r")]);
    for (name, want) in [("one r", "one"), ("two r1", "two"), ("none y", "none")] {
        let q = TraceQuery { root: Some(Filter { name: Some(name.into()), ..Default::default() }), limit: 10, ..Default::default() };
        assert_eq!(st.find_traces(&q)?.traces.into_iter().map(|t| t.trace_id).collect::<Vec<_>>(), [want], "root {name}");
    }
    for name in ["one a", "two r2", "none x"] {
        let q = TraceQuery { root: Some(Filter { name: Some(name.into()), ..Default::default() }), limit: 10, ..Default::default() };
        assert_eq!(st.find_traces(&q)?.count, 0, "{name} is not a root");
    }
    st.close()?;

    // (index, field, what it must be, the count of documents with a value)
    let checks = [(".", "parent_span_id", "stored", 5u64), ("traces", "tr_root_span_id", "column", 3), ("traces", "tr_id", "terms", 3)];
    for (folder, name, what, docs) in checks {
        let index = magpiedb::internals::open_index(d.join(folder)).unwrap();
        let schema = index.schema();
        let field = schema.get_field(name).unwrap();
        let entry = schema.get_field_entry(field);
        let form = (entry.is_indexed(), entry.is_fast(), entry.is_stored());
        let want = match what { "stored" => (false, false, true), "column" => (false, true, false), _ => (true, false, false) };
        assert_eq!(form, want, "{name}: (terms, column, stored)");
        let searcher = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().unwrap().searcher();
        let (mut terms, mut values) = (0, 0);
        for seg in searcher.segment_readers() {
            terms += seg.inverted_index(field).unwrap().terms().num_terms() as u64;
            let docs = 0..seg.max_doc();
            values += match what {
                "stored" => {
                    let store = seg.get_store_reader(1).unwrap();
                    docs.filter(|doc| store.get::<TantivyDocument>(*doc).unwrap().get_first(field).is_some()).count() as u64
                }
                "column" => seg.fast_fields().str(name).unwrap().map_or(0, |c| docs.filter(|doc| c.term_ords(*doc).next().is_some()).count() as u64),
                _ => 0,
            };
        }
        if what == "terms" {
            assert_eq!(terms, docs, "{name}: one term per trace");
        } else {
            assert_eq!((terms, values), (0, docs), "{name}: no terms, and the values are there");
        }
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A `next_piece` that is not a count refuses the open: the writer never goes on from a counter it cannot read. A
/// payload with no `next_piece` still parses (0): no writer of schema 10 makes one, and the default is there so that
/// a payload of an older schema gets the clear message about its schema, not a parse error.
#[test]
fn next_piece_missing_or_wrong_in_a_payload() -> Result<()> {
    let d = dir("payload");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    st.write(few("t", 0, 2))?;
    st.close()?;
    let (two, one) = (numbers(&few("t", 0, 2)), numbers(&few("n", 10, 1)));
    assert!(two >= 8 && one >= 4);
    assert_eq!(next_piece(&d), [two, two]);
    let metas = [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")];
    // not a count: refused, by a writer and by a read-only open
    for wrong in [serde_json::Value::Null, (-1).into(), "6".into(), 1.5.into()] {
        let old = change_payload(&metas[0], |p| p["next_piece"] = wrong.clone());
        for read_only in [false, true] {
            assert!(Store::open(&d, Options { read_only, pieces: true, ..manual() }).is_err(), "next_piece {wrong} opened (read_only {read_only})");
        }
        std::fs::write(&metas[0], old)?;
    }
    // not there, in both indexes: the store opens and counts from 0
    for meta in &metas {
        change_payload(meta, |p| {
            p.as_object_mut().unwrap().remove("next_piece").expect("next_piece was in the payload");
        });
    }
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    assert_eq!(st.span_count(), 2);
    st.write(few("n", 10, 1))?; // a new trace: it shares (the old trace "t" would write whole texts)
    st.close()?;
    assert_eq!(next_piece(&d), [one, one]);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

// ---------------------------------------------------------------- build step 2: the cut, every piece own

/// A text in every kind of script of the tokenizer, with JSON escapes and words too long to index, the same for
/// the same `seed`. About 80 bytes for each part.
fn mixed(seed: u64, parts: usize) -> String {
    let long = "b".repeat(300);
    let list: [&str; 13] = [
        "The refund policy says: e-mail us, can't wait.",
        "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกันในเกียรติศักดิ์และสิทธิ",
        "모든 인간은 태어날 때부터 자유로우며 그 존엄과 권리에 있어 동등하다",
        "人人生而自由，在尊严和权利上一律平等",
        "すべての人間は、生まれながらにして自由であり",
        "सभी मनुष्यों को गौरव और अधिकारों के मामले में",
        "មនុស្សទាំងអស់កើតមកមានសេរីភាព",
        r#"{"a":"x\nRefund policy\\n \u00e9t\u00e9","path":"C:\\\\new\\tab"}"#,
        r"\n\t\\n\\\nword\u0041b",
        &long,
        "id 0xdeadbeef 42 --- ... !!!",
        "Straße ΟΔΟΣ İstanbul café",
        "order 66 shipped, invoice 2024-11 paid in full",
    ];
    let joins = ["", " ", "\\", "\n", ", ", "\\n", "-- ... !!! "];
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut below = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    let mut t = String::new();
    for _ in 0..parts {
        t.push_str(list[below(list.len())]);
        t.push_str(joins[below(joins.len())]);
        // A made-up word after half of the parts: with the 13 parts alone, a text has few different runs of 32
        // bytes, and the cutter (a hash of the last 32 bytes) finds few places for a cut.
        if below(2) == 0 {
            t.push_str(&format!("w{} ", below(5000)));
        }
    }
    t
}

/// A text of Han characters (3 bytes and one position each) whose first piece has under 150 characters: the first
/// 200 characters of it (what a summary keeps as a preview) are in two values or more.
fn han_with_an_early_cut() -> String {
    let mut cutter = internals::Cutter::new(internals::TARGET);
    (0..500u64)
        .map(|seed| made_up(seed, 400).bytes().map(|b| char::from_u32(0x4E00 + (b as u32 * 37) % 800).unwrap()).collect::<String>())
        .find(|t| {
            let cut = cutter.cut(t);
            cut.pieces.len() >= 3 && t[..cut.pieces[0].0].chars().count() < 150
        })
        .expect("a text whose first piece is under 150 characters")
}

/// Two stores for the same writes: `[0]` cuts long texts (`Options::pieces` on), `[1]` does not (off).
fn pair(tag: &str, opts: &Options) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-cut")), dir(&format!("{tag}-whole"))];
    let cut = Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?;
    Ok(([cut, Store::open(&dirs[1], Options { pieces: false, ..opts.clone() })?], dirs))
}

/// Every read of a store that gives text or says something about it, each with a name.
fn reads(st: &Store) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let export: String = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
    let spans: Vec<Span> = export.lines().map(|l| serde_json::from_str(l).expect("an export line is a span")).collect();
    out.push(("export".into(), export));
    let mut traces: Vec<&str> = spans.iter().map(|s| s.trace_id.as_str()).collect();
    traces.sort_unstable();
    traces.dedup();
    for t in &traces {
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t)?)));
        out.push((format!("trace_spans {t}"), format!("{:?}", st.trace_spans(&TraceSpansQuery { trace_id: t.to_string(), limit: 1000, cursor: None })?)));
    }
    for s in &spans {
        out.push((format!("get_span {} {}", s.trace_id, s.span_id), format!("{:?}", st.get_span(&s.trace_id, &s.span_id)?)));
    }
    // previews: nothing, one character, around what a summary keeps, more than a piece, more than any text
    for n in [0, 1, 149, 150, 151, KEPT_PREVIEW_CHARS - 1, KEPT_PREVIEW_CHARS, KEPT_PREVIEW_CHARS + 1, 300, 1500, 1_000_000] {
        for sort in [Sort::Oldest, Sort::Newest] {
            let page = st.search_query(&SearchQuery { limit: 1000, sort, preview_chars: Some(n), ..Default::default() })?;
            out.push((format!("search_query with {n} characters, {sort:?}"), format!("{page:?}")));
        }
        out.push((format!("find_traces with {n} characters"), format!("{:?}", st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(n), ..Default::default() })?)));
    }
    let sessions = st.find_sessions(&SessionQuery { limit: 1000, ..Default::default() })?;
    for row in &sessions.sessions {
        out.push((format!("get_session {}", row.session_id), format!("{:?}", st.get_session(&row.session_id)?)));
    }
    out.push(("find_sessions".into(), format!("{sessions:?}")));
    Ok(out)
}

/// Stops at the first read that differs, and shows a few bytes of it (a text can be very long).
fn same_reads(when: &str, got: &[(String, String)], want: &[(String, String)]) {
    assert_eq!(got.iter().map(|r| &r.0).collect::<Vec<_>>(), want.iter().map(|r| &r.0).collect::<Vec<_>>(), "{when}: the reads");
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(60)..(at + 60).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs at byte {at} ({} and {} bytes): {:?} and {:?}", a.len(), b.len(), show(a), show(b));
        }
    }
}

/// For each text field of the span index of a store: how many live documents have 2 values or more, and how
/// many have end bytes. [input, output].
fn values_in_the_files(d: &std::path::Path) -> Result<([usize; 2], [usize; 2])> {
    let index = magpiedb::internals::open_index(d)?;
    let s = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().map_err(Error::Index)?.searcher();
    let field = |n: &str| index.schema().get_field(n).unwrap();
    let (mut many, mut ends) = ([0; 2], [0; 2]);
    for seg in s.segment_readers() {
        let store = seg.get_store_reader(1).map_err(Error::Io)?;
        for doc in (0..seg.max_doc()).filter(|doc| !seg.is_deleted(*doc)) {
            let d: TantivyDocument = store.get(doc).map_err(Error::Index)?;
            for (i, (text, end)) in [("input", "r_in_end"), ("output", "r_out_end")].into_iter().enumerate() {
                many[i] += (d.get_all(field(text)).count() >= 2) as usize;
                ends[i] += (d.get_all(field(end)).count() == 1) as usize;
                assert!(d.get_all(field(end)).count() <= 1, "two values of end bytes");
            }
        }
    }
    Ok((many, ends))
}

/// THE FIRST TEST OF BUILD STEP 2. Stored spans whose input and output have several values, read through every
/// call that gives text: `get_span`, `get_trace`, the export, the previews of search results, the previews and
/// facts of the trace summaries and of the session rows. Each read must be what a store gives that got the same
/// writes and cut nothing. After the first commit, after a reopen with more writes (an `upsert` of a span whose
/// trace the writer does not remember, an `upsert` of a cut span, copies of a span, `delete_trace`), after a drop
/// by time and a delete with a purge, and after a close: by a writer with `Options::pieces` off and by a read-only store.
///
/// The texts: many pieces with end bytes; Han text whose first 200 characters are in two values; one piece with end
/// bytes; no word at all; a last word too long to index; short and empty texts.
#[test]
fn a_cut_text_reads_back_everywhere() -> Result<()> {
    const HOUR: i64 = 3_600_000;
    let (stores, dirs) = pair("reads", &manual())?;
    let han = han_with_an_early_cut();
    let big = format!("{} ...\n\n", mixed(3, 400));
    let with_end = format!("{} ...\n\n", made_up(7, 300));
    let one_piece = format!("{}!!", made_up(8, 55));
    let no_word = "-- ".repeat(200);
    let long_last = format!("{} {}", made_up(9, 500), long_word());
    let cut_into = [&big, &with_end, &one_piece, &no_word, &long_last].map(|t| pieces_of(t));
    assert!(cut_into[0] > 10 && cut_into[1] >= 2 && cut_into[2] == 1 && cut_into[3] == 1 && cut_into[4] >= 2, "the texts are cut into {cut_into:?} pieces");
    let span = |trace: &str, id: &str, parent: Option<&str>, at: i64, input: &str, output: &str| {
        let mut s = sp(trace, id, at, input, output);
        (s.parent_span_id, s.session_id, s.user_id) = (parent.map(str::to_string), Some(if trace == "t3" { "s2" } else { "s1" }.to_string()), Some("u1".to_string()));
        s
    };
    let root = span("t1", "r", None, 2 * HOUR, &big, &han);
    let first = vec![
        root.clone(),
        span("t1", "a", Some("r"), 2 * HOUR + 1, &with_end, &one_piece),
        span("t1", "b", Some("r"), 2 * HOUR + 2, &no_word, &long_last),
        span("t1", "c", Some("a"), 2 * HOUR + 3, "a short text", ""),
        span("t2", "r", None, 2 * HOUR + 10, &han, &with_end),
        span("t2", "a", Some("r"), 2 * HOUR + 11, &mixed(4, 90), &mixed(5, 60)),
        // t3 starts in an older hour: a drop by time takes its root and keeps its child
        span("t3", "r", None, 10, &mixed(6, 120), &made_up(10, 400)),
        span("t3", "a", Some("r"), 2 * HOUR + 20, &han[..han.len() / 2], &mixed(7, 80)),
        span("t4", "r", None, 2 * HOUR + 30, &mixed(8, 70), &made_up(11, 300)),
        span("t5", "r", None, 2 * HOUR + 40, &mixed(9, 70), &made_up(12, 300)),
    ];
    for st in &stores {
        st.write(first.clone())?;
        st.commit()?;
    }
    // The spans as they were written, byte for byte (the control store says the same below, for every call).
    for want in &first {
        assert_eq!(stores[0].get_span(&want.trace_id, &want.span_id)?.as_ref(), Some(want), "get_span {} {}", want.trace_id, want.span_id);
    }
    let page = stores[0].search_query(&SearchQuery { filter: Filter { trace_id: Some("t1".into()), ..Default::default() }, limit: 10, sort: Sort::Oldest, preview_chars: Some(usize::MAX), ..Default::default() })?.spans;
    assert_eq!((page[0].input_preview.as_deref(), page[0].output_preview.as_deref(), page[1].output_preview.as_deref()), (Some(big.as_str()), Some(han.as_str()), Some(one_piece.as_str())));
    let whole_before = reads(&stores[1])?;
    assert!(whole_before.len() > 50);
    same_reads("after the first commit", &reads(&stores[0])?, &whole_before);

    // A reopen: the writer remembers no trace. Then more writes.
    let [cut, whole] = stores;
    cut.close()?;
    whole.close()?;
    let cut = Store::open(&dirs[0], Options { pieces: true, ..manual() })?;
    let stores = [cut, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
    same_reads("after a reopen", &reads(&stores[0])?, &whole_before);
    let preview_reads = testing::work_now()[7];
    for st in &stores {
        // t1: a span that gives no preview changes. The summary is made again, and the previews of the root (cut
        // texts of an earlier commit) are read from its stored span.
        let mut c = span("t1", "c", Some("a"), 2 * HOUR + 3, "another short text", "");
        c.name = "changed".into();
        st.upsert(vec![c])?;
        // t2: the root (cut texts) is replaced by another version with cut texts; its child is written twice more
        st.upsert(vec![span("t2", "r", None, 2 * HOUR + 10, &with_end, &han)])?;
        st.write(vec![span("t2", "a", Some("r"), 2 * HOUR + 12, &mixed(10, 90), ""), span("t2", "a", Some("r"), 2 * HOUR + 12, &mixed(11, 90), &big)])?;
        st.delete_trace("t4")?;
        st.commit()?;
    }
    assert!(testing::work_now()[7] > preview_reads, "the commit read no stored span for the previews of t1");
    let want = reads(&stores[1])?;
    assert_ne!(want, whole_before);
    same_reads("after an upsert, copies and a delete", &reads(&stores[0])?, &want);
    assert_eq!(stores[0].get_span("t2", "r")?.map(|s| (s.input, s.output)), Some((with_end.clone(), han.clone())));

    // A drop by time (t3 loses its root: its summary and previews come from its child), a delete with a purge.
    for st in &stores {
        assert_eq!(st.drop_before(HOUR)?.spans_dropped, 1);
        assert_eq!(st.delete_traces(&DeleteTraces::TraceIds(vec!["t5".into()]))?.spans_deleted, 1);
        st.purge_deleted()?;
    }
    let want = reads(&stores[1])?;
    same_reads("after a drop and a delete with a purge", &reads(&stores[0])?, &want);
    let t3 = &stores[0].find_traces(&TraceQuery { filter: TraceFilter { trace_id: Some("t3".into()), ..Default::default() }, limit: 1, preview_chars: Some(usize::MAX), ..Default::default() })?.traces[0];
    assert_eq!((t3.input_preview.as_deref(), t3.span_count), (Some(&han[..han.len() / 2]), 1));
    let [cut, whole] = stores;
    cut.close()?;

    // The files of the store that cuts: texts of many values and end bytes are there. The control has none.
    let (many, ends) = values_in_the_files(&dirs[0])?;
    // (A trace hour that an upsert made PLAIN has its texts whole again: fewer texts of several values than in step 2.)
    assert!(many[0] >= 3 && many[1] >= 3 && ends[0] >= 2 && ends[1] >= 2, "{many:?} texts of several values, {ends:?} with end bytes");
    whole.close()?;
    assert_eq!(values_in_the_files(&dirs[1])?, ([0, 0], [0, 0]));

    // A store reads cut texts with `Options::pieces` off too: a writer, and a read-only store.
    for read_only in [false, true] {
        let st = Store::open(&dirs[0], Options { read_only, pieces: false, ..manual() })?;
        same_reads(if read_only { "a read-only store" } else { "a writer with `Options::pieces` off" }, &reads(&st)?, &want);
        drop(st);
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// (field, word, span id, position) of every entry of the text fields in the span index of a store.
fn entries(d: &std::path::Path) -> Result<std::collections::BTreeSet<(&'static str, String, String, u32)>> {
    let index = magpiedb::internals::open_index(d)?;
    let s = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().map_err(Error::Index)?.searcher();
    let mut out = std::collections::BTreeSet::new();
    for seg in s.segment_readers() {
        let ids = seg.fast_fields().str("span_id").map_err(Error::Index)?.expect("the span id column");
        for name in ["input", "output", "error"] {
            let inv = seg.inverted_index(index.schema().get_field(name).unwrap()).map_err(Error::Index)?;
            let mut terms = inv.terms().stream()?;
            while terms.advance() {
                let word = String::from_utf8(terms.key().to_vec()).expect("a word is text");
                let mut p = inv.read_postings_from_terminfo(terms.value(), IndexRecordOption::WithFreqsAndPositions)?;
                let mut at = Vec::new();
                while p.doc() != tantivy::TERMINATED {
                    if !seg.is_deleted(p.doc()) {
                        let mut id = String::new();
                        ids.ord_to_str(ids.term_ords(p.doc()).next().expect("a span has an id"), &mut id)?;
                        p.positions(&mut at);
                        out.extend(at.iter().map(|pos| (name, word.clone(), id.clone(), *pos)));
                    }
                    p.advance();
                }
            }
        }
    }
    Ok(out)
}

/// The cut does not change the words and positions of the index. For many texts (every script, JSON escapes,
/// words too long to index, texts with no word, end bytes, a text of more than 256 pieces): the index of a store
/// that cuts holds the same (field, word, span, position) entries as the index of a store that does not. The one
/// difference is the end mark: a PIECE that ends with a word too long to index has it at the position of that
/// word (so the next piece starts at the right position), and the whole text has it only at its own end.
///
/// And a phrase over each cut finds the same spans in both stores (`phrase`, `contains`, `prefix`).
#[test]
fn the_index_of_a_cut_text_is_the_index_of_the_whole_text() -> Result<()> {
    let (stores, dirs) = pair("index", &manual())?;
    let mut spans: Vec<Span> = (0..120u64)
        .map(|i| {
            let texts = [mixed(i, 8 + (i as usize * 7) % 150), made_up(i, 30 + (i as usize * 53) % 900), mixed(1000 + i, 30)];
            let mut s = sp(&format!("t{}", i % 9), &format!("s{i}"), i as i64, &texts[i as usize % 3], &texts[(i as usize + 1) % 3]);
            // an error text is never cut: one value
            s.error = (i % 10 == 0).then(|| mixed(2000 + i, 40));
            s
        })
        .collect();
    spans.push(sp("big", "more-than-256-pieces", 500, &made_up(77, 70_000), &format!("{} {}", mixed(78, 300), long_word())));
    spans.push(sp("big", "no-word", 501, &"-- ".repeat(300), &format!("{}{}", made_up(79, 200), ". ".repeat(300))));
    for st in &stores {
        // several commits, so the texts of a store are in more than one segment
        for part in spans.chunks(25) {
            st.write(part.to_vec())?;
            st.commit()?;
        }
    }
    // A phrase over each cut: the two words before it and the two after it, as they are in the text.
    let mut cutter = internals::Cutter::new(internals::TARGET);
    let (mut asked, mut found, mut toks) = ([0; 3], [0; 3], Vec::new());
    for s in &spans {
        for text in [&s.input, &s.output].into_iter().filter(|t| t.len() >= internals::CUT_FROM) {
            let cut = cutter.cut(text);
            cutter.words(text, &mut toks);
            for &(at, _) in &cut.pieces[..cut.pieces.len() - 1] {
                let next = toks.partition_point(|t| (t.from as usize) < at);
                if next < 2 || next + 2 > toks.len() {
                    continue;
                }
                let (from, to) = (toks[next - 2].from as usize, toks[next + 1].to as usize);
                // the same words without the first and the last character: `contains` (inside a word at both ends)
                let inside = &text[from + text[from..].chars().next().unwrap().len_utf8()..to - text[..to].chars().next_back().unwrap().len_utf8()];
                for (kind, t) in [Text::phrase(&text[from..to]), Text::contains(inside), Text::prefix(&text[from..to])].into_iter().enumerate() {
                    let counts = [0, 1].map(|i| stores[i].count(&self::text(t.clone())).map_err(|e| e.to_string()));
                    assert_eq!(counts[0], counts[1], "kind {kind} over the cut at byte {at} of a text of span {}: {:?}", s.span_id, &text[from..to]);
                    asked[kind] += 1;
                    // `contains` can ask for a text with no word left (two words of one character)
                    assert!(kind == 1 || matches!(counts[0], Ok(1..) | Err(_)), "kind {kind}: a phrase of the text is not found: {:?} {counts:?}", &text[from..to]);
                    found[kind] += matches!(counts[0], Ok(1..)) as usize;
                }
            }
        }
    }
    assert!(asked[0] > 400 && found.iter().all(|n| *n * 10 > asked[0] * 8), "{asked:?} phrases over a cut asked, {found:?} found");
    for st in stores {
        st.close()?;
    }
    let (many, ends) = values_in_the_files(&dirs[0])?;
    assert!(many[0] > 60 && many[1] > 60 && ends[0] > 20 && ends[1] > 20, "{many:?} texts of several values, {ends:?} with end bytes");
    let mark = internals::END_MARK;
    let (cut, whole) = (entries(&dirs[0])?, entries(&dirs[1])?);
    let words = |all: &std::collections::BTreeSet<(&'static str, String, String, u32)>| all.iter().filter(|e| e.1 != mark).cloned().collect::<Vec<_>>();
    let marks = |all: &std::collections::BTreeSet<(&'static str, String, String, u32)>| all.iter().filter(|e| e.1 == mark).cloned().collect::<std::collections::BTreeSet<_>>();
    let (a, b) = (words(&cut), words(&whole));
    assert!(b.len() > 200_000, "{} entries", b.len());
    if a != b {
        let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
        panic!("the entries differ ({} and {}): the first, {:?} with the cut and {:?} without", a.len(), b.len(), a.get(i), b.get(i));
    }
    // The end marks: every mark of the whole texts is there, and each other one is at a word too long to index.
    let (mut with_cut, without) = (marks(&cut), marks(&whole));
    assert!(without.iter().all(|m| with_cut.remove(m)), "an end mark of a whole text is not in the index of the cut text");
    assert!(with_cut.len() > 8 && !without.is_empty(), "{} end marks of pieces, {} of whole texts", with_cut.len(), without.len());
    for (field, _, id, pos) in &with_cut {
        let span = spans.iter().find(|s| s.span_id == *id).unwrap();
        cutter.words(if *field == "input" { &span.input } else { &span.output }, &mut toks);
        assert!(*field != "error" && toks.iter().any(|t| t.pos == *pos && (t.to - t.from) as usize >= internals::MAX_WORD_BYTES), "an end mark at position {pos} of the {field} of {id}: no long word is there");
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The columns of pieces say what the document has (docs/DESIGN-PIECES.md 2.1), for every span of a store that
/// cuts: `p_in` / `p_out` (the numbers of its own pieces, as runs) name one number for each value of the text;
/// the recipe (`r_in` / `r_out`) is the same runs, because every piece is the span's own; `o_in` / `o_out` have
/// for each piece the position after its last one and no gap; the output takes the numbers after the input; no
/// number is used twice in the store, also not by the new version of a span; every number is below `next_piece`
/// of the commit. A text that is not cut has none of this. `r_piece` and the words fields stay empty.
#[test]
fn the_columns_say_what_the_document_has() -> Result<()> {
    let d = dir("columns");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let mut spans: Vec<Span> = (0..60u64).map(|i| sp(&format!("t{}", i % 5), &format!("s{i}"), i as i64, &mixed(i, 5 + (i as usize * 11) % 120), &made_up(i, (i as usize * 41) % 700))).collect();
    spans.push(sp("big", "more-than-256-pieces", 500, &made_up(77, 70_000), &made_up(78, 2_000)));
    let commits = spans.chunks(7).len();
    for part in spans.chunks(7) {
        st.write(part.to_vec())?;
        st.commit()?;
    }
    // new versions of ten spans, with other texts: new numbers (each its own text: this test is of texts whose pieces
    // are all their own; one text in ten spans would be pointers since change 3b-2)
    for (i, s) in spans.iter_mut().take(10).enumerate() {
        (s.input, s.output) = (std::mem::take(&mut s.output), mixed(900 + i as u64, 60));
    }
    st.upsert(spans[..10].to_vec())?;
    st.close()?;
    let limit = next_piece(&d)[0];
    let index = magpiedb::internals::open_index(&d)?;
    let s = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().map_err(Error::Index)?.searcher();
    let field = |n: &str| index.schema().get_field(n).unwrap();
    let mut cutter = internals::Cutter::new(internals::TARGET);
    let (mut seen, mut docs, mut cut_texts, mut two_runs, mut toks) = (std::collections::BTreeSet::new(), 0, 0, 0, Vec::new());
    // The columns below are read after merges: `close` waited for them, and fewer segments are left than commits.
    assert!(commits >= 9 && s.segment_readers().len() < commits, "{} segments after {commits} commits: no merge ran, so the test says nothing about a merge", s.segment_readers().len());
    for seg in s.segment_readers() {
        let ff = seg.fast_fields();
        let col = |n: &str| ff.u64(n).unwrap();
        let store = seg.get_store_reader(1).map_err(Error::Io)?;
        for name in ["r_piece", "w_in", "w_out"] {
            assert_eq!(seg.inverted_index(field(name)).map_err(Error::Index)?.terms().num_terms(), 0, "{name} has a term");
        }
        for doc in (0..seg.max_doc()).filter(|doc| !seg.is_deleted(*doc)) {
            let stored: TantivyDocument = store.get(doc).map_err(Error::Index)?;
            let id = stored.get_first(field("span_id")).and_then(|v| v.as_str()).unwrap().to_string();
            let want = spans.iter().find(|x| x.span_id == id).unwrap();
            let mut next_number = None;
            for (text, names) in [(&want.input, ["input", "p_in", "o_in", "r_in", "r_in_end"]), (&want.output, ["output", "p_out", "o_out", "r_out", "r_out_end"])] {
                let values: Vec<&str> = stored.get_all(field(names[0])).filter_map(|v| v.as_str()).collect();
                let end: String = stored.get_all(field(names[4])).filter_map(|v| v.as_str()).collect();
                assert_eq!(format!("{}{end}", values.concat()), **text, "the {} of {id}", names[0]);
                let [own, table, recipe] = [names[1], names[2], names[3]].map(|n| col(n).values_for_doc(doc).collect::<Vec<u64>>());
                if text.len() < internals::CUT_FROM {
                    assert!(values.len() <= 1 && end.is_empty() && own.is_empty() && table.is_empty() && recipe.is_empty(), "the {} of {id} is not cut", names[0]);
                    continue;
                }
                let numbers: Vec<u64> = own.iter().flat_map(|v| internals::run_of(*v)).collect();
                // (Every text of this test has its own pieces only: no recipe, 2.2.)
                assert_eq!((numbers.len(), recipe.len()), (values.len(), 0), "the {} of {id}: one number for each value, and no recipe", names[0]);
                assert!(numbers.windows(2).all(|w| w[1] == w[0] + 1) && own.len() == values.len().div_ceil(256), "the {} of {id}: {} values in {} runs", names[0], values.len(), own.len());
                // the output goes on where the input ended
                assert!(next_number.is_none_or(|n| n == numbers[0]), "the numbers of the output of {id} do not follow those of its input");
                next_number = Some(numbers[numbers.len() - 1] + 1);
                for n in numbers {
                    assert!(n < limit && seen.insert(n), "piece number {n} of {id}: twice in the store, or not below next_piece {limit}");
                }
                // The end positions: the positions of the values up to each piece, each value tokenized alone (not what
                // the cutter says of its own pieces); the last one is the positions of the whole text.
                let mut at = 0u64;
                let ends: Vec<u64> = values
                    .iter()
                    .map(|v| {
                        cutter.words(v, &mut toks);
                        at += toks.last().map_or(0, |t| t.pos as u64 + 1);
                        at << 1
                    })
                    .collect();
                assert_eq!(table, ends, "the {} of {id}", names[2]);
                let cut = cutter.cut(text);
                cutter.words(text, &mut toks);
                assert_eq!(table.last().map(|v| v >> 1), Some(toks.last().map_or(0, |t| t.pos as u64 + 1)));
                assert_eq!(values.iter().map(|v| v.len()).scan(0, |at, n| { *at += n; Some(*at) }).collect::<Vec<_>>(), cut.pieces.iter().map(|p| p.0).collect::<Vec<_>>());
                (cut_texts, two_runs) = (cut_texts + 1, two_runs + (own.len() > 1) as usize);
            }
            docs += 1;
        }
    }
    // The numbers that live spans hold are fewer than the numbers given: the old versions of ten spans had some.
    assert!(docs == spans.len() && cut_texts > 80 && two_runs == 1 && (seen.len() as u64) < limit, "{docs} spans, {cut_texts} cut texts, {two_runs} with two runs, {} numbers of {limit}", seen.len());
    assert_eq!(seen.len() as u64, numbers(&spans), "the numbers that live spans hold");
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// `Options::pieces` is taken at the open, and the write log is applied with it too. With the
/// option off nothing is cut.
#[test]
fn the_switch_is_taken_at_open() -> Result<()> {
    let d = dir("switch");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    st.write(few("t", 0, 3))?;
    st.close()?;
    assert_eq!((next_piece(&d)[0], values_in_the_files(&d)?.0), (numbers(&few("t", 0, 3)), [3, 3]));
    let st = Store::open(&d, Options { pieces: false, ..manual() })?;
    st.write(few("u", 10, 3))?;
    st.close()?;
    assert_eq!((next_piece(&d)[0], values_in_the_files(&d)?.0), (numbers(&few("t", 0, 3)), [3, 3]));
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

// ---------------------------------------------------------------- build step 3, gate 1: schema 11 and helpers

/// An index in memory with the schema and the analyzer of a store, and documents made by hand: each is the values
/// of its input. An empty value is a gap between two runs of own pieces: no writer makes one yet (no pointers).
fn by_hand(docs: &[&[&str]]) -> tantivy::Searcher {
    let schema = internals::store_schema();
    let index = tantivy::Index::create_in_ram(schema.clone());
    index.tokenizers().register(internals::TOKENIZER, internals::field_analyzer());
    let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
    let input = schema.get_field("input").unwrap();
    for values in docs {
        let mut d = TantivyDocument::default();
        values.iter().for_each(|v| d.add_text(input, *v));
        w.add_document(d).unwrap();
    }
    w.commit().unwrap();
    index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().unwrap().searcher()
}

/// How many documents of an index made by hand the store's query for a filter finds (`testing::query`: the query
/// that the searches of the store run).
fn found(st: &Store, by_hand: &tantivy::Searcher, f: &Filter) -> Result<usize> {
    by_hand.search(&*testing::query(st, f)?, &Count).map_err(Error::Index)
}

/// `a`, then `n` words too long to index, then `b`: a query made of it leaves out `n` positions between the two.
fn hole(a: &str, n: usize, b: &str) -> String {
    format!("{a} {}{b}", format!("{} ", long_word()).repeat(n))
}

/// The three modes that are one phrase, each with the words that stand on the two sides of the hole: whole words
/// for `phrase`, the end and the start of a word for `contains`, a word and the start of a word for `prefix`.
fn phrase_modes() -> [(&'static str, fn(String) -> Text, &'static str, &'static str); 3] {
    [("phrase", Text::Phrase, "beta", "gamma"), ("contains", Text::Contains, "eta", "gam"), ("prefix", Text::Prefix, "beta", "gam")]
}

/// The gap between two runs of own pieces is 64 positions (schema 11; 4,096 before), and a query that leaves out
/// 64 positions or more between two of its words is refused: it could match over a gap, over text that is not
/// there. 63 left out: answered, and it never matches over a gap. As a phrase, as `contains` and as `prefix`.
/// A position is left out where the query has a word too long to index.
#[test]
fn a_hole_of_63_64_65() -> Result<()> {
    let d = dir("hole");
    let st = Store::open(&d, manual())?;
    let mut failed = sp("t", "e", 4, "", "");
    failed.error = Some(hole("alpha beta", 63, "gamma delta"));
    // Texts that have such runs of long words: an answered query must find them, as before schema 11.
    st.write(vec![
        sp("t", "h63", 1, &hole("alpha beta", 63, "gamma delta"), ""),
        sp("t", "h64", 2, &hole("alpha beta", 64, "gamma delta"), ""),
        sp("t", "h65", 3, "", &hole("alpha beta", 65, "gamma delta")),
        failed,
        sp("t", "escape", 5, r"say x\nRefund policy now", &(0..100).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ")),
    ])?;
    st.commit()?;
    // By hand: two runs of own pieces with a gap between them, and the same words with no gap.
    let gap = by_hand(&[&["alpha beta", "", "gamma delta"], &["alpha beta gamma delta"]]);
    let refused = |r: Result<u64>, what: &str| {
        let e = r.expect_err(what);
        assert!(matches!(&e, Error::InvalidQuery(m) if m.contains("64 or more words too long to index")), "{what}: {e}");
    };
    for (mode, make, a, b) in phrase_modes() {
        for n in 0..=63 {
            // only where the two words are next to each other, never over the gap
            assert_eq!(found(&st, &gap, &text(make(hole(a, n, b))))?, (n == 0) as usize, "{mode}: {n} positions left out, on the documents made by hand");
        }
        assert_eq!(st.count(&text(make(hole(a, 63, b))))?, 1, "{mode}: 63 left out is answered, and finds the text with 63 long words");
        assert_eq!(st.count(&text(make(hole(a, 62, b))))?, 0, "{mode}: 62 left out");
        for n in [64, 65, 66, 300] {
            refused(st.count(&text(make(hole(a, n, b)))), &format!("{mode}: {n} left out"));
            assert!(found(&st, &gap, &text(make(hole(a, n, b)))).is_err(), "{mode}: {n} left out, on the documents made by hand");
        }
        // the error text has the same guard
        let in_error = |n: usize| st.count(&Filter { error_text: Some(make(hole(a, n, b))), ..Default::default() });
        assert_eq!(in_error(63)?, 1, "{mode}: errorText, 63 left out");
        refused(in_error(64), &format!("{mode}: errorText, 64 left out"));
        // two holes of 63 in one phrase are two holes: answered
        assert_eq!(st.count(&text(make(format!("{} {}", hole(a, 63, b), hole("delta", 63, "omega")))))?, 0, "{mode}: two holes of 63");
    }
    // `words`: each part between spaces is a phrase of its own, so no part has a hole
    assert_eq!(st.count(&text(Text::words(hole("beta", 64, "gamma"))))?, 3);
    // a refused text refuses the whole filter tree, and a trace query
    refused(st.count(&Filter { or: Some(vec![text(Text::words("alpha")), text(Text::phrase(hole("beta", 64, "gamma")))]), ..Default::default() }), "in a tree");
    let any_span = TraceFilter { any_span: vec![text(Text::phrase(hole("beta", 64, "gamma")))], ..Default::default() };
    assert!(matches!(st.find_traces(&TraceQuery { filter: any_span, limit: 1, ..Default::default() }), Err(Error::InvalidQuery(_))));
    // Two words of the query at ONE position (a word after a JSON escape, as written and without the escape) are
    // not two neighbours with a hole between them.
    for t in [Text::phrase(r"x\nRefund policy"), Text::contains(r"x\nRefund pol"), Text::prefix(r"x\nRefund pol"), Text::words(r"x\nRefund")] {
        assert_eq!(st.count(&text(t.clone()))?, 1, "{t:?}");
    }
    // The size limit is a number of its own: a phrase of 100 positions (more than the gap) is answered.
    assert_eq!(st.count(&text(Text::phrase((0..100).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" "))))?, 1);
    // Why 64 is refused: Tantivy's own phrase, with 64 positions left out, matches over the gap. Not with fewer.
    let input = internals::store_schema().get_field("input").unwrap();
    for n in 0..70usize {
        let phrase = tantivy::query::PhraseQuery::new_with_offset(vec![(0, Term::from_field_text(input, "beta")), (n + 1, Term::from_field_text(input, "gamma"))]);
        let mut regex = tantivy::query::RegexPhraseQuery::new_with_offset(input, vec![(0, ".*eta".to_string()), (n + 1, "gam.*".to_string())]);
        regex.set_max_expansions(100);
        let want = (n == 0 || n == internals::GAP) as usize;
        assert_eq!((gap.search(&phrase, &Count).map_err(Error::Index)?, gap.search(&regex, &Count).map_err(Error::Index)?), (want, want), "{n} positions left out");
    }
    assert_eq!(internals::GAP, 64);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// In `words`, each part between spaces is a phrase of its own, and the guard of the gap is for each part. ONE
/// part with a hole inside it (`alpha-<long>-<long>-...-omega`: no space, so one phrase with `n` words too long to
/// index between its two words): 63 are answered, 64 and 65 are refused. The same words with spaces between them
/// are parts of their own: no part has a hole, and the query is answered. (`a_hole_of_63_64_65` has `words` only
/// with spaces.)
#[test]
fn words_gap_guard_per_part() -> Result<()> {
    let d = dir("words-guard");
    let st = Store::open(&d, manual())?;
    // texts with 63, 64 and 65 long words between the two words; one with the two words in the other order
    st.write(vec![
        sp("t", "h63", 1, &hole("alpha", 63, "omega"), ""),
        sp("t", "h64", 2, &hole("alpha", 64, "omega"), ""),
        sp("t", "h65", 3, "", &hole("alpha", 65, "omega")),
        sp("t", "turned", 4, "omega alpha", ""),
    ])?;
    st.commit()?;
    for n in [62, 63, 64, 65, 200] {
        let one_part = hole("alpha", n, "omega").replace(' ', "-");
        assert!(!one_part.contains(' '));
        let got = st.count(&text(Text::words(&one_part)));
        match n {
            62 => assert_eq!(got?, 0, "{n} long words in one part"),
            63 => assert_eq!(got?, 1, "{n} long words in one part: answered, and it finds the text with 63"),
            _ => {
                let e = got.expect_err("a part with a hole of 64 or more");
                assert!(matches!(&e, Error::InvalidQuery(m) if m.contains("64 or more words too long to index")), "{n} long words in one part: {e}");
            }
        }
        // a second part does not help a part with a hole, and does not hide it
        let two_parts = st.count(&text(Text::words(format!("alpha {one_part}"))));
        assert_eq!(two_parts.is_ok(), n < 64, "{n} long words in the second of two parts: {two_parts:?}");
        // with spaces: the parts `alpha` and `omega` (a long word alone is no word to search for)
        assert_eq!(st.count(&text(Text::words(hole("alpha", n, "omega"))))?, 4, "{n} long words, each a part of its own");
        // the same in the error text
        let in_error = st.count(&Filter { error_text: Some(Text::words(&one_part)), ..Default::default() });
        assert_eq!(in_error.is_ok(), n < 64, "errorText, {n} long words in one part: {in_error:?}");
    }
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A word too long to index ends one run of own pieces and starts the next (pieces of another span are between
/// them: a gap). No phrase that the store answers crosses the gap. Each side is found alone.
#[test]
fn long_words_on_both_sides_of_a_seam() -> Result<()> {
    let d = dir("seam");
    let st = Store::open(&d, manual())?;
    let big = long_word();
    // Document 0: the two runs. Document 1: the same words in one run (two long words between `beta` and `gamma`).
    let hand = by_hand(&[&[&format!("alpha beta {big}"), "", &format!("{big} gamma delta")], &[&format!("alpha beta {big} {big} gamma delta")]]);
    for (mode, make, a, b) in phrase_modes() {
        for n in 0..=63 {
            assert_eq!(found(&st, &hand, &text(make(hole(a, n, b))))?, (n == 2) as usize, "{mode}: {n} positions left out");
        }
    }
    for side in ["alpha beta".to_string(), format!("beta {big}"), format!("alpha beta {big}"), format!("{big} gamma"), format!("{big} gamma delta"), "gamma delta".to_string()] {
        for t in [Text::phrase(side.clone()), Text::contains(side.clone()), Text::prefix(side.clone()), Text::words(side.clone())] {
            assert_eq!(found(&st, &hand, &text(t.clone()))?, 2, "one side alone: {:?}", &format!("{t:?}")[..30]);
        }
    }
    // Tantivy's own phrase finds the two words of document 0 only with 66 positions left out: the gap and the two
    // long words. The guard refuses every query from 64 on.
    let input = internals::store_schema().get_field("input").unwrap();
    for n in 0..70usize {
        let phrase = tantivy::query::PhraseQuery::new_with_offset(vec![(0, Term::from_field_text(input, "beta")), (n + 1, Term::from_field_text(input, "gamma"))]);
        assert_eq!(hand.search(&phrase, &Count).map_err(Error::Index)?, (n == 2 || n == internals::GAP + 2) as usize, "{n} positions left out");
    }
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// `testing::pieces_of` reads from the index what each live span has of pieces. With every piece own (with
/// `Options::pieces`): the own numbers follow each other, the recipe is the own numbers, each own piece has its end
/// position and no gap, the values are the pieces, the end bytes are apart; no pointer, no word of W, no stitch, no stored
/// preview. A text that is not cut has nothing. A span that was replaced is there once, with its new numbers.
#[test]
fn the_list_of_pieces_of_a_store() -> Result<()> {
    let d = dir("list");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let mut spans: Vec<Span> = (0..40u64).map(|i| sp(&format!("t{}", i % 4), &format!("s{i}"), i as i64 * 1000, &mixed(i, 5 + (i as usize * 11) % 120), &made_up(i, (i as usize * 41) % 700))).collect();
    spans.push(sp("t0", "ends", 50_000, &format!("{} ...\n\n", made_up(7, 300)), &"-- ".repeat(200)));
    for part in spans.chunks(9) {
        st.write(part.to_vec())?;
        st.commit()?;
    }
    for s in spans.iter_mut().take(6) {
        (s.input, s.output) = (std::mem::take(&mut s.output), mixed(900, 60));
    }
    st.upsert(spans[..6].to_vec())?;
    st.commit()?;
    let list = testing::pieces_of(&st)?;
    assert_eq!(list.len(), spans.len(), "one row for each live span");
    let mut cutter = internals::Cutter::new(internals::TARGET);
    let (mut cut_texts, mut with_end, mut numbers, mut pointed) = (0, 0, std::collections::BTreeSet::new(), 0);
    invariants::check(&st).map_err(Error::InvalidQuery)?;
    for want in &spans {
        let rows: Vec<&testing::SpanPieces> = list.iter().filter(|r| r.trace_id == want.trace_id && r.span_id == want.span_id).collect();
        assert_eq!(rows.len(), 1, "{} {}", want.trace_id, want.span_id);
        let row = rows[0];
        assert!(row.started_at == want.started_at, "{row:?}");
        for (t, text) in row.texts.iter().zip([&want.input, &want.output]) {
            // Three forms of a text since change 3b-2: whole (not cut, or in a trace or hour that is PLAIN); with a
            // pointer (`tests/shared/invariants.rs` checks it); every piece its own (checked here, piece by piece).
            if text.len() < internals::CUT_FROM || (t.own.is_empty() && !t.has_recipe) {
                assert_eq!(*t, testing::TextPieces { values: if text.is_empty() { vec![] } else { vec![text.len()] }, own_texts: if text.is_empty() { vec![] } else { vec![text.to_string()] }, ..Default::default() }, "a text that is whole");
                continue;
            }
            if t.has_recipe {
                pointed += 1;
                continue;
            }
            assert!(t.stitches.is_empty() && t.words.is_empty() && t.preview.is_none(), "a text with no pointer has none of these: {t:?}");
            let cut = cutter.cut(text);
            assert!(t.recipe == t.own && t.own.len() == cut.pieces.len() && t.own.windows(2).all(|w| w[1] == w[0] + 1), "{} of {}: {t:?}", cut.pieces.len(), want.span_id);
            assert_eq!(t.ends, cut.pieces.iter().map(|p| (p.1 as u64, false)).collect::<Vec<_>>());
            assert_eq!(t.values.iter().scan(0, |at, n| { *at += n; Some(*at) }).collect::<Vec<_>>(), cut.pieces.iter().map(|p| p.0).collect::<Vec<_>>());
            assert_eq!(t.end, text[cut.end..]);
            assert!(t.own.iter().all(|n| numbers.insert(*n)), "a piece number twice");
            (cut_texts, with_end) = (cut_texts + 1, with_end + !t.end.is_empty() as usize);
        }
    }
    assert!(cut_texts > 30 && with_end >= 2, "{cut_texts} cut texts with every piece own, {with_end} with end bytes, {pointed} with a pointer");
    // a store that cuts nothing: every row is plain
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    let st = Store::open(&d, Options { pieces: false, ..manual() })?;
    st.write(spans.clone())?;
    st.commit()?;
    let plain = testing::pieces_of(&st)?;
    assert!(plain.len() == spans.len() && plain.iter().all(|r| r.pointers.is_empty() && r.texts.iter().all(|t| t.own.is_empty() && t.recipe.is_empty() && t.ends.is_empty() && t.values.len() <= 1)));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

// ---------------------------------------------------------------- build step 3, gate 2: the scan search

/// The answer of a count by today's search and by the scan search (`testing::SCAN_SEARCH`: every span with a cut
/// text is answered by a scan of its whole text). They must be the same, a refused query too.
fn both(st: &Store, f: &Filter) -> std::result::Result<u64, String> {
    testing::scan_search(st, false);
    let today = st.count(f).map_err(|e| e.to_string());
    testing::scan_search(st, true);
    let scan = st.count(f).map_err(|e| e.to_string());
    testing::scan_search(st, false);
    assert_eq!(scan, today, "the scan search and today's search differ for {:?}", &format!("{f:?}")[..200.min(format!("{f:?}").len())]);
    today
}

/// A text of made-up words that a store cuts right between `refund` and `policy`: the first is the last word of
/// one piece, the second the first word of the next.
fn refund_policy_over_a_cut() -> String {
    let mut cutter = internals::Cutter::new(internals::TARGET);
    for seed in 0..40u64 {
        let words: Vec<String> = made_up(seed, 500).split(' ').map(str::to_string).collect();
        for at in 60..words.len() - 60 {
            let text = format!("{} refund policy {}", words[..at].join(" "), words[at..].join(" "));
            let split = text.find(" policy ").unwrap();
            if cutter.cut(&text).pieces.iter().any(|p| p.0 == split || p.0 == split + 1) {
                return text;
            }
        }
    }
    panic!("no text with a cut between the two words");
}

/// The review's case in its form with no pointer: `refund policy` with a cut between the two words, so the two
/// are in two values of the stored span. Found by `contains("fund pol")` and by `prefix("ref")`, not by
/// `prefix("fund")`. By today's search and by the scan search, which reads every cut text and puts it together.
#[test]
fn pointer_only_refund_policy() -> Result<()> {
    let d = dir("refund");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let over = refund_policy_over_a_cut();
    let apart = format!("{} policy {} refund {}", made_up(1, 200), made_up(2, 200), made_up(3, 200));
    let other = format!("{} refunded policies {}", made_up(4, 300), made_up(5, 300));
    assert!([&over, &apart, &other].iter().all(|t| pieces_of(t) >= 2));
    st.write(vec![
        sp("t", "in", 1, &over, ""),
        sp("t", "out", 2, "", &over),
        sp("t", "apart", 3, &apart, &made_up(6, 400)),
        sp("t", "other", 4, &other, ""),
        sp("t", "short", 5, "the refund policy", ""), // not cut: today's query answers it in both searches
        sp("t", "none", 6, &made_up(8, 500), &made_up(9, 500)),
    ])?;
    st.commit()?;
    let read = testing::scan_read(&st)[0];
    let count = |t: Text| both(&st, &text(t)).unwrap();
    assert_eq!(count(Text::contains("fund pol")), 3, "in, out, short (`refunded` does not end with `fund`)");
    assert_eq!(count(Text::prefix("ref")), 5, "every span with a word that starts with ref");
    assert_eq!(count(Text::prefix("fund")), 0, "no word starts with fund");
    assert_eq!(count(Text::contains("fund")), 5);
    assert_eq!(count(Text::phrase("refund policy")), 3, "in, out, short");
    assert_eq!(count(Text::prefix("refund pol")), 3);
    assert_eq!(count(Text::prefix("refunded pol")), 1);
    assert_eq!(count(Text::contains("efund policy")), 3);
    assert_eq!(count(Text::words("policy refund")), 4, "apart too");
    assert_eq!(count(Text::words("refund")), 4);
    assert_eq!(count(Text::phrase("policy refund")), 0);
    // A query that ends with a word too long to index: the word is no word of the query (the plain analyzer; the
    // analyzer of the text fields would add its end mark, and the query would find only a text that ends so).
    assert_eq!(count(Text::phrase(format!("refund policy {}", long_word()))), 3);
    assert_eq!(count(Text::prefix(format!("refund pol {}", long_word()))), 3);
    // 7 cut texts: each query with one part read each once, the one with two parts twice, with the switch on; the
    // output of "out" is the input of "in" (a text of pointers since change 3b-2): with the switch off the fast
    // search answers it (gate 4), and since gate 5 step 3 also for the 5 queries of `contains` and `prefix` with
    // several words (cells, pfast.rs: at most 9 positions): no text is read with the switch off. And
    // `prefix("refunded pol")` reads no output with the switch on: `refunded` is in no output of the segment (own
    // words or W), so the word limit, asked first, says no output can match (gate 5 step 1, D321): 3 cut outputs.
    assert_eq!(testing::scan_read(&st)[0] - read, 7 * 14 - 3);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The tokenizer gives two words at one position for a word after a JSON escape (`\nRefund`: `nrefund` and
/// `refund`). A query with such an escape asks for both at that place. Three answers must be the same: today's
/// search on a store that cut nothing, today's search on a store that cuts, the scan search on that store.
#[test]
fn escape_variants_at_one_position() -> Result<()> {
    let (stores, dirs) = pair("escape", &manual())?;
    let spans: Vec<Span> = (0..80u64).map(|i| sp(&format!("t{}", i % 5), &format!("s{i}"), i as i64, &mixed(i, 20 + (i as usize * 7) % 90), &mixed(500 + i, 5 + (i as usize * 13) % 60))).collect();
    for st in &stores {
        for part in spans.chunks(30) {
            st.write(part.to_vec())?;
            st.commit()?;
        }
    }
    let queries = [
        (Text::phrase(r"x\nRefund policy"), true),
        (Text::phrase(r#""a":"x\nRefund policy\\n \u00e9t\u00e9""#), true),
        (Text::phrase("x refund policy"), true),   // without the escape: the word is there too
        (Text::phrase("x nrefund policy"), true),  // as written
        (Text::phrase(r"the\nRefund policy"), false), // `nrefund` is not there after `the`
        (Text::contains(r"x\nRefund pol"), true),
        (Text::contains(r"\nRefund policy\\n \u00e9"), true),
        (Text::prefix(r"x\nRef"), true),
        (Text::prefix(r"a x\nRefund policy n \u00e9t"), true),
        (Text::words(r"\nRefund \u00e9t\u00e9 \nword\u0041b"), true),
        (Text::phrase(r"n t n nword\u0041b"), true),
        (Text::prefix(r"\tRefund"), false),
    ];
    for (t, finds) in queries {
        let whole = stores[1].count(&text(t.clone())).map_err(|e| e.to_string());
        let cut = both(&stores[0], &text(t.clone()));
        assert_eq!(cut, whole, "{t:?}: a store that cuts and one that does not");
        assert_eq!(matches!(whole, Ok(1..)), finds, "{t:?}: {whole:?}");
    }
    let [cut, whole] = stores;
    assert!(testing::scan_read(&cut)[0] > 1000 && testing::scan_read(&whole) == [0; 3]);
    cut.close()?;
    whole.close()?;
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The scan puts every cut text together whole: all its values, then its end bytes, nothing between them. No
/// answer shows a text with a byte too few or too many (the end bytes hold no word, and a cut is never inside a
/// word), so the scan counts what it read: the spans, the bytes of their texts, and a sum over the texts
/// (`testing::scan_read`). One part of a text condition reads each live cut text once. A text that is not cut, a
/// dead version of a span, a condition on the error text and a store with the switch off read nothing.
#[test]
fn the_scan_reads_each_cut_text_whole() -> Result<()> {
    let d = dir("scan-reads");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let mut spans: Vec<Span> = (0..50u64).map(|i| sp(&format!("t{}", i % 4), &format!("s{i}"), i as i64, &mixed(i, 5 + (i as usize * 11) % 120), &made_up(i, (i as usize * 41) % 700))).collect();
    spans.push(sp("t0", "ends", 500, &format!("{} ...\n\n", made_up(7, 300)), &format!("{}{}", made_up(8, 300), "-".repeat(256))));
    spans.push(sp("t0", "no-word", 501, &"-- ".repeat(200), &format!("{} {}", made_up(9, 500), long_word())));
    spans.push(sp("t0", "short", 502, "a short text", ""));
    spans.last_mut().unwrap().error = Some(made_up(10, 400)); // an error text is never cut
    for part in spans.chunks(20) {
        st.write(part.to_vec())?;
        st.commit()?;
    }
    for s in spans.iter_mut().take(8) {
        (s.input, s.output) = (std::mem::take(&mut s.output), mixed(900, 60));
    }
    st.upsert(spans[..8].to_vec())?; // the old versions are dead documents: the scan must not read them
    st.commit()?;
    assert!(st.segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs > 0), "no dead document is left: the test says nothing about them");
    // What the index holds of each text (change 3b-2): with the switch on the scan reads every text that has a piece
    // (its own, or a pointer); with it off, only the texts with a pointer. A text written whole has neither.
    let (mut cut, mut pointed): (Vec<&String>, Vec<&String>) = (Vec::new(), Vec::new());
    for row in testing::pieces_of(&st)? {
        let want = spans.iter().find(|s| s.trace_id == row.trace_id && s.span_id == row.span_id).expect("a span of the test");
        for (t, text) in row.texts.iter().zip([&want.input, &want.output]) {
            if !t.own.is_empty() || t.has_recipe {
                cut.push(text);
            }
            if t.has_recipe {
                pointed.push(text);
            }
        }
    }
    let sums = |texts: &[&String]| [texts.len() as u64, texts.iter().map(|t| t.len() as u64).sum(), texts.iter().fold(0u64, |sum, t| sum.wrapping_add(testing::text_sum(t)))];
    let once = sums(&cut);
    assert!(cut.len() > 60 && cut.iter().filter(|t| pieces_of(t) >= 2).count() > 40, "{} texts with a piece", cut.len());
    let read = |f: &Filter| -> Result<[u64; 3]> {
        let before = testing::scan_read(&st);
        st.count(f)?;
        let after = testing::scan_read(&st);
        Ok(std::array::from_fn(|i| after[i].wrapping_sub(before[i])))
    };
    testing::scan_search(&st, false); // (a test may have left the switch of this thread on)
    assert_eq!(read(&text(Text::words("w1")))?, [0; 3], "the switch is off: the fast search answers (gate 4)");
    let budget = testing::state_budget(&st, 1);
    assert_eq!(read(&text(Text::words("w1")))?, sums(&pointed), "the fast search has no room: the scan reads the texts with a pointer");
    testing::state_budget(&st, budget);
    testing::scan_search(&st, true);
    // `contains` of two pieces: one whose pieces have words in every segment and text field
    for t in [Text::words("w1"), Text::phrase("refund policy"), Text::contains("1 w"), Text::prefix("ref"), Text::contains("und")] {
        assert_eq!(read(&text(t.clone()))?, once, "{t:?}: one part reads each live cut text once, whole");
    }
    // A segment and text field where a piece of a `contains` of two pieces has no word (own or W) is not read: its
    // word limit, asked first, says no span of it can match (gate 5 step 1, D321).
    let some = read(&text(Text::contains("fund pol")))?;
    assert!(some[0] > 0 && some[0] < once[0] && some[1] < once[1], "{some:?}, all {once:?}");
    assert_eq!(read(&text(Text::contains("qqqq pol")))?, [0; 3], "a piece with no word anywhere reads nothing");
    // Two parts: each reads the cut texts of a segment, but Tantivy does not ask the second part for a segment
    // where the first has no span (F51).
    let two = read(&text(Text::words("w1 w2")))?;
    assert!(two[0] > once[0] && two[0] <= 2 * once[0] && two[1] > once[1] && two[1] <= 2 * once[1], "two parts: {two:?}, one part {once:?}");
    assert_eq!(read(&Filter { error_text: Some(Text::words("w1")), ..Default::default() })?, [0; 3], "the error text is not cut");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A segment with more cut text than one small index of the scan takes (4 MB): the scan goes on with a second
/// small index, and no answer is lost. Words that only the first spans have, that only the last have, and that
/// all have.
#[test]
fn a_scan_of_more_text_than_one_small_index() -> Result<()> {
    let d = dir("scan-big");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    // 60 spans of about 100 KB each, in one commit: one segment with 6 MB of cut text
    let spans: Vec<Span> = (0..60u64).map(|i| sp("t", &format!("s{i}"), i as i64, &format!("early{} {} late{} every", i / 10, made_up(i, 17_000), i / 10), "")).collect();
    st.write(spans.clone())?;
    st.commit()?;
    assert!(spans.iter().map(|s| s.input.len()).sum::<usize>() > 5 << 20 && st.segments()?.iter().filter(|s| s.index == "spans").count() == 1);
    let count = |t: Text| both(&st, &text(t)).unwrap();
    assert_eq!((count(Text::words("early0")), count(Text::words("late5")), count(Text::contains("ate5")), count(Text::prefix("ever"))), (10, 10, 10, 60));
    assert_eq!((count(Text::phrase("late2 every")), count(Text::words("early3 late3")), count(Text::words("early3 late4"))), (10, 10, 0));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A text of exactly `bytes` bytes: a word that only it has at its start (`first<i>`), made-up words, and a word
/// that only it has at its very end (`last<i>`).
fn sized(i: u64, bytes: usize) -> String {
    let (mut t, end) = (format!("first{i} {}", made_up(i, bytes / 5)), format!(" last{i}"));
    t.truncate(bytes - end.len());
    t + &end
}

/// Large texts through the scan (docs/DESIGN-PIECES.md 6.7 point 5; since gate 6 the streaming scan, which holds no
/// text): inputs of 3, 2, 5, 2 and 2 MiB in one segment and one output of 5 MiB. A run of texts under the scan lock
/// ends when it has read 4 MiB (one text at least, a text is never cut): the runs of the input are [3, 2], [5],
/// [2, 2], and the output is one run. Every mode finds a word at the start and at the very end of each text, in
/// each run, and reads each text whole.
/// (History: the scan of whole texts, the reference of the tests now, closed a small index after the text that
/// reached the limit. A second review found it; every answer was right, the memory of a batch was not bounded as
/// said.)
#[test]
fn the_scan_reads_large_texts_in_runs() -> Result<()> {
    const MIB: usize = 1 << 20;
    let d = dir("scan-batches");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let sizes = [3 * MIB, 2 * MIB, 5 * MIB, 2 * MIB, 2 * MIB];
    let mut spans: Vec<Span> = sizes.iter().enumerate().map(|(i, bytes)| sp("t", &format!("s{i}"), i as i64, &sized(i as u64, *bytes), "")).collect();
    assert_eq!(spans.iter().map(|s| s.input.len()).collect::<Vec<_>>(), sizes);
    spans[0].output = sized(9, 5 * MIB);
    st.write(spans)?;
    st.commit()?;
    assert_eq!(st.segments()?.iter().filter(|s| s.index == "spans").count(), 1, "the five texts must be in one segment");
    testing::scan_search(&st, true);
    let m = MIB as u64;
    // every mode: the runs do not depend on the query
    for (t, found) in [(Text::words("first0"), 1), (Text::phrase("w1 w2"), 0), (Text::contains("ast2"), 1), (Text::prefix("last"), 5), (Text::words("first3 last3"), 1)] {
        let (turns, read) = (testing::scan_turns(&st)[2], testing::scan_read(&st));
        assert_eq!(st.count(&text(t.clone()))?, found, "{t:?}");
        // (the second part of a query of two parts is asked too: both parts have a span in the segment)
        let parts = if matches!(&t, Text::Words(w) if w.contains(' ')) { 2 } else { 1 };
        let now = testing::scan_read(&st);
        assert_eq!([now[0] - read[0], now[1] - read[1]], [6 * parts, 19 * m * parts], "{t:?}: [texts, bytes] read: each text once for each part");
        assert_eq!(testing::scan_turns(&st)[2] - turns, 4 * parts, "{t:?}: the runs of the scan: three of the input, one of the output");
    }
    testing::scan_search(&st, false);
    // The answers, by both searches: a word at the start and at the very end of each text, in each run.
    let count = |t: Text| both(&st, &text(t)).unwrap();
    for i in 0..5 {
        assert_eq!((count(Text::words(format!("first{i}"))), count(Text::words(format!("last{i}"))), count(Text::contains(format!("ast{i}"))), count(Text::words(format!("first{i} last{i}")))), (1, 1, 1, 1), "text {i}");
    }
    assert_eq!((count(Text::words("first1 last2")), count(Text::prefix("firs")), count(Text::phrase("last4 first4"))), (0, 5, 0));
    assert_eq!((count(Text::words("first9")), count(Text::words("last9 first0")), count(Text::phrase("last9 first0"))), (1, 1, 0), "the output of 5 MiB");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The limit of 16,384 words for the pieces of a `contains` text is the limit of the segment, whatever the scan
/// reads: it is counted on the words of the whole texts of the segment before a text is read (gate 5). Three texts
/// of 2.5 MiB in one segment, each with 3,000 words `a<i>a` that only it has: `contains("a a")` matches 9,000 words
/// with its first piece and 9,000 with its last. Today's search refuses it; the search of a store with pieces
/// refuses it by the same error, gives no answer of its own, and reads no text.
#[test]
fn scan_keeps_the_word_limit_of_the_segment() -> Result<()> {
    let d = dir("scan-limit");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let spans: Vec<Span> = (0..3)
        .map(|part| {
            let mut t: String = (part * 3000..(part + 1) * 3000).map(|i| format!("a{i}a a{i}a ")).collect();
            t.push_str(&"-".repeat((5 << 19) - t.len()));
            sp("t", &format!("s{part}"), part as i64, &t, "")
        })
        .collect();
    st.write(spans)?;
    st.commit()?;
    assert_eq!(st.segments()?.iter().filter(|s| s.index == "spans").count(), 1);
    // answered queries: by today's search, and by the scan of the three texts (the test switch)
    assert_eq!(both(&st, &text(Text::words("a4000a"))), Ok(1));
    assert_eq!(both(&st, &text(Text::contains("4000a a4000"))), Ok(1), "two pieces that match few words");
    let refused = both(&st, &text(Text::contains("a a"))).expect_err("18,000 words for two pieces: over the limit of the segment");
    assert!(refused.contains("more than 16384 different words in one segment"), "{refused}");
    // the scan read no text for the refused query: the limit is asked first
    let read = testing::scan_read(&st);
    testing::scan_search(&st, true);
    assert!(st.count(&text(Text::contains("a a"))).is_err());
    assert_eq!(testing::scan_read(&st), read, "a refused query reads no text");
    assert_eq!(st.count(&text(Text::contains("4000a a4000")))?, 1);
    assert_eq!(testing::scan_read(&st)[0] - read[0], 3, "an answered one reads the three texts");
    testing::scan_search(&st, false);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// Every call that takes a text condition gives the same answer with the scan search as with today's search:
/// lists with pages, counts, trace queries with span conditions and with a root condition, aggregates with a text
/// filter, the export with a filter, and a delete by filter (the writer thread runs its query).
#[test]
fn the_scan_search_answers_every_call() -> Result<()> {
    let dirs = [dir("calls-scan"), dir("calls-today")];
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: true, ..manual() })?];
    testing::scan_search(&stores[0], true);
    testing::scan_search(&stores[1], false);
    let spans: Vec<Span> = (0..90u64)
        .map(|i| {
            let mut s = sp(&format!("t{}", i % 15), &format!("s{i}"), i as i64 * 10, &mixed(i, 10 + (i as usize * 7) % 90), &made_up(i % 7, 100 + (i as usize * 29) % 500));
            (s.kind, s.parent_span_id) = (["model_generation", "tool_call"][i as usize % 2].to_string(), (i >= 15).then(|| format!("s{}", i % 15)));
            s.error = (i % 6 == 0).then(|| format!("timeout after refund policy {i}"));
            s
        })
        .collect();
    for st in &stores {
        for part in spans.chunks(40) {
            st.write(part.to_vec())?;
            st.commit()?;
        }
    }
    let texts = [Text::words("refund w7"), Text::phrase("refund policy"), Text::contains("fund pol"), Text::prefix("invoice 20"), Text::contains("ipped"), Text::prefix("w1"), Text::words("人人生而自由"), Text::phrase("no such words here")];
    let mut answers = 0;
    for t in &texts {
        let f = text(t.clone());
        let with_error = Filter { error_text: Some(Text::prefix("timeout after ref")), ..f.clone() };
        let tree = Filter { or: Some(vec![f.clone(), Filter { kind: Some("tool_call".into()), not: Some(Box::new(f.clone())), ..Default::default() }]), ..Default::default() };
        let run = |st: &Store| -> Result<Vec<String>> {
            let mut out = vec![format!("{:?}", (st.count(&f)?, st.count(&with_error)?, st.count(&tree)?))];
            let mut q = SearchQuery { filter: f.clone(), limit: 7, sort: Sort::Newest, preview_chars: Some(40), ..Default::default() };
            loop {
                let page = st.search_query(&q)?;
                out.push(format!("{:?}", page.spans));
                match page.next_cursor {
                    Some(c) => q.cursor = Some(c),
                    None => break,
                }
            }
            for filter in [TraceFilter { any_span: vec![f.clone()], ..Default::default() }, TraceFilter { root: Some(f.clone()), ..Default::default() }, TraceFilter { any_span: vec![f.clone(), with_error.clone()], ..Default::default() }] {
                out.push(format!("{:?}", st.find_traces(&TraceQuery { filter, limit: 100, ..Default::default() })?));
            }
            let sums = AggregateQuery { filter: f.clone(), group_by: GroupBy::Field(StrField::Kind), metrics: vec![Metric::TotalTokens, Metric::ErrorCount], ..Default::default() };
            out.push(format!("{:?}", st.aggregate_query(&sums)?));
            out.push(st.export(&ExportQuery { filter: f.clone(), ..Default::default() })?.collect::<Result<String>>()?);
            Ok(out)
        };
        let (scan, today) = (run(&stores[0])?, run(&stores[1])?);
        assert_eq!(scan.len(), today.len(), "{t:?}");
        for (i, (a, b)) in scan.iter().zip(&today).enumerate() {
            assert!(a == b, "{t:?}: answer {i} differs: {} and {} bytes", a.len(), b.len());
        }
        answers += scan.len();
    }
    assert!(answers > 60 && testing::scan_read(&stores[0])[0] > 3000 && testing::scan_read(&stores[1]) == [0; 3], "{answers} answers, {:?} read", testing::scan_read(&stores[0]));
    // A delete by filter: the traces with a span that has the words. The same report, and the same spans stay.
    let gone = DeleteTraces::Filter(TraceFilter { any_span: vec![text(Text::contains("fund pol"))], ..Default::default() });
    let read = testing::scan_read(&stores[0])[0];
    let reports = [stores[0].delete_traces(&gone)?, stores[1].delete_traces(&gone)?];
    assert_eq!(format!("{:?}", reports[0]), format!("{:?}", reports[1]));
    assert!(reports[0].traces_deleted > 0 && testing::scan_read(&stores[0])[0] > read, "{:?}", reports[0]);
    let left = |st: &Store| -> Result<String> { st.export(&ExportQuery::default())?.collect() };
    assert!(left(&stores[0])? == left(&stores[1])? && stores[0].span_count() == stores[1].span_count() && stores[0].span_count() < 90);
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
