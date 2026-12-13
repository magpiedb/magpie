//! A1 of the review of gates 4 and 4b (2026-12-03, `~/magpie-reviews/magpie-g4-review-a.md`): the anchor index of a
//! trace hour holds the places of ONE word, the anchor of the phrase; the input and the output field of a span can
//! choose different anchors (each its rarest word in that field). The direct path shares one work across both fields,
//! so the index of the input's anchor must never be read as the index of the output's.
//!
//! The case is ordinary writes (no layout by hand, no hook): two spans of one trace and hour with the same input and
//! the same output, so the second points to the first in both fields. The input has `alpha` and not `beta` (its
//! anchor is `beta`, found nowhere: the input fails), the output has both (its anchor is `alpha`). Every way of asking
//! must give the answer of the store with pieces off: the direct path (with and with no fallback), the whole answer,
//! the scan, pages and cursors, filters with a session id, under `not` and `or`, trace queries, and a delete by a
//! trace filter, which must delete nothing when nothing matches.

use magpiedb::testing::Narrow;
use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-anchors-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// The two stores (pieces on, pieces off) with the two spans; `head` starts the output.
fn fixture(tag: &str, head: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-on")), dir(&format!("{tag}-off"))];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts })?];
    let input = format!("alpha delta zeta {}", (0..1200).map(|i| format!("inputword{i} ")).collect::<String>());
    let output = format!("{head}{}", (0..1200).map(|i| format!("outputword{i} ")).collect::<String>());
    let spans: Vec<Span> = (0..2)
        .map(|i| {
            let mut s = Span::new("trace", &format!("span{i}"), "generation", 1000 + i);
            s.name = if i == 0 { "owner" } else { "pointer" }.into();
            s.session_id = Some("session".into());
            (s.input, s.output) = (input.clone(), output.clone());
            s
        })
        .collect();
    for s in &stores {
        s.write(spans.clone())?;
        s.commit()?;
    }
    Ok((stores, dirs))
}

/// The ids of every page of `limit` rows, following the cursor to the end.
fn pages(st: &Store, f: &Filter, limit: usize) -> Result<Vec<Vec<String>>> {
    let (mut out, mut cursor) = (Vec::new(), None);
    loop {
        let page = st.search_query(&SearchQuery { filter: f.clone(), sort: Sort::Newest, limit, preview_chars: Some(40), cursor: cursor.take() })?;
        out.push(page.spans.iter().map(|s| format!("{}/{} {:?} {:?}", s.trace_id, s.span_id, s.input_preview, s.output_preview)).collect());
        match page.next_cursor {
            Some(c) if out.len() < 10 => cursor = Some(c),
            _ => return Ok(out),
        }
    }
}

/// Every mismatch is noted, and the test fails at the end with all of them (so a record shows each way it fails).
macro_rules! same {
    ($bad:expr, $a:expr, $b:expr, $($what:tt)+) => {{
        let (a, b) = ($a, $b);
        if a != b {
            $bad.push(format!("{}: {:?} != {:?}", format!($($what)+), a, b));
        }
    }};
}

#[test]
fn each_field_tests_its_own_anchor() -> Result<()> {
    let mut bad: Vec<String> = Vec::new();
    for (case, head, want) in [("positive", "alpha beta zeta ", 2u64), ("negative", "gamma beta beta ", 0)] {
        let (stores, dirs) = fixture(case, head)?;
        let [on, off] = &stores;
        let f = Filter { trace_id: Some("trace".into()), text: Some(Text::phrase("alpha beta")), ..Default::default() };
        same!(bad, off.count(&f)?, want, "{case}: the control");
        let rows = |st: &Store| -> Result<Vec<String>> { Ok(st.search(&f, Sort::Newest, 10)?.iter().map(|r| r.span_id.clone()).collect()) };
        for mode in [Narrow::Adaptive, Narrow::Direct, Narrow::Whole] {
            testing::narrow(on, mode);
            let before = testing::fast_counts(on);
            same!(bad, on.count(&f)?, want, "{case}, {mode:?}: the count");
            let direct = testing::fast_counts(on)[15] - before[15];
            same!(bad, direct > 0, mode != Narrow::Whole, "{case}, {mode:?}: the direct path answered {direct} segments");
            same!(bad, rows(on)?, rows(off)?, "{case}, {mode:?}: the newest rows");
            same!(bad, pages(on, &f, 1)?, pages(off, &f, 1)?, "{case}, {mode:?}: pages of one row and their cursors");
        }
        testing::narrow(on, Narrow::Adaptive);
        testing::scan_search(on, true);
        same!(bad, on.count(&f)?, want, "{case}: the scan");
        testing::scan_search(on, false);
        // The same level with a session key, and the level as a child of `not` and of `or`.
        let session = Filter { trace_id: None, session_id: Some("session".into()), ..f.clone() };
        let not = Filter { not: Some(Box::new(f.clone())), ..Default::default() };
        let or = Filter { or: Some(vec![f.clone(), Filter { trace_id: Some("absent".into()), ..Default::default() }]), ..Default::default() };
        for (name, g) in [("session key", &session), ("not", &not), ("or", &or)] {
            same!(bad, on.count(g)?, off.count(g)?, "{case}: {name}");
        }
        // Trace queries: the level as a span join, and the pointer span alone.
        let any = TraceFilter { any_span: vec![f.clone()], ..Default::default() };
        let pointer = TraceFilter { any_span: vec![Filter { name: Some("pointer".into()), ..f.clone() }], ..Default::default() };
        for (name, tf) in [("any span", &any), ("the pointer span", &pointer)] {
            let q = TraceQuery { filter: tf.clone(), limit: 10, ..Default::default() };
            same!(bad, on.find_traces(&q)?.count, off.find_traces(&q)?.count, "{case}: find_traces, {name}");
        }
        // A delete by that trace filter deletes what the control deletes: nothing when nothing matches.
        let (a, b) = (on.delete_traces(&DeleteTraces::Filter(any.clone()))?, off.delete_traces(&DeleteTraces::Filter(any))?);
        same!(bad, (a.traces_deleted, a.spans_deleted), (b.traces_deleted, b.spans_deleted), "{case}: the delete by a trace filter");
        same!(bad, on.count(&Filter::default())?, off.count(&Filter::default())?, "{case}: the spans left after the delete");
        if want == 0 {
            same!(bad, on.count(&Filter::default())?, 2, "{case}: nothing matched, so nothing is deleted");
        }
        let [a, b] = stores;
        a.close()?;
        b.close()?;
        for d in dirs {
            std::fs::remove_dir_all(d)?;
        }
    }
    assert!(bad.is_empty(), "{} mismatches:\n{}", bad.len(), bad.join("\n"));
    Ok(())
}
