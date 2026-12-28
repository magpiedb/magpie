// The lists of a store and of its control, page by page, for the tests of gate 7 (`tests/pack_lists.rs`) and of its
// joint with gate 8 (`tests/pack_lists_again.rs`). A test file takes them in with `include!`, after `base.rs`.
use std::sync::Mutex;

/// One test at a time: the counts and the account are of the process.
static ONE: Mutex<()> = Mutex::new(());
fn alone() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every page of a list of spans, from the first to the one with no cursor. An error ends the list and stands in it.
fn span_pages(st: &Store, fl: &Filter, sort: Sort, limit: usize, previews: Option<usize>) -> (String, u64) {
    let (mut cursor, mut rows, mut pages) = (None, Vec::new(), 0u64);
    loop {
        match st.search_query(&SearchQuery { filter: fl.clone(), sort, limit, cursor: cursor.take(), preview_chars: previews }) {
            Ok(list) => {
                assert!(list.spans.len() <= limit, "a page of {} rows for a limit of {limit}", list.spans.len());
                rows.push(format!("[{}]", list.spans.into_iter().map(|s| format!("{}/{}@{}{}", s.trace_id, s.span_id, s.started_at, s.input_preview.map_or(String::new(), |p| format!("~{p}~{}", s.output_preview.unwrap_or_default())))).collect::<Vec<_>>().join(" ")));
                pages += 1;
                match list.next_cursor {
                    Some(c) => cursor = Some(c),
                    None => break,
                }
                assert!(pages < 100_000, "a list that never ends");
            }
            Err(e) => {
                rows.push(format!("ERROR {e}"));
                break;
            }
        }
    }
    (rows.join(" "), pages)
}

/// Every page of a list of traces.
fn trace_pages(st: &Store, q: &Value, sort: Sort, limit: usize, ids: bool) -> String {
    let (mut cursor, mut rows, mut pages): (Option<String>, Vec<String>, u64) = (None, Vec::new(), 0);
    loop {
        let mut tq: TraceQuery = serde_json::from_value(q.clone()).unwrap_or_else(|e| panic!("{q}: {e}"));
        (tq.sort, tq.limit, tq.cursor) = (sort, limit, cursor.take());
        let page = match ids {
            true => st.find_trace_ids(&tq).map(|l| (format!("{} of {:?}", l.trace_ids.join(","), l.count), l.next_cursor)),
            false => st.find_traces(&tq).map(|l| (format!("{} of {}", l.traces.iter().map(|t| format!("{}@{}", t.trace_id, t.started_at)).collect::<Vec<_>>().join(","), l.count), l.next_cursor)),
        };
        match page {
            Ok((row, next)) => {
                rows.push(format!("[{row}]"));
                pages += 1;
                match next {
                    Some(c) => cursor = Some(c),
                    None => break,
                }
                assert!(pages < 100_000, "a list that never ends");
            }
            Err(e) => {
                rows.push(format!("ERROR {e}"));
                break;
            }
        }
    }
    rows.join(" ")
}

/// The lists of one filter, each with a name: lists of spans (two orders, three sizes of a page, one with previews)
/// and lists of traces (two orders, with the count of all).
fn lists(st: &Store, f: &Value) -> Vec<(String, String)> {
    let fl = filter(f);
    let mut out = Vec::new();
    for sort in [Sort::Newest, Sort::Oldest] {
        for limit in [1, 4, 25] {
            out.push((format!("spans, {sort:?}, pages of {limit}"), span_pages(st, &fl, sort, limit, None).0));
        }
        out.push((format!("spans with previews, {sort:?}, pages of 3"), span_pages(st, &fl, sort, 3, Some(24)).0));
        out.push((format!("traces, {sort:?}, pages of 2"), trace_pages(st, &json!({"anySpan": [f]}), sort, 2, false)));
    }
    out.push(("trace ids, pages of 3".into(), trace_pages(st, &json!({"anySpan": [f]}), Sort::Newest, 3, true)));
    out.push(("traces by their root, pages of 3".into(), trace_pages(st, &json!({"root": f}), Sort::Oldest, 3, false)));
    out
}

fn same_lists(when: &str, f: &Value, got: &[(String, String)], want: &[(String, String)]) {
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(160)..(at + 160).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs for the filter {f}\nwith packs ({} bytes): {:?}\nthe control ({} bytes): {:?}", a.len(), show(a), b.len(), show(b));
        }
    }
}

/// The frames that the searches of packs opened so far, and their plain bytes.
fn opened() -> (u64, u64) {
    let c = testing::pack_search_counts();
    (c[4], c[5])
}

/// A store whose packs lie one after the other in time: `packs` packs of `runs` runs each. Every span has the word
/// `common` and the phrase `needle of pack <n>`; `shared words` stand in every span, apart from each other.
fn timeline(tag: &str, packs: usize, runs: usize, opts: Option<Options>) -> Pair {
    let mut p = Pair::new(tag, true);
    if let Some(opts) = opts {
        p.opts = opts;
        p.reopen();
    }
    for k in 0..packs {
        let mut traces = Vec::new();
        for r in 0..runs {
            let trace = format!("t{k:03}-{r}");
            let at = (k * runs + r) as i64 * 10_000;
            let spans: Vec<Span> = (0..3)
                .map(|i| {
                    let mut s = Span::new(&trace, format!("{trace}-s{i}"), "tool_call", at + i * 100);
                    s.input = format!("common filler{k}; {LONG} {i}; the needle of pack {k} run {r}. {}tail{i}", "padding ".repeat(90));
                    s.output = format!("answer {i} of run {r}");
                    s
                })
                .collect();
            p.write(spans, false);
            traces.push(trace);
        }
        p.publish(&traces);
    }
    p
}

/// A phrase of ten words that every span of `timeline` has. It is longer than the lists of a pack (8 words), so
/// the lists are sure of no row and every row needs its text.
const LONG: &str = "shared words of every step alpha beta gamma delta epsilon zeta";

fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}
fn phrase(w: &str) -> Filter {
    Filter { text: Some(Text::Phrase(w.into())), ..Default::default() }
}
