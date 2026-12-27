//! What a read of stored text costs, held down with counts (ANU-72, F205): the blocks of the document store that it
//! unpacks, the owner documents it reads, the places of a text it looks at, the bytes it asks from the allocator. Not a
//! time. Each with pieces off and on, and with the same answer.
//!
//! One test: the counter of the blocks (`tantivy::store::UNPACKED`) is of the process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

struct Counting;

thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ASKED.try_with(|a| a.set(a.get() + layout.size()));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ASKED.try_with(|a| a.set(a.get() + new_size));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// What `f` gives, the blocks that were unpacked for it, and the bytes that this thread asked for.
fn cost<T>(f: impl FnOnce() -> Result<T>) -> Result<(T, u64, usize)> {
    let unpacked = || tantivy::store::UNPACKED[0].load(Relaxed);
    let (blocks, asked) = (unpacked(), ASKED.get());
    let out = f()?;
    Ok((out, unpacked() - blocks, ASKED.get() - asked))
}

/// About `bytes` of words that no other text has.
fn own(bytes: usize, n: u64) -> String {
    let (mut s, mut x) = (String::with_capacity(bytes + 20), (n + 1).wrapping_mul(0x9E3779B97F4A7C15));
    while s.len() < bytes {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.push_str(&format!("{:x} ", x >> 24));
    }
    s
}

const T0: i64 = 1_700_000_000_000;
/// The turns of the chat, and the runs of the other trace.
const TURNS: u64 = 40;
const RUNS: u64 = 100;

fn text_of(s: &Span) -> usize {
    s.input.len() + s.output.len()
}

#[test]
fn reads_of_stored_text_have_a_bounded_cost() -> Result<()> {
    // A chat: every span sends all the messages before it again. With pieces its last span has an owner for each. And
    // 100 long texts of their own, about 10 in a block of 1 MiB.
    let chat = |i: u64| Span { input: (0..=i).map(|k| own(2_000, k)).collect(), output: own(300, 1_000 + i), ..Span::new("chat", format!("c{i:03}"), "k", T0 + i as i64) };
    let run = |i: u64| Span { input: format!("common {}", own(100_000, 2_000 + i)), ..Span::new(format!("run{i}"), "r", "k", T0 + 10_000 + i as i64) };
    let mut answers = Vec::new();
    for pieces in [false, true] {
        let dir = std::env::temp_dir().join(format!("magpie-read-cost-{pieces}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        testing::CUT_ALL.set(true);
        let st = Store::open(&dir, Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() })?;
        st.write((0..TURNS).map(chat).chain((0..RUNS).map(run)).collect::<Vec<_>>())?;
        st.commit()?;
        let what = format!("pieces {pieces}");

        // One span whose pieces are of more than 30 others: one block, each owner once, each place of the text once.
        let before = testing::owner_counts(&st);
        testing::OWNER_PLACES.set(0);
        let (last, blocks, _) = cost(|| st.get_span("chat", "c039"))?;
        let done: Vec<u64> = testing::owner_counts(&st).iter().zip(before).map(|(a, b)| a - b).collect();
        assert!(last.as_ref() == Some(&chat(39)), "{what}: another span");
        assert_eq!(blocks, 1, "{what}: the owners are in the block of the span");
        assert_eq!((done[2], done[2] > 30), (done[3], pieces), "{what}: each owner asked for is read once");
        assert_eq!(testing::OWNER_PLACES.get(), done[1], "{what}: a place for each piece of another span ({}), not for each owner again", done[1]);
        assert_eq!(done[1] > done[2], pieces, "{what}: an owner has more than one piece");
        let again = cost(|| st.get_span("chat", "c039"))?;
        assert_eq!((again.0 == last, again.1), (true, 0), "{what}: the store has its block still");

        // A trace: the texts of the answer, and little more. (Before F205: 3 to 4 times the texts, once the blocks are there.)
        cost(|| st.get_trace("chat"))?;
        let (trace, blocks, asked) = cost(|| st.get_trace("chat"))?;
        let texts: usize = trace.iter().map(text_of).sum();
        assert_eq!((trace.len(), trace.iter().enumerate().all(|(i, s)| *s == chat(i as u64)), blocks), (40, true, 0), "{what}");
        assert!(asked < texts + texts / 5, "{what}: get_trace asked for {asked} bytes, its texts have {texts}");

        // A page of the 50 newest results with previews: its rows are in more than 4 blocks of one segment. The next
        // time, and after a commit, no block is unpacked.
        let page = || st.search_query(&SearchQuery { filter: Filter { text: Some(Text::words("common")), ..Default::default() }, limit: 50, preview_chars: Some(100), ..Default::default() });
        let (first, blocks, _) = cost(page)?;
        assert_eq!((first.spans.len(), first.spans[0].input_preview.clone()), (50, Some(run(99).input.chars().take(100).collect())), "{what}");
        assert!((5..=12).contains(&blocks), "{what}: {blocks} blocks");
        let again = cost(page)?;
        assert_eq!((&again.0, again.1), (&first, 0), "{what}");
        st.write(vec![Span::new("late", "l", "k", T0 + 20_000)])?;
        st.commit()?;
        let later = cost(page)?;
        assert_eq!((&later.0, later.1), (&first, 0), "{what}: a commit takes no block of a segment that stays");

        // The light list of a trace, then one of its spans (the viewer): the block of the list is there for the span.
        cost(|| st.trace_spans(&TraceSpansQuery { trace_id: "chat".into(), limit: 200, cursor: None }))?;
        assert_eq!(cost(|| st.get_span("chat", "c010"))?.1, 0, "{what}");
        answers.push((trace, first));
        st.close()?;
        std::fs::remove_dir_all(&dir)?;
    }
    assert!(answers[0] == answers[1], "pieces on gives the answers of pieces off");
    Ok(())
}
