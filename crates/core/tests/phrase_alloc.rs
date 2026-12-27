//! A phrase with a few answers in a large segment of a store with pieces allocates no bit set of the segment
//! (ANU-72; fast.rs `Found`, D715, F203): a count allocates the same in a segment of 100,000 spans as in one of
//! 12,500, when the lists of its words are as long in both. Before, the fast search made a bit set of the whole
//! segment for the cell of each text field, copied it for the answer and read it word by word: 39% of a count that
//! finds 87 spans in 454,445.
//!
//! The allocator counts the bytes of the whole process (every thread), so this file has one test only.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

struct Counting;

/// Every byte allocated (a growth by `realloc` counts its new bytes).
static TOTAL: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            TOTAL.fetch_add(layout.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() && new_size > layout.size() {
            TOTAL.fetch_add(new_size - layout.size(), Relaxed);
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

const SPANS: usize = 100_000;

/// The bytes that one warm count of a phrase in 5 of `spans` spans allocates, and the spans of the segment.
fn count_allocates(spans: usize) -> Result<(usize, usize)> {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`).
    testing::CUT_ALL.set(true);
    let dir = std::env::temp_dir().join(format!("magpie-phrase-alloc-{spans}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // One indexing thread: the spans of the load go into one segment.
    let st = Store::open(&dir, Options { pieces: true, commit_interval: None, durability: Durability::None, indexing_threads: 1, ..Default::default() })?;
    let sp = |trace: String, id: String, at: i64, input: String, output: String| {
        let mut s = Span::new(trace, id, "model_generation", at);
        (s.input, s.output, s.ended_at) = (input, output, Some(at + 1));
        s
    };
    // Short spans; 5 of them have the phrase in the input. About 2,000 more have both words of the phrase, not next
    // to each other, so only the places tell. The lists of the two words are as long in a small segment as in a
    // large one: what a count reads of them does not grow with the segment.
    let mut all: Vec<Span> = (0..spans)
        .map(|i| {
            let input = match i {
                _ if i % (spans / 5) == 17 => format!("filler{} north south filler{}", i % 97, i % 89),
                _ if i % (spans / 2_000) == 3 => format!("south filler{} north filler{}", i % 97, i % 89),
                _ => format!("filler{} filler{}", i % 97, i % 89),
            };
            sp(format!("f{}", i / 4), format!("s{i}"), i as i64, input, format!("reply{}", i % 53))
        })
        .collect();
    // A chat: each call sends the history, so its later inputs have pointers, and the fast search of pieces
    // answers the segment. Its messages do not have the phrase. It is near the start: in the first segment.
    let words = |tag: &str| (0..300).map(|i| format!("{tag}w{i} ")).collect::<String>();
    let mut history = String::new();
    for i in 0..6 {
        let input = format!("{history}{}", words(&format!("q{i}")));
        let answer = words(&format!("a{i}"));
        history = format!("{input}{answer}");
        all.insert(1_000 + i, sp("chat".into(), format!("c{i}"), (spans + i) as i64, input, answer));
    }
    st.write(all)?;
    st.commit()?;
    let largest = st.segments()?.into_iter().filter(|s| s.index == "spans").map(|s| s.docs as usize).max().unwrap_or(0);
    assert!(largest >= spans, "one segment has every span: {largest}");
    let f = Filter { text: Some(Text::phrase("north south")), ..Default::default() };
    let names = |start: &str| testing::FAST_NAMES.iter().position(|n| n.starts_with(start)).expect("the count");
    let (phrase, bits) = (names("segments answered by the fast search: a phrase"), names("bit sets of a whole segment made for the answer of a phrase"));
    // Warm: the parts of the reader state are made by the first calls.
    for _ in 0..3 {
        assert_eq!(st.count(&f)?, 5);
    }
    let before = testing::fast_counts(&st);
    let start = TOTAL.load(Relaxed);
    let n = st.count(&f)?;
    let allocated = TOTAL.load(Relaxed) - start;
    let after = testing::fast_counts(&st);
    assert_eq!(n, 5);
    assert_eq!((after[phrase] - before[phrase], after[bits] - before[bits]), (1, 0), "{spans} spans: the fast search answered the input of the segment with the chat, with no bit set of the segment");
    st.close()?;
    std::fs::remove_dir_all(&dir)?;
    Ok((allocated, largest))
}

#[test]
fn a_phrase_of_few_spans_allocates_the_same_in_a_small_and_a_large_segment() -> Result<()> {
    let (small, _) = count_allocates(SPANS / 8)?;
    let (large, largest) = count_allocates(SPANS)?;
    // The old code made four bit sets of the segment for this count (a cell and its copy for each text field).
    let bit_set = largest.div_ceil(64) * 8;
    assert!(large < small + bit_set, "a count of a phrase in 5 spans allocated {small} bytes in a segment of {} spans and {large} in one of {SPANS}: more than one bit set ({bit_set} bytes) apart", SPANS / 8);
    Ok(())
}
