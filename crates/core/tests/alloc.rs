//! Gate 4b (ANU-72, D191; docs/DESIGN-PIECES.md "Gate 4b" point 5 and point 9, T15): what the fast search
//! allocates, by a counting allocator. A recipe is stored as packed runs (`first << 8 | count - 1`, up to 256 pieces
//! a value), and the search must never expand it into one number for each piece: two recipes with the same count of
//! values must cost the same memory, whatever their length in pieces.
//!
//! The allocator counts the bytes of the whole process (every thread), so this file has one test only.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::testing::{HandPiece, HandText};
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

/// The bytes allocated while `f` runs (the sum of every allocation, not the most alive at once: a buffer made
/// after a larger one was given back does not raise a peak).
fn allocated_by(f: impl FnOnce()) -> usize {
    let start = TOTAL.load(Relaxed);
    f();
    TOTAL.load(Relaxed) - start
}

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-alloc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn sp(trace: &str, id: &str, at: i64, input: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.ended_at) = (input.to_string(), Some(at + 1));
    s
}

/// An owner of `n` pieces of two words each (numbers 1 to `n`), and a span that points to the pieces `to` of it, in
/// order: laid out by hand in a store with pieces off.
fn store(tag: &str, n: u64, to: &[u64]) -> Result<(Store, std::path::PathBuf)> {
    let d = dir(tag);
    let st = Store::open(&d, Options { pieces: false, commit_interval: None, durability: Durability::None, ..Default::default() })?;
    let piece = |i: u64| format!("a{i} b{i} ");
    let owner: String = (1..=n).map(piece).collect();
    let pointer: String = to.iter().map(|i| piece(*i)).collect();
    let layouts = [
        ("owner", HandText { first: 1, pieces: (1..=n).map(|i| HandPiece::Own(piece(i).len())).collect() }),
        ("pointer", HandText { first: n + 1, pieces: to.iter().map(|i| HandPiece::Pointer(*i, piece(*i).len())).collect() }),
    ];
    testing::BY_HAND.with_borrow_mut(|m| {
        for (id, l) in &layouts {
            m.entry(("t".to_string(), id.to_string())).or_default().push_back([Some(l.clone()), None]);
        }
    });
    st.write(vec![sp("t", "owner", 1_000, &owner), sp("t", "pointer", 1_100, &pointer)])?;
    st.commit()?;
    Ok((st, d))
}

/// T15, the part of gate 4: the recipe of the span that points to 16,384 pieces is 64 values of 256 pieces, and the
/// recipe of the other is 64 values of one piece. B reads the recipe of each span that points to a piece of a match
/// (a phrase over pieces 1 to 5): the memory of the search must not grow with the pieces of a value. (On the code of
/// gate 4 B expanded the recipe: 128 KiB more for the long one.)
#[test]
fn the_temporaries_are_reserved() -> Result<()> {
    let n = 16_384u64;
    let long: Vec<u64> = (1..=n).collect();
    let short: Vec<u64> = (0..64).map(|i| 1 + i * 256).collect();
    let mut peaks = Vec::new(); // the bytes allocated by a search, for each store
    let mut direct = Vec::new(); // the same with the direct path
    for (tag, to, want) in [("long", &long, 2), ("short", &short, 1)] {
        let (st, d) = store(tag, n, to)?;
        let rows = testing::pieces_of(&st)?;
        let p = rows.iter().find(|r| r.span_id == "pointer").expect("the span");
        assert!(p.texts[0].has_recipe, "{tag}: a text with a pointer");
        // 10 positions over pieces 1 to 5: no stitch search (C is for 9 or fewer), so B reads the recipes.
        let f = Filter { text: Some(Text::phrase("a1 b1 a2 b2 a3 b3 a4 b4 a5 b5")), ..Default::default() };
        assert_eq!(st.count(&f)?, want, "{tag}: the owner, and the pointer when it names pieces 1 to 5");
        // Warm: the parts of the reader state are made by the first query.
        let mut best = usize::MAX;
        for _ in 0..3 {
            best = best.min(allocated_by(|| assert_eq!(st.count(&f).unwrap(), want)));
        }
        eprintln!("{tag}: {best} bytes allocated by a search, fast counts {:?}", testing::fast_counts(&st));
        peaks.push(best);
        // The direct path of gate 4b (a trace id next to the phrase, policy Direct): `holds` walks the runs.
        testing::narrow(&st, testing::Narrow::Direct);
        // A phrase inside piece 1, which both pointers name: the same work in both stores but the runs they read.
        let g = Filter { trace_id: Some("t".into()), text: Some(Text::phrase("a1 b1")), ..Default::default() };
        let before = testing::fast_counts(&st);
        assert_eq!(st.count(&g)?, 2, "{tag}: the direct path");
        let mut best = usize::MAX;
        for _ in 0..3 {
            best = best.min(allocated_by(|| assert_eq!(st.count(&g).unwrap(), 2)));
        }
        let n: Vec<u64> = testing::fast_counts(&st).iter().zip(before).map(|(a, b)| a - b).collect();
        assert!(n[15] > 0 && n[22] > 0, "{tag}: the direct path answered and holds tested the pointer: {n:?}");
        eprintln!("{tag}: {best} bytes allocated by the direct path");
        direct.push(best);
        st.close()?;
        std::fs::remove_dir_all(d)?;
    }
    assert!(peaks[0] < peaks[1] + 32 * 1024, "a search with the long recipe allocated {} bytes more than with the short one: it was expanded ({peaks:?})", peaks[0] - peaks[1]);
    assert!(direct[0] < direct[1] + 32 * 1024, "the direct path with the long recipe allocated {} bytes more than with the short one: it was expanded ({direct:?})", direct[0].saturating_sub(direct[1]));
    Ok(())
}
