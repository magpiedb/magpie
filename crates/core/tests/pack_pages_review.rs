//! The tests of the review of gate 4 (the frames that a reader keeps) that compare answers with a control: hard
//! texts, and readers next to publishes. From `review/pack-gate4-tests.patch` of `claude/review-pack-gate4`.
//!
//! The three probes of copies of that patch only print which reader opens a frame twice (findings 1 to 3 of
//! `review/pack-gate4.md`, open): they are not here. `review/pack-int2.md` names them.
#![cfg(feature = "test-next-format")]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing;
use magpiedb::*;

struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("magpie-review-gate4-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}
fn words(rng: &mut Rng, bytes: usize) -> String {
    let mut t = String::with_capacity(bytes + 16);
    while t.len() < bytes {
        t.push_str(&format!("w{:05} ", rng.below(100_000)));
    }
    t
}
fn options(threads: usize) -> Options {
    Options { commit_interval: None, durability: Durability::None, indexing_threads: threads, ..Default::default() }
}
fn shape() -> Shape {
    Shape { level: 3, ..SHAPE }
}
/// Steps that share nothing, `bytes` of text each.
fn apart(rng: &mut Rng, trace: &str, steps: i64, bytes: usize, name: &str) -> Vec<Span> {
    (0..steps)
        .map(|i| {
            let mut s = Span::new(trace, format!("p{i:04}"), "tool_call", i * 1000);
            s.name = name.to_string();
            (s.input, s.output) = (words(rng, bytes / 2), words(rng, bytes / 2));
            s
        })
        .collect()
}
/// (frames unpacked, different frames, plain bytes) of a call.
fn work<T>(f: impl FnOnce() -> T) -> (T, (usize, usize, usize)) {
    testing::FRAMES_OPENED.set(Some(Vec::new()));
    let out = f();
    let log = testing::FRAMES_OPENED.take().unwrap();
    let different: BTreeSet<(u64, usize)> = log.iter().map(|(p, f, _)| (*p, *f)).collect();
    (out, (log.len(), different.len(), log.iter().map(|x| x.2).sum()))
}

/// Answers against the control: one very large frame, empty texts, characters of 2, 3 and 4 bytes at the cut of a
/// preview, a deleted trace, a replaced packed span, a cursor that ends inside a frame.
#[test]
fn hard_texts_are_those_of_the_control() {
    let dir = Dir::new("hard");
    let [st, control] = ["packed", "control"].map(|d| Store::open(dir.0.join(d), options(1)).unwrap());
    let mut rng = Rng(5);
    let both = |spans: Vec<Span>, upsert: bool| {
        for s in [&st, &control] {
            if upsert { s.upsert(spans.clone()) } else { s.write(spans.clone()) }.unwrap();
            s.commit().unwrap();
        }
    };
    let mut all = Vec::new();
    // t0: a run with a history (shared parts), texts of many-byte characters. The shared part ends at a plain sign.
    let alphabets = ["\u{e9}", "\u{4f60}", "\u{1f600}", "a\u{1f600}", "\u{e9}\u{4f60}\u{1f600}x"];
    for (t, alpha) in alphabets.iter().enumerate() {
        let mut history = String::new();
        let spans: Vec<Span> = (0..12)
            .map(|i| {
                let mut s = Span::new(format!("t{t}"), format!("s{i:02}"), "model_generation", (t * 100 + i) as i64 * 10);
                history.push_str(&alpha.repeat(1 + rng.below(90)));
                history.push_str(if i % 3 == 0 { "" } else { " " });
                s.input = history.clone();
                s.output = if i % 4 == 1 { String::new() } else { alpha.repeat(rng.below(400)) };
                if i == 7 {
                    s.input.clear();
                }
                s
            })
            .collect();
        all.extend(spans.clone());
        both(spans, false);
    }
    // big: one span with 3 MB of input: a frame of its own, over what a call keeps with its packed bytes.
    let mut big = Span::new("big", "s00", "model_generation", 5);
    big.input = format!("{}\u{1f600}", words(&mut rng, 3 << 20));
    big.output = "\u{4f60}".repeat(300);
    all.push(big.clone());
    both(vec![big], false);
    // gone: a trace that is packed and then deleted. again: a packed span that is replaced.
    let gone: Vec<Span> = apart(&mut rng, "gone", 6, 3000, "x");
    both(gone, false);
    let ids: Vec<String> = (0..alphabets.len()).map(|t| format!("t{t}")).chain(["big".to_string(), "gone".to_string()]).collect();
    let small = Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE };
    let done = testing::publish_packs(&st, &ids[..3], Some(small)).unwrap();
    assert!(done.pack.is_some());
    let done = testing::publish_packs(&st, &ids[3..], Some(shape())).unwrap();
    assert!(done.pack.is_some() && done.over.is_empty(), "{:?}", done.over);
    for s in [&st, &control] {
        s.delete_trace("gone").unwrap();
        s.commit().unwrap();
    }
    let mut again = all[3].clone();
    again.input = "\u{1f600}".repeat(250);
    both(vec![again], true);
    let mut copy = all[5].clone(); // a live copy of a packed span
    copy.output = "\u{e9}".repeat(201);
    both(vec![copy], false);
    let rule = testing::pack_rule(&st).unwrap();
    assert!(rule.packed > 40 && rule.packed < rule.documents, "{rule:?}");
    let mut pages = 0;
    let (_, w) = work(|| {
        for sort in [Sort::Newest, Sort::Oldest] {
            for limit in [1, 2, 5, 13, 50, 1000] {
                for n in [0, 1, 2, 3, 49, 50, 51, 199, 200, 201, 202, 1000, 3 << 20, usize::MAX / 4, usize::MAX] {
                    let mut q = SearchQuery { sort, limit, preview_chars: Some(n), ..Default::default() };
                    loop {
                        let (got, want) = (st.search_query(&q).unwrap(), control.search_query(&q).unwrap());
                        assert!(format!("{got:?}") == format!("{want:?}"), "page: sort {sort:?} limit {limit} n {n} cursor {:?}", q.cursor);
                        pages += 1;
                        match got.next_cursor {
                            Some(c) => q.cursor = Some(c),
                            None => break,
                        }
                    }
                }
            }
        }
        for n in [0, 1, 200, 201, 5000, usize::MAX] {
            let q = TraceQuery { limit: 100, preview_chars: Some(n), ..Default::default() };
            assert_eq!(format!("{:?}", st.find_traces(&q).unwrap()), format!("{:?}", control.find_traces(&q).unwrap()), "find_traces {n}");
        }
        for t in &ids {
            assert_eq!(format!("{:?}", st.get_trace(t).unwrap()), format!("{:?}", control.get_trace(t).unwrap()), "get_trace {t}");
            let l = |s: &Store| serde_json::to_string(&s.trace_spans(&TraceSpansQuery { trace_id: t.clone(), limit: 100, cursor: None }).unwrap()).unwrap();
            assert_eq!(l(&st), l(&control), "trace_spans {t}");
        }
        for s in &all {
            assert_eq!(format!("{:?}", st.get_span(&s.trace_id, &s.span_id).unwrap()), format!("{:?}", control.get_span(&s.trace_id, &s.span_id).unwrap()));
        }
        let lines = |s: &Store| s.export(&ExportQuery::default()).unwrap().map(Result::unwrap).collect::<String>();
        assert!(lines(&st) == lines(&control), "export");
        let d = |s: &Store| serde_json::to_string(&s.diff_traces(&DiffQuery { a: "t0".into(), b: "t3".into(), preview_chars: Some(300), ..Default::default() }).unwrap()).unwrap();
        assert_eq!(d(&st), d(&control), "diff");
    });
    println!("REVIEW hard texts: {pages} pages the same as the control; frames unpacked {}, different {}", w.0, w.1);
    st.close().unwrap();
    control.close().unwrap();
}

