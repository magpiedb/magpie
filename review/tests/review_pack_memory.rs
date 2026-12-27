//! Review, item 4: what one question holds, counted by an allocator (every thread of the process; one test at a time).
//! Run: cp review/tests/review_pack_memory.rs crates/core/tests/ &&
//!      cargo test --release -p magpiedb --test review_pack_memory -- --nocapture --test-threads=1
use magpiedb::internals::pack::format::*;
use magpiedb::internals::pack::read::Pack;
use magpiedb::internals::pack::search::{Limits, Question, Rows, Work};
use magpiedb::internals::pack::write::{Shape, Writer, SHAPE};
use magpiedb::{Filter, Text};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

struct A;
static LIVE: AtomicI64 = AtomicI64::new(0);
static PEAK: AtomicI64 = AtomicI64::new(0);
static ALL: AtomicU64 = AtomicU64::new(0);
fn add(n: i64) {
    let l = LIVE.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(l, Relaxed);
    if n > 0 {
        ALL.fetch_add(n as u64, Relaxed);
    }
}
unsafe impl GlobalAlloc for A {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size() as i64);
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        add(l.size() as i64);
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        add(-(l.size() as i64));
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static G: A = A;

struct All;
impl Rows for All {
    fn dead(&self, _: usize) -> Option<&Bits> {
        None
    }
    fn start(&self, _: usize, _: usize) -> Res<i64> {
        Ok(0)
    }
    fn fact(&self, _: usize, _: &Filter) -> Res<Bits> {
        unreachable!()
    }
}
/// One pack of these rows. Each inner list is one trace.
fn pack(shape: Shape, traces: impl Iterator<Item = Vec<(String, String)>>) -> Pack {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!("review-mem-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    let mut w = Writer::new(&d, shape).unwrap();
    let mut t = 0;
    for l in traces {
        for (a, b) in &l {
            t += 1;
            assert!(w.row(a, b, t).unwrap().is_none(), "a trace over a limit");
        }
        w.end_trace().unwrap();
    }
    w.finish(&d.join("p"), 1, 1).unwrap();
    let b = std::fs::read(d.join("p")).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    Pack::open(Box::new(b), 1, 1).unwrap()
}
fn ask(what: &str, packs: &[&Pack], text: Text, limits: Limits) -> (u64, Work, i64) {
    let q = Question::new(&Filter { text: Some(text), ..Default::default() }).unwrap();
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let all = ALL.load(Relaxed);
    let (n, w) = q.count(packs, &All, &limits).unwrap();
    let peak = PEAK.load(Relaxed) - before;
    println!(
        "{what}: {n} rows, peak {:.1} MB, all allocations {:.1} MB, pages {}, frames {}, plain {:.2} MB, text {:.2} MB, no_room {}",
        peak as f64 / 1e6, (ALL.load(Relaxed) - all) as f64 / 1e6, w.pages, w.frames, w.plain as f64 / 1e6, w.text_bytes as f64 / 1e6, w.no_room
    );
    (n, w, peak)
}
/// Made-up prose: words of a small set, so that every key is common.
fn prose(seed: u64, n: usize, words: u64) -> Vec<String> {
    let mut x = seed | 1;
    (0..n).map(|_| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        format!("w{}", (x >> 33) % words)
    }).collect()
}
const LV: Shape = Shape { level: 1, ..SHAPE };

/// A. The kept states of a frame: one text that is sent again and again, each time shorter, with another end.
#[test]
fn a_kept_states() {
    let base = prose(7, 12_000, 400);
    for rows in [500usize, 2000, 8000] {
        let p = pack(LV, std::iter::once((0..rows).map(|i| {
            let k = base.len() - i - 1;
            (base[..k].join(" ") + &format!(" end{i} "), "ok".to_string())
        }).collect()));
        println!("-- {rows} rows in one trace; the pack has {} rows, {} frames, plain {:?}", p.rows(), p.frames().len(), p.frames().iter().map(|f| f.plain).max());
        for n in [10usize, 100, 1000, 3000] {
            let from = base.len() - rows - 10 - n;
            ask(&format!("A phrase of {n} words, {rows} rows"), &[&p], Text::Phrase(base[from..][..n].join(" ")), Limits { threads: 1, ..Default::default() });
        }
    }
    // Texts like a log, and a pasted piece of it as a WORDS question: every part between spaces is `a.b.c.d`, a phrase of
    // its own, so each has a state of its own at each cut.
    let log: Vec<String> = prose(9, 12_000, 60).chunks(4).map(|c| c.join(".")).collect();
    for rows in [2000usize, 8000] {
        // `log` has 3,000 parts: the text of 8,000 rows is cut inside the words of a longer one.
        let full: Vec<&str> = log.iter().chain(&log).chain(&log).chain(&log).map(String::as_str).collect();
        let p = pack(LV, std::iter::once((0..rows).map(|i| (full[..full.len() - i].join(" ") + &format!(" end{i} "), String::new())).collect()));
        println!("-- log: {} rows, {} frames, plain {:?}", p.rows(), p.frames().len(), p.frames().iter().map(|f| f.plain).max());
        for n in [10usize, 100, 300, 1000] {
            ask(&format!("A words question of {n} log parts, {rows} rows"), &[&p], Text::Words(log[500..500 + n].join(" ")), Limits { threads: 1, ..Default::default() });
        }
        ask(&format!("A words question of 300 log parts, {rows} rows, 4 packs on 4 threads"), &[&p, &p, &p, &p], Text::Words(log[500..800].join(" ")), Limits::default());
    }
}

