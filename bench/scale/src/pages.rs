//! `magpie-scale pages`: on a kept store (`run --keep`), the cost of trace pages far down the list, each fetched
//! with its cursor (no offset), against page 1; and the cost of previews on span and trace pages. Every answer is
//! checked: the walk returns each trace once, a page fetched again from its cursor is the same page, previews equal
//! the stored text. Prints JSON (`--out` to write it): a timing check, not a result unless run on a quiet machine.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use magpiedb::*;
use serde_json::{json, Value};

use crate::gen::COMMON;

const PAGE: usize = 50;
const PAGES: [usize; 4] = [1, 10, 100, 1000];
const RUNS: usize = 15;
const PREVIEW: usize = 200;
/// Pages of the preview check, each fetched first without and then with previews (blocks not yet cached).
const PREVIEW_PAGES: usize = 20;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn first(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub fn run(st: &Store) -> Result<Value, String> {
    let e = |e: Error| e.to_string();
    let tq = |cursor: Option<String>, preview_chars: Option<usize>| TraceQuery { limit: PAGE, cursor, preview_chars, ..Default::default() };

    // 1. One walk (not timed) for the cursors; every trace must come once.
    let (mut cur, mut seen, mut at) = (None, HashSet::new(), Vec::new());
    for k in 1..=*PAGES.last().unwrap() {
        let l = st.find_traces(&tq(cur.clone(), None)).map_err(e)?;
        let ids: Vec<String> = l.traces.into_iter().map(|t| t.trace_id).collect();
        for id in &ids {
            if !seen.insert(id.clone()) {
                return Err(format!("walk: trace {id} on two pages (page {k})"));
            }
        }
        if PAGES.contains(&k) {
            at.push((k, cur.clone(), ids));
        }
        match l.next_cursor {
            Some(c) => cur = Some(c),
            None => break,
        }
    }
    let mut times: HashMap<usize, Vec<f64>> = HashMap::new();
    for _ in 0..RUNS {
        for (k, c, want) in &at {
            let t0 = Instant::now();
            let l = st.find_traces(&tq(c.clone(), None)).map_err(e)?;
            times.entry(*k).or_default().push(ms(t0));
            if l.traces.iter().map(|t| &t.trace_id).ne(want.iter()) {
                return Err(format!("page {k} from its cursor is not the page of the walk"));
            }
        }
    }
    let pages: Vec<Value> = at.iter().map(|(k, _, ids)| json!({"page": k, "rows": ids.len(), "median_ms": median(times[k].clone())})).collect();

    // 2. Previews. Span pages: the newest spans with COMMON, PREVIEW_PAGES pages of PAGE. Trace pages: the first
    // PREVIEW_PAGES pages of all traces. Each page: without previews, with previews (first read of those spans),
    // with previews again (doc store blocks cached).
    let (mut s_plain, mut s_cold, mut s_warm, mut t_plain, mut t_cold, mut t_warm) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut chars, mut checked) = (0usize, 0usize);
    // Stored spans that the first read of each page with previews read (counts, `testing::PREVIEW_READS`).
    let (mut s_read, mut t_read) = (0u64, 0u64);
    let stored_spans_read = || testing::PREVIEW_READS.get()[0];
    let mut sq = SearchQuery { filter: Filter { text: Some(Text::words(COMMON)), ..Default::default() }, limit: PAGE, ..Default::default() };
    let mut tcur = None;
    for _ in 0..PREVIEW_PAGES {
        let t0 = Instant::now();
        let plain = st.search_query(&sq).map_err(e)?;
        s_plain.push(ms(t0));
        let with = SearchQuery { preview_chars: Some(PREVIEW), ..sq.clone() };
        let before = stored_spans_read();
        let t0 = Instant::now();
        let p = st.search_query(&with).map_err(e)?;
        s_cold.push(ms(t0));
        s_read += stored_spans_read() - before;
        let t0 = Instant::now();
        let again = st.search_query(&with).map_err(e)?;
        s_warm.push(ms(t0));
        if p != again || p.spans.iter().map(|r| (&r.trace_id, &r.span_id)).ne(plain.spans.iter().map(|r| (&r.trace_id, &r.span_id))) {
            return Err("span page with previews differs".into());
        }
        // one row per page against the stored span
        if let Some(r) = p.spans.first() {
            let sp = st.get_trace(&r.trace_id).map_err(e)?.into_iter().find(|s| s.span_id == r.span_id).ok_or("span of a row is not stored")?;
            if r.input_preview.as_deref() != Some(&first(&sp.input, PREVIEW)) || r.output_preview.as_deref() != Some(&first(&sp.output, PREVIEW)) {
                return Err(format!("span {} preview differs from the stored text", r.span_id));
            }
            checked += 1;
        }
        chars += p.spans.iter().map(|r| r.input_preview.as_ref().unwrap().chars().count() + r.output_preview.as_ref().unwrap().chars().count()).sum::<usize>();
        match plain.next_cursor {
            Some(c) => sq.cursor = Some(c),
            None => break,
        }

        let t0 = Instant::now();
        let plain = st.find_traces(&tq(tcur.clone(), None)).map_err(e)?;
        t_plain.push(ms(t0));
        let before = stored_spans_read();
        let t0 = Instant::now();
        let l = st.find_traces(&tq(tcur.clone(), Some(PREVIEW))).map_err(e)?;
        t_cold.push(ms(t0));
        t_read += stored_spans_read() - before;
        let t0 = Instant::now();
        let again = st.find_traces(&tq(tcur.clone(), Some(PREVIEW))).map_err(e)?;
        t_warm.push(ms(t0));
        if l != again || l.traces.iter().map(|t| &t.trace_id).ne(plain.traces.iter().map(|t| &t.trace_id)) {
            return Err("trace page with previews differs".into());
        }
        if let Some(t) = l.traces.first() {
            let spans = st.get_trace(&t.trace_id).map_err(e)?;
            let root = spans.iter().find(|s| s.span_id == t.root_span_id).ok_or("root span not stored")?;
            let last = spans
                .iter()
                .filter(|s| s.ended_at.is_some() && !s.output.is_empty())
                .min_by(|a, b| b.ended_at.cmp(&a.ended_at).then(a.started_at.cmp(&b.started_at)).then(a.span_id.cmp(&b.span_id)));
            let want = (first(&root.input, PREVIEW), last.map_or(String::new(), |s| first(&s.output, PREVIEW)));
            if (t.input_preview.clone(), t.output_preview.clone()) != (Some(want.0), Some(want.1)) {
                return Err(format!("trace {} previews differ from the stored spans", t.trace_id));
            }
            checked += 1;
        }
        chars += l.traces.iter().map(|t| t.input_preview.as_ref().unwrap().chars().count() + t.output_preview.as_ref().unwrap().chars().count()).sum::<usize>();
        tcur = plain.next_cursor;
    }
    let row = |v: &[f64]| json!({"median_ms": median(v.to_vec()), "pages": v.len()});
    Ok(json!({
        "store": {"spans": st.span_count(), "traces": st.trace_count(), "segments": st.segment_count(), "disk_bytes": st.disk_bytes().map_err(e)?},
        "trace_pages": {"page_size": PAGE, "runs": RUNS, "pages": pages, "walked_traces": seen.len()},
        "previews": {
            "chars": PREVIEW, "page_size": PAGE, "preview_chars_read": chars, "rows_checked_against_stored_text": checked,
            "span_pages": {"plain": row(&s_plain), "previews_first_read": row(&s_cold), "previews_again": row(&s_warm), "stored_spans_read_by_the_first_reads": s_read},
            "trace_pages": {"plain": row(&t_plain), "previews_first_read": row(&t_cold), "previews_again": row(&t_warm), "stored_spans_read_by_the_first_reads": t_read},
        },
    }))
}
