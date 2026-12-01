//! The file format of pieces (ANU-72, docs/DESIGN-PIECES.md; schema 10), and the cut with every piece own (build
//! step 2, the test switch `testing::CUT_TEXTS`).
//!
//! Build step 1: a text that is empty has no value, a query is tokenized with the plain analyzer, a phrase has a
//! limit, and the counter of piece numbers is in every commit. The analyzer itself is tested in `src/tokenizer.rs`.
//! Build step 2 (from `cut_texts` on): a long text is stored as one value for each piece, and every read gives it
//! back byte for byte; the index holds the words and positions of the whole text; the columns say what the
//! document has. The cut rules themselves are tested in `src/cut.rs`.

use magpiedb::*;
use tantivy::schema::{IndexRecordOption, Value as _};
use tantivy::{postings::Postings as _, DocSet as _, TantivyDocument, Term};

fn dir(tag: &str) -> std::path::PathBuf {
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
/// 4,096 positions, with a mark as its word). It reads back as before: an empty text, `has_input` and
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
    let index = tantivy::Index::open_in_dir(&d).map_err(Error::Index)?;
    let s = index.reader().map_err(Error::Index)?.searcher();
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
    let index = tantivy::Index::open_in_dir(&d).map_err(Error::Index)?;
    let s = index.reader().map_err(Error::Index)?.searcher();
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

/// A phrase of 4,096 positions or more is refused: an empty value of a text field is a gap of 4,096 positions, and
/// a longer phrase could match over it. 4,095 positions are searched as before.
#[test]
fn a_phrase_has_a_limit() -> Result<()> {
    let d = dir("limit");
    let st = Store::open(&d, manual())?;
    let big = long_word();
    let words = |n: usize| (0..n).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
    let cjk = |n: usize| "错".repeat(n);
    let over_long = |between: usize| format!("first {}last", format!("{big} ").repeat(between));
    let mut failed = sp("t", "e", 4, "", "");
    failed.error = Some(words(4100));
    st.write(vec![sp("t", "a", 1, &words(4100), &cjk(4100)), sp("t", "b", 2, &over_long(4093), &over_long(4094)), failed])?;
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
    // two words with words too long to index between them: the positions count, not the words
    assert_eq!(count(Text::phrase(over_long(4093)))?, 1); // 4,095 positions
    refused(count(Text::phrase(over_long(4094))), "two words 4,095 positions apart"); // 4,096 positions: it is in the data
    // `contains` and `prefix` are phrases too
    assert_eq!((count(Text::contains(words(4095)))?, count(Text::prefix(over_long(4093)))?), (1, 1));
    refused(count(Text::contains(words(4096))), "contains");
    refused(count(Text::prefix(over_long(4094))), "prefix");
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
    [d.join("meta.json"), d.join("traces").join("meta.json")].map(|meta| {
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(meta).unwrap()).unwrap();
        let payload: serde_json::Value = serde_json::from_str(meta["payload"].as_str().expect("a commit of ours")).unwrap();
        payload["next_piece"].as_u64().expect("next_piece is in the payload")
    })
}

/// Spans with an input and an output that a store with the switch on cuts: 2 pieces or more each. The texts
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

/// How many pieces a store with the switch on cuts a text into (0: the text is not cut).
fn pieces_of(text: &str) -> u64 {
    if text.len() < internals::CUT_FROM { 0 } else { internals::Cutter::new(internals::TARGET).cut(text).pieces.len() as u64 }
}

/// The piece numbers that a store with the switch on uses up for these spans.
fn numbers(spans: &[Span]) -> u64 {
    spans.iter().map(|s| pieces_of(&s.input) + pieces_of(&s.output)).sum()
}

