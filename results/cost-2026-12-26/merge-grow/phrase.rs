//! What a phrase search looks at after each small commit. Copy this file to crates/core/examples/phrase.rs; phrase.py runs it.
//! `Store::search_query` visits the segments from the newest on, in rounds of 1, 2, 4, 8 segments. This counts for each
//! search how many segments it gave to the search threads, and works out from the layout which documents lie in them.
use magpiedb::*;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let commits: Vec<Vec<Span>> = serde_json::from_slice(&std::fs::read(&a[2]).unwrap()).unwrap();
    let st = Store::open(&a[1], Options { commit_interval: None, durability: Durability::None, min_free_bytes: Some(0), ..Default::default() })?;
    let q: SearchQuery = serde_json::from_value(serde_json::json!({"filter": {"text": {"phrase": a[3]}}, "limit": 50})).unwrap();
    // place of the last segment that is needed -> (searches, sum of ms, sum of documents looked at)
    let mut by_place: BTreeMap<(usize, usize), (u32, f64, u64)> = BTreeMap::new();
    let (mut ms, mut docs_seen, mut segs_seen) = (vec![], vec![], vec![]);
    for (i, spans) in commits.into_iter().enumerate() {
        let before = testing::MERGES_STARTED.load(std::sync::atomic::Ordering::Relaxed);
        st.write(spans)?;
        st.commit()?;
        std::thread::sleep(Duration::from_millis(if testing::MERGES_STARTED.load(std::sync::atomic::Ordering::Relaxed) > before { 400 } else { 10 }));
        let mut segs: Vec<SegmentInfo> = st.segments()?.into_iter().filter(|s| s.index == "spans").collect();
        segs.sort_by_key(|s| std::cmp::Reverse(s.to));
        st.search_query(&q)?; // the files of a new segment are read
        let work = testing::LIST_WORK.get()[3];
        let unpacked = testing::packed_counts(&st);
        let mut times: Vec<f64> = (0..5)
            .map(|_| {
                let t = Instant::now();
                let r = st.search_query(&q).unwrap();
                assert_eq!(r.spans.len(), 50);
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        let visited = 1 + ((testing::LIST_WORK.get()[3] - work) / 5) as usize;
        // the place of the segment that holds the oldest row of the answer
        let oldest = st.search_query(&q)?.spans.last().unwrap().started_at;
        let need = segs.iter().filter(|s| s.to.unwrap() >= oldest).count();
        let looked: u64 = segs.iter().take(visited).map(|s| (s.docs + s.deleted_docs) as u64).sum();
        let e = by_place.entry((need, visited)).or_default();
        *e = (e.0 + 1, e.1 + times[2], e.2 + looked);
        ms.push(times[2]);
        docs_seen.push(looked);
        segs_seen.push(visited);
        if i % 100 == 60 {
            eprintln!("{i}: need {need}, visited {visited}, {:.2} ms, {:?}, {unpacked:?}", times[2], segs.iter().map(|s| s.docs).collect::<Vec<_>>());
        }
    }
    ms.sort_by(f64::total_cmp);
    docs_seen.sort();
    segs_seen.sort();
    let n = ms.len();
    println!(
        "{}",
        serde_json::json!({"searches": n, "ms_p50": ms[n / 2], "ms_p95": ms[n * 95 / 100], "segments_visited_p50": segs_seen[n / 2], "segments_visited_avg": segs_seen.iter().sum::<usize>() as f64 / n as f64, "spans_in_them_p50": docs_seen[n / 2], "spans_in_them_p95": docs_seen[n * 95 / 100],
            "by_segments_needed_and_visited": by_place.iter().map(|((need, seen), (n, ms, docs))| serde_json::json!({"needed": need, "visited": seen, "searches": n, "ms_avg": ms / *n as f64, "spans_in_them_avg": docs / *n as u64})).collect::<Vec<_>>()})
    );
    st.close()
}
