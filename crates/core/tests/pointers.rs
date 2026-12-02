//! The pointer writer (ANU-72 build step 3, change 3b-2; docs/DESIGN-PIECES.md 3.4 to 3.7, 5.3, 12.2): a store with
//! `Options::pieces` keeps a piece that an earlier span of its trace and hour holds once, as a pointer.
//!
//! THE RULE OF THESE TESTS: a control store gets the same calls with `pieces` off, and every read of the two is the
//! same; after every commit the invariants hold on what the index says (`shared/invariants.rs`).

use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-pointers-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// A store with pieces and its control store with none.
fn two(tag: &str, opts: &Options) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    Ok(([Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts.clone() })?], dirs))
}

fn close(stores: [Store; 2], dirs: [std::path::PathBuf; 2]) -> Result<()> {
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// Made-up words: `n` words with the tag, so that the cutter finds many places to cut (crates/core/docs/agent-pieces.md).
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// A chat: each call sends the whole history (every input and output before it) and a new message, and answers.
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let ask = words(&format!("{trace}q{i}"), size);
            let input = format!("{history}{ask}");
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            sp(trace, &format!("c{i:02}"), at + i as i64, &input, &answer)
        })
        .collect()
}

/// The lines of an export, sorted: copies with one start come in no promised order (D144).
fn lines(e: Export) -> Result<String> {
    let text: String = e.collect::<Result<_>>()?;
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    Ok(lines.join("\n"))
}

/// Every read that gives a text or answers a text condition, each with a name.
fn reads(st: &Store, finds: &[Text]) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let export = lines(st.export(&ExportQuery::default())?)?;
    let spans: Vec<Span> = export.lines().map(|l| serde_json::from_str(l).expect("an export line is a span")).collect();
    out.push(("export".into(), export));
    let mut traces: Vec<&str> = spans.iter().map(|s| s.trace_id.as_str()).collect();
    traces.sort_unstable();
    traces.dedup();
    for t in &traces {
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t)?)));
    }
    for s in &spans {
        out.push((format!("get_span {} {}", s.trace_id, s.span_id), format!("{:?}", st.get_span(&s.trace_id, &s.span_id)?)));
    }
    for n in [1, 150, KEPT_PREVIEW_CHARS, KEPT_PREVIEW_CHARS + 1, 2000] {
        let page = st.search_query(&SearchQuery { limit: 1000, sort: Sort::Newest, preview_chars: Some(n), ..Default::default() })?;
        out.push((format!("search_query with {n} characters"), format!("{page:?}")));
        out.push((format!("find_traces with {n} characters"), format!("{:?}", st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(n), ..Default::default() })?)));
    }
    for t in finds {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        out.push((format!("count {t:?}"), format!("{:?}", st.count(&f).map_err(|e| e.to_string()))));
        out.push((format!("page {t:?}"), format!("{:?}", st.search_query(&SearchQuery { filter: f.clone(), limit: 1000, preview_chars: Some(300), ..Default::default() }).map_err(|e| e.to_string()))));
        out.push((format!("traces {t:?}"), format!("{:?}", st.find_traces(&TraceQuery { filter: TraceFilter { any_span: vec![f.clone()], ..Default::default() }, limit: 1000, ..Default::default() }).map_err(|e| e.to_string()))));
    }
    Ok(out)
}

fn same_reads(when: &str, got: &[(String, String)], want: &[(String, String)]) {
    assert_eq!(got.iter().map(|r| &r.0).collect::<Vec<_>>(), want.iter().map(|r| &r.0).collect::<Vec<_>>(), "{when}: the reads");
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(80)..(at + 80).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs at byte {at} ({} and {} bytes): {:?} and {:?}", a.len(), b.len(), show(a), show(b));
        }
    }
}

fn finds() -> Vec<Text> {
    vec![
        Text::words("t0q0w3"),
        Text::phrase("t0q0w5 t0q0w6 t0q0w7"),
        Text::phrase("t1a2w49 t1q3w0"), // over a seam: the end of an answer and the next question
        Text::contains("1a2w4"),
        Text::prefix("t2q4"),
        Text::words("t1a0w10 t1q5w2"),
        Text::phrase("no such words"),
    ]
}

/// A chat whose calls each send their whole history: the pieces of the history are pointers. Every read is the
/// control's; the invariants hold; there are pointers, stitches and stored previews. After a reopen too (a trace
/// that is not in the cache writes whole texts: it does not share).
#[test]
fn a_chat_reads_back_and_holds_the_invariants() -> Result<()> {
    let (stores, dirs) = two("chat", &manual())?;
    for t in 0..3 {
        let spans = chat(&format!("t{t}"), t * 1000, 8, 50);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let seen = invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    assert!(seen[1] > 10 && seen[2] > 50 && seen[4] > 10, "texts with a pointer, pointer pieces, stitches: {seen:?}");
    assert!(invariants::check(&stores[1]).map_err(Error::InvalidQuery)?[1] == 0, "the control has no pointer");
    same_reads("after the commits", &reads(&stores[0], &finds())?, &reads(&stores[1], &finds())?);
    let c = testing::piece_counts(&stores[0]);
    assert!(c[3] > 50 && c[10] == 0, "pointer pieces, texts written whole because the trace does not share: {c:?}");
    // After a reopen the traces are not in the cache: new writes of them are whole.
    let [a, b] = stores;
    a.close()?;
    b.close()?;
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], manual())?];
    let more = chat("t1", 1000, 10, 50).split_off(8);
    for st in &stores {
        st.write(more.clone())?;
        st.commit()?;
    }
    invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    same_reads("after a reopen", &reads(&stores[0], &finds())?, &reads(&stores[1], &finds())?);
    assert_eq!(testing::piece_counts(&stores[0])[10], 4, "4 texts of an old trace written whole after the reopen");
    close(stores, dirs)
}

/// The review of 3b-1 (P2): a text with pointers next to a short text that is written whole in the same document
/// (one value, no piece). Both directions: a pointer input with a plain output, a pointer output with a plain
/// input; and an owner whose other text is plain. Every read is the control's: `get_span`, `get_trace`, the export,
/// previews, and a search that the scan answers.
#[test]
fn a_pointer_text_next_to_a_plain_text() -> Result<()> {
    let (stores, dirs) = two("mixed", &manual())?;
    let long = words("mx", 80);
    let spans = vec![
        sp("t", "owner", 1_000, &long, "a short plain answer"),
        sp("t", "pointer-in", 1_100, &long, "plain output"),
        sp("t", "pointer-out", 1_200, "plain input", &long),
        sp("t", "both", 1_300, &long, &format!("{long}{}", words("tail", 40))),
    ];
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
    }
    let seen = invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    assert!(seen[1] >= 3, "texts with a pointer: {seen:?}");
    let finds = [Text::phrase("mxw10 mxw11"), Text::words("plain"), Text::phrase("short plain answer"), Text::prefix("tailw3")];
    same_reads("a pointer text next to a plain text", &reads(&stores[0], &finds)?, &reads(&stores[1], &finds)?);
    close(stores, dirs)
}
