//! Not a test: what the scan search of pieces reads on a store (ANU-72 build step 3, gate 2). Counts, no times.
//!
//! `SCAN_STORE=<store folder> SCAN_TRUTH=<data/<profile>/truth.json> [SCAN_OUT=<file>] cargo test --release -p magpiedb --test scan_reads -- --ignored --nocapture`
//!
//! The store: one that cut its texts (`PIECES=1 bench/magpie/run.sh <profile> zstd9-b1048576`). It is opened
//! read-only. The queries are made from the needles of the truth file (made-up words of `bench/gen.mjs`: never run
//! this on a real data set and keep the file, a needle of real text must not go into a result file). Each query is
//! counted with today's search and with the scan search: the two counts must be equal, or the run fails.
//! For each query: the answer, and the stored spans and the text bytes that the scan read (`testing::scan_read`).
//! One part of a text condition reads each live span with a cut input once and each with a cut output once.

use magpiedb::*;

#[test]
#[ignore]
fn reads() -> Result<()> {
    let dir = std::env::var("SCAN_STORE").expect("SCAN_STORE=<store folder>");
    let truth: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(std::env::var("SCAN_TRUTH").expect("SCAN_TRUTH=<truth.json>"))?).unwrap();
    let needle = |name: &str| truth["needles"][name].as_str().unwrap_or_else(|| panic!("the truth file has no needle {name}")).to_string();
    let (rare, common, phrase) = (needle("RARE"), needle("COMMON"), needle("PHRASE"));
    let st = Store::open(&dir, Options { read_only: true, ..Default::default() })?;
    let text = |t: Text| Filter { text: Some(t), ..Default::default() };
    let queries: Vec<(&str, Filter)> = vec![
        ("words, one rare word", text(Text::words(&rare))),
        ("words, one common word", text(Text::words(&common))),
        ("words, the three words of the phrase (three parts)", text(Text::words(&phrase))),
        ("phrase of three words", text(Text::phrase(&phrase))),
        ("contains, one piece (the rare word without its first and last letter)", text(Text::contains(&rare[1..rare.len() - 1]))),
        ("contains, several pieces (the phrase without its first and last letter)", text(Text::contains(&phrase[1..phrase.len() - 1]))),
        ("prefix, one piece (the rare word without its last letter)", text(Text::prefix(&rare[..rare.len() - 1]))),
        ("prefix, several pieces (the phrase without its last letter)", text(Text::prefix(&phrase[..phrase.len() - 1]))),
        ("errorText, one common word (the error text is never cut)", Filter { error_text: Some(Text::words(&common)), ..Default::default() }),
        ("words, one common word, and a kind", Filter { kind: Some("tool_call".into()), ..text(Text::words(&common)) }),
        ("words, one common word, and a trace id that no span has", Filter { trace_id: Some("no such trace".into()), ..text(Text::words(&common)) }),
    ];
    let mut rows = Vec::new();
    for (name, f) in &queries {
        testing::scan_search(&st, false);
        let today = st.count(f)?;
        testing::scan_search(&st, true);
        let before = testing::scan_read(&st);
        let scan = st.count(f)?;
        let after = testing::scan_read(&st);
        assert_eq!(scan, today, "{name}: the scan search and today's search differ");
        rows.push(serde_json::json!({"query": name, "answer": today, "the_same_answer_by_both_searches": true, "stored_spans_read_by_the_scan": after[0] - before[0], "text_bytes_read_by_the_scan": after[1] - before[1]}));
    }
    let out = serde_json::json!({
        "what": "What the scan search of pieces reads (crates/core/tests/scan_reads.rs, ANU-72 build step 3, gate 2). Counts, no times. A store that cut its texts, every piece own. One part of a text condition reads each live span with a cut input once and each with a cut output once: the first row is the count of cut texts of the store. In an AND, Tantivy does not ask a later part or condition for a segment where an earlier one has no span.",
        "store": dir,
        "spans": st.span_count(),
        "segments_of_the_span_index": st.segments()?.iter().filter(|s| s.index == "spans").count(),
        "queries": rows,
    });
    let pretty = serde_json::to_string_pretty(&out).unwrap();
    println!("{pretty}");
    if let Ok(path) = std::env::var("SCAN_OUT") {
        std::fs::write(path, pretty + "\n")?;
    }
    Ok(())
}