/// The counter of piece numbers is in every commit of both indexes, and a store that opens goes on from it. A
/// store cuts texts only with the test switch on: each piece of a text that is written takes one number.
#[test]
fn next_piece_survives_a_reopen() -> Result<()> {
    let d = dir("counter");
    // without the switch (every store today): 0, in both indexes, also for long texts
    testing::CUT_TEXTS.set(false);
    let st = Store::open(&d, manual())?;
    st.write(few("t", 0, 4))?;
    st.close()?;
    assert_eq!(next_piece(&d), [0, 0]);
    testing::CUT_TEXTS.set(true);
    let st = Store::open(&d, manual())?;
    let (a, b) = (numbers(&few("t", 10, 5)), numbers(&few("t", 10, 2)));
    assert!(a >= 20 && b >= 8, "each text has 2 pieces or more: {a}, {b}");
    st.write(few("t", 10, 5))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [a, a]);
    st.upsert(few("t", 10, 2))?; // a replaced span takes new numbers
    st.write(vec![sp("t", "short", 50, "a short text", "")])?; // a text that is not cut takes none
    st.close()?;
    assert_eq!(next_piece(&d), [a + b, a + b]);
    // a reopen goes on from the commit, also when this writer takes no number
    testing::CUT_TEXTS.set(false);
    let st = Store::open(&d, manual())?;
    st.write(few("u", 20, 1))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [a + b, a + b]);
    st.close()?;
    testing::CUT_TEXTS.set(true);
    let st = Store::open(&d, manual())?;
    st.write(few("u", 30, 1))?;
    st.commit()?;
    let all = a + b + numbers(&few("u", 30, 1));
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
    testing::CUT_TEXTS.set(false);
    let st = Store::open(&d, manual())?;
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
    testing::CUT_TEXTS.set(true);
    let place = std::env::var("MAGPIE_PIECES_CHILD_WHERE").unwrap_or_default();
    let st = Store::open(&dir, Options { commit_interval: None, durability: durability_of(&place), ..Default::default() })?;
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
/// number that the span index does not): the store opens with the number of the last commit of the span index, and
/// the replay of the write log takes the lost numbers again. A crash between the two commits of a drop: `open`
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
        testing::CUT_TEXTS.set(true);
        // `open` applies the log again and commits; with no log (the drop) it only ends the drop
        let st = Store::open(&d, Options { commit_interval: None, durability: durability_of(place), ..Default::default() })?;
        testing::CUT_TEXTS.set(false);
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
        assert_eq!((st.span_count(), next_piece(&d)), (if place == "drop" { 0 } else { 7 }, [all, all]), "{place}");
        if place != "drop" {
            let want: Vec<Span> = few("t", 0, 5).into_iter().chain(few("t", 10, 2)).collect();
            assert_eq!(st.get_trace("t")?, want, "{place}: the spans after the crash");
            let lines: String = st.export(&ExportQuery::default())?.collect::<Result<_>>()?;
            assert_eq!(lines.lines().map(|l| serde_json::from_str::<Span>(l).unwrap()).collect::<Vec<_>>(), want, "{place}: the export after the crash");
            // the summary and its previews: those of a store that had no crash and cuts nothing
            let control_dir = dir(&format!("crash-{place}-control"));
            let control = Store::open(&control_dir, manual())?;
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

/// `Options::pieces` is in the options and changes nothing yet: the same spans give the same answers and the same
/// documents with it on. (The test switch that cuts texts is another thing: it is off here.)
#[test]
fn the_option_changes_nothing_yet() -> Result<()> {
    assert!(!Options::default().pieces);
    testing::CUT_TEXTS.set(false);
    let text_of = |i: i64| (0..400).map(|w| format!("word{} ", (w * 7 + i) % 90)).collect::<String>(); // 2.6 KB, the same pieces in every span
    let mut seen = Vec::new();
    for pieces in [false, true] {
        let d = dir(&format!("option-{pieces}"));
        let st = Store::open(&d, Options { pieces, ..manual() })?;
        st.write((0..20).map(|i| sp("t", &format!("s{i}"), i, &text_of(0), &text_of(i % 2))))?;
        st.close()?;
        assert_eq!(next_piece(&d), [0, 0], "pieces: {pieces}");
        let st = Store::open(&d, Options { pieces: !pieces, read_only: true, ..manual() })?; // not a part of the format
        let spans: Vec<String> = st.get_trace("t")?.iter().map(|s| serde_json::to_string(s).unwrap()).collect();
        let counts = (st.count(&text(Text::phrase("word7 word14")))?, st.count(&text(Text::words("word1")))?, st.span_count());
        drop(st);
        let index = tantivy::Index::open_in_dir(&d).map_err(Error::Index)?;
        let s = index.reader().map_err(Error::Index)?.searcher();
        // every new field of schema 10 is empty: no term, no column value, no stored value
        let mut new_fields = 0;
        for name in ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out", "r_in_end", "r_out_end", "r_piece", "w_in", "w_out"] {
            let field = index.schema().get_field(name).expect("a field of schema 10");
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
        seen.push((spans, counts, new_fields, input_terms));
        std::fs::remove_dir_all(&d)?;
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!((seen[0].1, seen[0].2, seen[0].3), ((20, 20, 20), 11, 20));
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
    for meta in [d.join("meta.json"), d.join("traces").join("meta.json")] {
        let old = change_payload(&meta, |p| p["schema_version"] = 9.into());
        for read_only in [false, true] {
            let e = Store::open(&d, Options { read_only, ..manual() }).err().unwrap_or_else(|| panic!("{} with schema 9 opened (read_only {read_only})", meta.display()));
            assert!(e.to_string().contains("schema 9"), "{}: {e}", meta.display());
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

/// A `next_piece` that is not a count refuses the open: the writer never goes on from a counter it cannot read. A
/// payload with no `next_piece` still parses (0): no writer of schema 10 makes one, and the default is there so that
/// a payload of an older schema gets the clear message about its schema, not a parse error.
#[test]
fn next_piece_missing_or_wrong_in_a_payload() -> Result<()> {
    let d = dir("payload");
    testing::CUT_TEXTS.set(true);
    let st = Store::open(&d, manual())?;
    st.write(few("t", 0, 2))?;
    st.close()?;
    let (two, one) = (numbers(&few("t", 0, 2)), numbers(&few("t", 10, 1)));
    assert!(two >= 8 && one >= 4);
    assert_eq!(next_piece(&d), [two, two]);
    let metas = [d.join("meta.json"), d.join("traces").join("meta.json")];
    // not a count: refused, by a writer and by a read-only open
    for wrong in [serde_json::Value::Null, (-1).into(), "6".into(), 1.5.into()] {
        let old = change_payload(&metas[0], |p| p["next_piece"] = wrong.clone());
        for read_only in [false, true] {
            assert!(Store::open(&d, Options { read_only, ..manual() }).is_err(), "next_piece {wrong} opened (read_only {read_only})");
        }
        std::fs::write(&metas[0], old)?;
    }
    // not there, in both indexes: the store opens and counts from 0
    for meta in &metas {
        change_payload(meta, |p| {
            p.as_object_mut().unwrap().remove("next_piece").expect("next_piece was in the payload");
        });
    }
    let st = Store::open(&d, manual())?;
    assert_eq!(st.span_count(), 2);
    st.write(few("t", 10, 1))?;
    st.close()?;
    assert_eq!(next_piece(&d), [one, one]);
    testing::CUT_TEXTS.set(false);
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

/// Two stores for the same writes: `[0]` cuts long texts (the switch is on), `[1]` does not (every store today).
fn pair(tag: &str, opts: &Options) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-cut")), dir(&format!("{tag}-whole"))];
    testing::CUT_TEXTS.set(true);
    let cut = Store::open(&dirs[0], opts.clone())?;
    testing::CUT_TEXTS.set(false);
    Ok(([cut, Store::open(&dirs[1], opts.clone())?], dirs))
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
    let index = tantivy::Index::open_in_dir(d).map_err(Error::Index)?;
    let s = index.reader().map_err(Error::Index)?.searcher();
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
/// by time and a delete with a purge, and after a close: by a writer with the switch off and by a read-only store.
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
    testing::CUT_TEXTS.set(true);
    let cut = Store::open(&dirs[0], manual())?;
    testing::CUT_TEXTS.set(false);
    let stores = [cut, Store::open(&dirs[1], manual())?];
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
    assert!(many[0] >= 6 && many[1] >= 5 && ends[0] >= 2 && ends[1] >= 2, "{many:?} texts of several values, {ends:?} with end bytes");
    whole.close()?;
    assert_eq!(values_in_the_files(&dirs[1])?, ([0, 0], [0, 0]));

    // A store reads cut texts with the switch off too: a writer, and a read-only store.
    for read_only in [false, true] {
        let st = Store::open(&dirs[0], Options { read_only, ..manual() })?;
        same_reads(if read_only { "a read-only store" } else { "a writer with the switch off" }, &reads(&st)?, &want);
        drop(st);
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// (field, word, span id, position) of every entry of the text fields in the span index of a store.
fn entries(d: &std::path::Path) -> Result<std::collections::BTreeSet<(&'static str, String, String, u32)>> {
    let index = tantivy::Index::open_in_dir(d).map_err(Error::Index)?;
    let s = index.reader().map_err(Error::Index)?.searcher();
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
    testing::CUT_TEXTS.set(true);
    let st = Store::open(&d, manual())?;
    testing::CUT_TEXTS.set(false);
    let mut spans: Vec<Span> = (0..60u64).map(|i| sp(&format!("t{}", i % 5), &format!("s{i}"), i as i64, &mixed(i, 5 + (i as usize * 11) % 120), &made_up(i, (i as usize * 41) % 700))).collect();
    spans.push(sp("big", "more-than-256-pieces", 500, &made_up(77, 70_000), &made_up(78, 2_000)));
    let commits = spans.chunks(7).len();
    for part in spans.chunks(7) {
        st.write(part.to_vec())?;
        st.commit()?;
    }
    // new versions of ten spans, with other texts: new numbers
    for s in spans.iter_mut().take(10) {
        (s.input, s.output) = (std::mem::take(&mut s.output), mixed(900, 60));
    }
    st.upsert(spans[..10].to_vec())?;
    st.close()?;
    let limit = next_piece(&d)[0];
    let index = tantivy::Index::open_in_dir(&d).map_err(Error::Index)?;
    let s = index.reader().map_err(Error::Index)?.searcher();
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
                assert_eq!((numbers.len(), &recipe), (values.len(), &own), "the {} of {id}: one number for each value, and the recipe is the own numbers", names[0]);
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

/// The switch comes from the thread that opens the store, and the write log is applied with it too. With the
/// switch off nothing is cut: this is every store outside a test.
#[test]
fn the_switch_is_taken_at_open() -> Result<()> {
    let d = dir("switch");
    testing::CUT_TEXTS.set(true);
    let st = Store::open(&d, manual())?;
    testing::CUT_TEXTS.set(false); // too late for this store: it cuts
    st.write(few("t", 0, 3))?;
    st.close()?;
    assert_eq!((next_piece(&d)[0], values_in_the_files(&d)?.0), (numbers(&few("t", 0, 3)), [3, 3]));
    let st = Store::open(&d, manual())?;
    st.write(few("u", 10, 3))?;
    st.close()?;
    assert_eq!((next_piece(&d)[0], values_in_the_files(&d)?.0), (numbers(&few("t", 0, 3)), [3, 3]));
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
