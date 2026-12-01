//! The file format of pieces, with nothing in it (ANU-72, docs/DESIGN-PIECES.md, build step 1; schema 10).
//!
//! No text is cut yet. These tests hold the rules that came with the format: a text that is empty has no value, a
//! query is tokenized with the plain analyzer, a phrase has a limit, and the counter of piece numbers is in every
//! commit. The analyzer itself is tested in `src/tokenizer.rs`.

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

fn few(trace: &str, from: i64, n: i64) -> Vec<Span> {
    (from..from + n).map(|i| sp(trace, &format!("s{i}"), i, "in", "out")).collect()
}

/// The counter of piece numbers is in every commit of both indexes, and a store that opens goes on from it. No
/// text is cut yet, so a test switch uses up 3 numbers for each span written.
#[test]
fn next_piece_survives_a_reopen() -> Result<()> {
    let d = dir("counter");
    // without the switch (every store today): 0, in both indexes
    let st = Store::open(&d, manual())?;
    st.write(few("t", 0, 4))?;
    st.close()?;
    assert_eq!(next_piece(&d), [0, 0]);
    testing::PIECES_PER_SPAN.set(3);
    let st = Store::open(&d, manual())?;
    st.write(few("t", 10, 5))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [15, 15]);
    st.upsert(few("t", 10, 2))?; // a replaced span takes numbers too
    st.close()?;
    assert_eq!(next_piece(&d), [21, 21]);
    // a reopen goes on from the commit, also when this writer takes no number
    testing::PIECES_PER_SPAN.set(0);
    let st = Store::open(&d, manual())?;
    st.write(few("u", 20, 1))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [21, 21]);
    st.close()?;
    testing::PIECES_PER_SPAN.set(3);
    let st = Store::open(&d, manual())?;
    st.write(few("u", 30, 1))?;
    st.commit()?;
    assert_eq!(next_piece(&d), [24, 24]);
    // the commits that are not a commit of writes keep it: a delete of a trace, a drop by time, scores alone
    st.delete_traces(&DeleteTraces::TraceIds(vec!["u".into()]))?;
    assert_eq!(next_piece(&d), [24, 24]);
    st.write_scores(vec![Score::new("t", "quality", 0.5, 1)])?;
    st.commit()?;
    assert_eq!(next_piece(&d), [24, 24]);
    st.drop_before(3_600_000)?;
    assert_eq!((next_piece(&d), st.span_count()), ([24, 24], 0));
    st.close()?;
    testing::PIECES_PER_SPAN.set(0);
    let st = Store::open(&d, manual())?;
    st.write(few("v", 40, 1))?;
    st.close()?;
    assert_eq!(next_piece(&d), [24, 24]);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The crash in a drop runs with no write log: then `open` makes no commit after the one that ends the drop, and
/// the number in that commit is the one that stays.
fn durability_of(place: &str) -> Durability {
    if place == "drop" { Durability::None } else { Durability::Os }
}

/// The child half of `next_piece_survives_a_crash`. Does nothing unless that test started it.
#[test]
fn next_piece_survives_a_crash_child() -> Result<()> {
    let Ok(dir) = std::env::var("MAGPIE_PIECES_CHILD_DIR") else { return Ok(()) };
    testing::PIECES_PER_SPAN.set(3);
    let place = std::env::var("MAGPIE_PIECES_CHILD_WHERE").unwrap_or_default();
    let st = Store::open(&dir, Options { commit_interval: None, durability: durability_of(&place), ..Default::default() })?;
    st.write(few("t", 0, 5))?;
    st.commit()?; // 15
    st.write(few("t", 10, 2))?; // in the log, in no commit
    match std::env::var("MAGPIE_PIECES_CHILD_WHERE").as_deref() {
        Ok("between") => {
            testing::ABORT_BETWEEN_COMMITS.store(true, std::sync::atomic::Ordering::Relaxed);
            st.commit()?;
        }
        // a drop commits the writes before it (both indexes: 21), then stops between its own two commits
        Ok("drop") => {
            testing::ABORT_IN_DROP.store(true, std::sync::atomic::Ordering::Relaxed);
            st.drop_before(3_600_000)?;
        }
        _ => std::process::abort(),
    }
    unreachable!("the commit did not stop the process");
}

/// A crash before a commit, and a crash between the two commits of a store commit (the traces index then holds a
/// number that the span index does not): the store opens with the number of the last commit of the span index, and
/// the replay of the write log takes the lost numbers again. A crash between the two commits of a drop: `open`
/// ends the drop with a commit of the span index alone, which keeps the number.
#[test]
fn next_piece_survives_a_crash() -> Result<()> {
    for place in ["before", "between", "drop"] {
        let d = dir(&format!("crash-{place}"));
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["next_piece_survives_a_crash_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_PIECES_CHILD_DIR", &d)
            .env("MAGPIE_PIECES_CHILD_WHERE", place)
            .output()?;
        assert!(!out.status.success(), "{place}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        let left = match place {
            "before" => [15, 15],
            "between" => [15, 21],
            _ => [21, 21],
        };
        assert_eq!(next_piece(&d), left, "{place}: what the crash left");
        testing::PIECES_PER_SPAN.set(3);
        // `open` applies the log again and commits; with no log (the drop) it only ends the drop
        let st = Store::open(&d, Options { commit_interval: None, durability: durability_of(place), ..Default::default() })?;
        testing::PIECES_PER_SPAN.set(0);
        assert_eq!((st.span_count(), next_piece(&d)), (if place == "drop" { 0 } else { 7 }, [21, 21]), "{place}");
        st.close()?;
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// `Options::pieces` is in the options and changes nothing yet: the same spans give the same answers and the same
/// documents with it on.
#[test]
fn the_option_changes_nothing_yet() -> Result<()> {
    assert!(!Options::default().pieces);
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
    testing::PIECES_PER_SPAN.set(3);
    let st = Store::open(&d, manual())?;
    st.write(few("t", 0, 2))?;
    st.close()?;
    assert_eq!(next_piece(&d), [6, 6]);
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
    assert_eq!(next_piece(&d), [3, 3]);
    testing::PIECES_PER_SPAN.set(0);
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
