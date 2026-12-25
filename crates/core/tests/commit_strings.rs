//! A commit reads each string of a column once, whatever the number of stored spans that have it.
//!
//! An allocator counts the bytes of the whole process, so this file has one test only.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use magpiedb::*;

struct Counting;

/// Every byte allocated (a growth by `realloc` counts its new bytes).
static TOTAL: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        TOTAL.fetch_add(layout.size(), Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        TOTAL.fetch_add(new_size.saturating_sub(layout.size()), Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static A: Counting = Counting;

const TRACES: usize = 1_000;

fn span(trace: usize, i: usize) -> Span {
    let mut s = Span::new(format!("trace-{trace:06}"), format!("span-{trace:06}-{i:03}"), ["tool_call", "model_generation"][i % 2], 1_760_000_000_000 + (trace * 100 + i) as i64);
    (s.name, s.model) = (format!("step {}", i % 10), Some("model-a".into()));
    (s.user_id, s.session_id) = (Some(format!("user-{}", trace % 7)), Some(format!("session-{trace:06}")));
    (s.service, s.environment, s.tags) = (Some("api".into()), Some("prod".into()), vec!["a".into(), "b".into()]);
    s
}

/// The bytes that a commit allocates, which puts one more span on each of the stored traces of `stored` spans. The
/// store was opened again, so the facts of the stored spans come from the index and not from the cache of the writer.
fn commit_after(stored: usize) -> Result<usize> {
    let d = std::env::temp_dir().join(format!("magpie-commit-strings-{stored}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let opts = || Options { durability: Durability::None, commit_interval: None, ..Default::default() };
    let st = Store::open(&d, opts())?;
    st.write((0..TRACES).flat_map(|t| (0..stored).map(move |i| span(t, i))).collect::<Vec<_>>())?;
    st.close()?;
    let st = Store::open(&d, opts())?;
    st.write((0..TRACES).map(|t| span(t, stored)).collect::<Vec<_>>())?;
    let before = TOTAL.load(Relaxed);
    st.commit()?;
    let bytes = TOTAL.load(Relaxed) - before;
    // What the commit read back is right: the sums, the first trace and the user of a session.
    let s = st.get_session("session-000123")?.expect("a session of one trace").session;
    assert_eq!((s.span_count, s.first_trace_id.as_str(), s.last_trace_id.as_str(), s.user_id.as_deref()), (stored as u64 + 1, "trace-000123", "trace-000123", Some("user-4")));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(bytes)
}

/// A look-up of one string unpacks a block of the dictionary of its column (4 KB and a zstd context). A commit did
/// one for each string of each stored span of the traces it touched, and three for each session: 10 look-ups a span.
#[test]
fn a_commit_reads_each_string_once() -> Result<()> {
    let (few, many) = (commit_after(2)?, commit_after(22)?);
    let a_span = (many.saturating_sub(few)) / (20 * TRACES);
    println!("bytes allocated by the commit: {few} with 2 stored spans a trace, {many} with 22: {a_span} for each stored span more");
    assert!(a_span < 6_000, "a commit allocates {a_span} bytes for each stored span of the traces it touches: it looks its strings up one by one");
    Ok(())
}