/// Readers next to publishes and merges: two threads read pages with cursors, traces, an export and chosen spans
/// while the writer packs one trace after the other and commits. Every answer is that of the control.
#[test]
fn readers_next_to_publishes() {
    let dir = Dir::new("race");
    let [st, control] = ["packed", "control"].map(|d| Store::open(dir.0.join(d), options(2)).unwrap());
    let mut rng = Rng(31);
    let traces: Vec<String> = (0..40).map(|t| format!("t{t:02}")).collect();
    for (n, t) in traces.iter().enumerate() {
        let mut history = String::new();
        let spans: Vec<Span> = (0..8)
            .map(|i| {
                let mut s = Span::new(t.clone(), format!("s{i}"), "model_generation", (n * 10 + i) as i64);
                history.push_str(&words(&mut rng, 1500));
                (s.input, s.output) = (history.clone(), format!("\u{1f600}{}", words(&mut rng, 900)));
                s
            })
            .collect();
        for s in [&st, &control] {
            s.write(spans.clone()).unwrap();
            s.commit().unwrap();
        }
    }
    let pages = |s: &Store, sort: Sort, n: usize| -> Result<String> {
        let (mut q, mut out) = (SearchQuery { sort, limit: 17, preview_chars: Some(n), ..Default::default() }, String::new());
        loop {
            let page = s.search_query(&q)?;
            out.push_str(&format!("{:?}\n", page.spans));
            match page.next_cursor {
                Some(c) => q.cursor = Some(c),
                None => return Ok(out),
            }
        }
    };
    let ids: Vec<&str> = (0..8).map(|i| ["s0", "s1", "s2", "s3", "s4", "s5", "s6", "s7"][i]).collect();
    let read = |s: &Store, round: usize| -> Result<Vec<String>> {
        let t = &traces[round % traces.len()];
        Ok(vec![
            pages(s, Sort::Newest, 200)?,
            pages(s, Sort::Oldest, 700)?,
            format!("{:?}", s.get_trace(t)?),
            s.export(&ExportQuery { filter: Filter { trace_id: Some(t.clone()), ..Default::default() } })?.collect::<Result<String>>()?,
            format!("{:?}", magpiedb::internals::map_spans(s, t, &ids, |x| format!("{x:?}"))?),
            format!("{:?}", s.find_traces(&TraceQuery { limit: 100, preview_chars: Some(900), ..Default::default() })?),
        ])
    };
    let want: Vec<Vec<String>> = (0..traces.len()).map(|r| read(&control, r).unwrap()).collect();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let small = Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE };
    let rounds: usize = std::thread::scope(|sc| {
        let readers: Vec<_> = (0..2)
            .map(|k| {
                let (st, want, stop, read) = (&st, &want, &stop, &read);
                sc.spawn(move || {
                    let mut round = k * 7;
                    while !stop.load(Relaxed) {
                        let got = read(st, round).unwrap_or_else(|e| panic!("round {round}: an error next to a publish: {e}"));
                        for (i, (g, w)) in got.iter().zip(&want[round % want.len()]).enumerate() {
                            assert!(g == w, "round {round}: read {i} is not that of the control");
                        }
                        round += 1;
                    }
                    round - k * 7
                })
            })
            .collect();
        for (n, t) in traces.iter().enumerate() {
            let done = testing::publish_packs(&st, std::slice::from_ref(t), Some(if n % 2 == 0 { small } else { shape() })).unwrap();
            assert!(done.pack.is_some());
            st.commit().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        stop.store(true, Relaxed);
        readers.into_iter().map(|r| r.join().unwrap()).sum()
    });
    let rule = testing::pack_rule(&st).unwrap();
    println!("REVIEW race: {rounds} rounds of 6 reads next to {} publishes, all as the control; packed documents {} of {}", traces.len(), rule.packed, rule.documents);
    assert!(rounds > 20 && rule.packed == rule.documents);
    st.close().unwrap();
    control.close().unwrap();
}