/// A2. The same questions on the normal shape of a chat: each input is the one before it and more.
#[test]
fn a_kept_states_of_a_growing_chat() {
    let base = prose(7, 40_000, 400);
    for rows in [500usize, 2000] {
        let p = pack(LV, std::iter::once((0..rows).map(|i| (base[..300 + i * 15].join(" ") + " ", "ok".to_string())).collect()));
        println!("-- growing chat: {} rows, {} frames", p.rows(), p.frames().len());
        for n in [100usize, 1000, 3000] {
            ask(&format!("A2 phrase of {n} words, {rows} rows"), &[&p], Text::Phrase(base[300..][..n].join(" ")), Limits { threads: 1, ..Default::default() });
        }
    }
}

/// B. The sets of rows: a leaf for each part, and two sets for each word of a phrase.
#[test]
fn b_sets_of_rows() {
    let base = prose(3, 5000, 3000).join(" ");
    let words: Vec<&str> = base.split(' ').collect();
    for rows in [100_000usize, MAX_PACK_ROWS] {
        // Many small spans, and one with a long text.
        let p = pack(Shape { depth: 3, ..LV }, (0..rows / 1000).map(|t| (0..if t == rows / 1000 - 1 { 1000 + rows % 1000 } else { 1000 }).map(|i| if t == 0 && i == 0 { (base.clone(), String::new()) } else { (format!("w{} ok", i % 50), String::new()) }).collect()));
        println!("-- {} rows, {} frames, a set of rows is {} bytes", p.rows(), p.frames().len(), p.rows().div_ceil(8));
        for n in [10usize, 100, 1000, 2000] {
            ask(&format!("B words question of {n} words"), &[&p], Text::Words(words[..n].join(" ")), Limits { threads: 1, ..Default::default() });
        }
        for n in [10usize, 100, 1000] {
            ask(&format!("B phrase of {n} words"), &[&p], Text::Phrase(words[..n].join(" ")), Limits { threads: 1, ..Default::default() });
            ask(&format!("B phrase of {n} words, Limits::sets 0"), &[&p], Text::Phrase(words[..n].join(" ")), Limits { threads: 1, sets: 0 });
        }
        let four = [&p, &p, &p, &p, &p, &p, &p, &p];
        ask("B words question of 1000 words, 8 packs on 4 threads", &four, Text::Words(words[..1000].join(" ")), Limits::default());
    }
}

/// C. The reads of pages for a long phrase. The work limit of the design (8.4) counts the plain bytes of frames only.
#[test]
fn c_pages_of_a_phrase() {
    // 200 traces of prose over 5,000 words, most of them common.
    let texts: Vec<String> = (0..200).map(|i| prose(i + 100, 3000, 5000).join(" ")).collect();
    let p = pack(LV, texts.iter().map(|t| vec![(t.clone(), String::new())]));
    println!("-- {} rows, {} frames, pages of the lists {:?}", p.rows(), p.frames().len(), (1..=p.lists()).map(|l| p.pages(l)).collect::<Vec<_>>());
    for n in [2usize, 5, 20, 100, 500, 2000] {
        let t = texts[0].split(' ').take(n).collect::<Vec<_>>().join(" ");
        ask(&format!("C phrase of {n} words"), &[&p], Text::Phrase(t), Limits { threads: 1, ..Default::default() });
    }
}

/// C2. The same word again and again, up to the limit of positions, on one small pack with the choices of the writer.
#[test]
fn c_pages_of_a_repeated_word() {
    let p = pack(LV, (0..3).map(|_| vec![("the ".repeat(5000), String::new())]));
    println!("-- {} rows, {} frames, pages of the lists {:?}", p.rows(), p.frames().len(), (1..=p.lists()).map(|l| p.pages(l)).collect::<Vec<_>>());
    for n in [10usize, 100, 1000, 4000] {
        ask(&format!("C2 phrase of {n} times `the`"), &[&p], Text::Phrase("the ".repeat(n)), Limits { threads: 1, ..Default::default() });
    }
}

/// D. 1,000 open packs: threads and memory of one count.
#[test]
fn d_a_thousand_packs() {
    let one: Vec<Pack> = (0..1000).map(|i| pack(LV, (0..3).map(|t| (0..5).map(|k| (format!("the refund {i} {t} {k} of an order"), String::new())).collect()))).collect();
    let packs: Vec<&Pack> = one.iter().collect();
    for threads in [1usize, 4, 64, 100_000] {
        let most = std::sync::Arc::new(AtomicU64::new(0));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (m, s) = (most.clone(), stop.clone());
        let h = std::thread::spawn(move || while !s.load(Relaxed) {
            if let Ok(d) = std::fs::read_dir("/proc/self/task") {
                m.fetch_max(d.count() as u64, Relaxed);
            }
        });
        let (n, w, _) = ask(&format!("D 1,000 packs, Limits::threads {threads}"), &packs, Text::Phrase("refund 7".into()), Limits { threads, ..Default::default() });
        let (n2, w2, _) = ask("D again", &packs, Text::Phrase("refund 7".into()), Limits { threads, ..Default::default() });
        stop.store(true, Relaxed);
        h.join().unwrap();
        assert_eq!((n, w), (n2, w2));
        println!("   threads of the process seen at once: {} (3 without the call)", most.load(Relaxed));
    }
}
