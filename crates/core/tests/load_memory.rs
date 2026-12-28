//! The memory limit of a bulk load is real (`Options::load_memory_bytes`, bulk.rs, ANU-131): everything that the
//! process has allocated at one time stays under it, whatever the spans are made of.
//!
//! An allocator counts the bytes of the whole process, so this file has one test only. It counts what the program asked
//! for. The memory that the system gives the process is some more (the allocator's own loss: measured on AWS, F156),
//! and mapped files are not in it. `LOAD_MEMORY_MB=4096` runs it with another limit; it prints the peaks.
//! `LOAD_MEMORY_PART=2/3` runs every third load, from the second one: three machines run all of them (ci.yml).

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use magpiedb::testing::{self, bulk_counts};
use magpiedb::*;
use tantivy::postings::COUNTS;

struct Counting;

/// The bytes that are allocated now, and the most at one time since `PEAK` was set.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn up(n: usize) {
    PEAK.fetch_max(LIVE.fetch_add(n, Relaxed) + n, Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            up(layout.size());
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            // The old block and the new one can both be there while the bytes move.
            up(new_size);
            LIVE.fetch_sub(layout.size(), Relaxed);
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

const MB: usize = 1 << 20;

/// `LOAD_MEMORY_PART=<part>/<parts>`: the loads are dealt out in turn, so the parts together run each load once.
/// Without it: every load.
struct Part {
    part: usize,
    parts: usize,
    next: usize,
}

impl Part {
    fn from_env() -> Part {
        let (part, parts) = match std::env::var("LOAD_MEMORY_PART") {
            Err(_) => (1, 1),
            Ok(v) => v.split_once('/').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).unwrap_or_else(|| panic!("LOAD_MEMORY_PART={v}: not <part>/<parts>")),
        };
        assert!(1 <= part && part <= parts, "LOAD_MEMORY_PART: no part {part} of {parts}");
        Part { part, parts, next: 0 }
    }

    /// Is the next load of this part? Asked once for each load, in the same order in every part.
    fn has(&mut self, load: &str) -> bool {
        let here = self.next % self.parts == self.part - 1;
        println!("load {}: {load}{}", self.next + 1, if here { "" } else { ": in another part" });
        self.next += 1;
        here
    }
}

/// `bytes` of words: of a vocabulary of this many, or (0) each of them new.
fn text(bytes: usize, next: &mut u64, vocabulary: u64) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes + 16);
    while s.len() < bytes {
        *next = next.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let n = *next >> 33;
        let _ = if vocabulary == 0 { write!(s, "{n:x} ") } else { write!(s, "word{} ", n % vocabulary) };
    }
    s
}

/// The spans of a load: `input` bytes of text each, and this many attributes.
struct Kind {
    name: &'static str,
    input: usize,
    vocabulary: u64,
    /// A trace is a chat of 10 steps: the input of each holds the one before it, and the last one is this long.
    chat: bool,
    attributes: usize,
    /// The spans of a write, and all of them.
    batch: usize,
    spans: usize,
    /// Threads that write at the same time: enough of them that the writes wait for the store, not the store for them.
    callers: usize,
    /// The worker of every third group, the first one too, stands still for this long before it starts.
    stands_still_ms: u64,
}

fn batch(k: &Kind, from: usize, next: &mut u64) -> Vec<Span> {
    // The text of the last step of a chat: made once for its trace.
    let (mut chat, mut chat_of) = (String::new(), usize::MAX);
    (from..from + k.batch)
        .map(|i| {
            let mut s = Span::new(format!("trace-{:08}", i / 10), format!("span-{i:09}"), "tool_call", 1_760_000_000_000 + i as i64 * 10);
            s.input = match k.chat {
                false => text(k.input, next, k.vocabulary),
                true => {
                    if chat_of != i / 10 {
                        (chat, chat_of) = (text(k.input, &mut (i as u64 / 10 + 1), k.vocabulary), i / 10);
                    }
                    // With room for the whole text, as every step had when each made it: the callers hold the same bytes.
                    let mut step = String::with_capacity(chat.capacity());
                    step.push_str(&chat[..k.input * (i % 10 + 1) / 10]);
                    step
                }
            };
            (s.name, s.ended_at) = (format!("step {}", i % 10), Some(s.started_at + 5));
            if k.attributes > 0 {
                s.attributes = Some((0..k.attributes).map(|a| (format!("key{a}"), serde_json::json!({"n": i + a, "s": format!("value {}", i % 97)}))).collect::<serde_json::Map<_, _>>().into());
            }
            s
        })
        .collect()
}

fn write_all(st: &Store, k: &Kind, replace: bool) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..k.callers {
            s.spawn(|| loop {
                let from = next.fetch_add(k.batch, Relaxed);
                if from >= k.spans {
                    break;
                }
                let spans = batch(k, from, &mut (from as u64 + 1));
                if replace { st.upsert(spans) } else { st.write(spans) }.unwrap();
            });
        }
    });
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().to_string_lossy().to_string();
        if e.file_type().unwrap().is_dir() {
            copy(&e.path(), &to.join(&name));
        } else if !name.ends_with(".lock") && !name.ends_with(".tmp") {
            std::fs::copy(e.path(), to.join(&name)).unwrap();
        }
    }
}

/// The most bytes at one time while `f` runs, over what was there before it.
fn peak_of(f: impl FnOnce()) -> usize {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    f();
    PEAK.load(Relaxed) - before
}

/// With pieces too (`Options::pieces`, D644): there the limit holds the writer's account W, the cut texts, and the
/// documents that the writer thread makes of them, which are copies.
#[test]
#[ignore = "minutes of 4 CPUs, over 1.2 GB of memory and several GB of stores; CI runs it. After a change of a load: cargo test --release -p magpiedb --test load_memory -- --include-ignored --nocapture"]
fn a_load_stays_in_its_memory() {
    // `copy` leaves the lock files out, and the decoy of the generation layout has some: the layout without a decoy.
    if testing::GEN_LAYOUT.get() == 1 {
        testing::GEN_LAYOUT.set(2);
    }
    let mut part = Part::from_env();
    for pieces in [false, true] {
        println!("pieces: {pieces}");
        loads(pieces, &mut part);
    }
}

fn loads(pieces: bool, part: &mut Part) {
    let memory = std::env::var("LOAD_MEMORY_MB").map_or(1536, |v| v.parse().unwrap()) * MB;
    let cores = std::thread::available_parallelism().unwrap().get();
    if cores < 4 {
        return eprintln!("SKIPPED: {cores} CPUs make no bulk load");
    }
    let dir = std::env::temp_dir().join(format!("magpie-load-memory-{}", std::process::id()));
    let opts = || Options { durability: Durability::None, commit_interval: None, load_memory_bytes: Some(memory), pieces, ..Default::default() };
    let kinds = [
        Kind { name: "long texts", input: 60_000, vocabulary: 50_000, chat: false, attributes: 2, batch: 60, spans: 48_000, callers: 6, stands_still_ms: 0 },
        Kind { name: "long texts, and a worker that stands still", input: 60_000, vocabulary: 50_000, chat: false, attributes: 2, batch: 60, spans: 24_000, callers: 6, stands_still_ms: 4_000 },
        Kind { name: "texts larger than a group", input: 120_000_000, vocabulary: 50_000, chat: false, attributes: 0, batch: 1, spans: 16, callers: 2, stands_still_ms: 0 },
        Kind { name: "every word is new", input: 2_000, vocabulary: 0, chat: false, attributes: 0, batch: 1000, spans: 60_000, callers: 4, stands_still_ms: 0 },
        Kind { name: "small spans with many attributes", input: 60, vocabulary: 50_000, chat: false, attributes: 12, batch: 1000, spans: 900_000, callers: 4, stands_still_ms: 0 },
        Kind { name: "every step of a chat holds the one before", input: 100_000, vocabulary: 50_000, chat: true, attributes: 2, batch: 60, spans: 48_000, callers: 6, stands_still_ms: 0 },
        Kind { name: "chats of one word", input: 100_000, vocabulary: 1, chat: true, attributes: 0, batch: 60, spans: 48_000, callers: 6, stands_still_ms: 0 },
        Kind { name: "one write larger than a group", input: 30_000, vocabulary: 50_000, chat: false, attributes: 0, batch: 5_000, spans: 20_000, callers: 1, stands_still_ms: 0 },
    ];
    let mut over = Vec::new();
    for k in kinds {
        if !part.has(k.name) {
            continue;
        }
        let _ = std::fs::remove_dir_all(&dir);
        let (mut counts, mut pointers) = ([0; 6], 0);
        let took = std::time::Instant::now();
        let peak = peak_of(|| {
            testing::BULK_SLOW_MS.set(k.stands_still_ms);
            // With pieces: every long text is cut (the most memory), and the chats as the product cuts them (`src/seen.rs`).
            testing::CUT_ALL.set(pieces && !k.chat);
            let st = Store::open(&dir, opts()).unwrap();
            testing::BULK_SLOW_MS.set(0);
            write_all(&st, &k, false);
            st.commit().unwrap();
            assert_eq!(st.span_count() as usize, k.spans);
            (counts, pointers) = (bulk_counts(&st), testing::piece_counts(&st)[1] as usize);
            st.close().unwrap();
        });
        // What the callers hold themselves: the spans of one write each (made, and then in the hands of the store).
        let mine = k.callers * k.batch * (k.input + k.attributes * 250 + 1000);
        println!("{}: peak {} MB of {} MB, {} MB of them can be of the callers; {counts:?} in {:.1} s", k.name, peak / MB, memory / MB, mine / MB, took.elapsed().as_secs_f64());
        assert!(counts[0] >= 2 && counts[4] >= 1, "{}: no bulk load: {counts:?}", k.name);
        let links = COUNTS.linked_docs.swap(0, Relaxed) as usize;
        // (With pieces the steps of a chat are pointers: the index gets their own words only.)
        assert!(pieces || if k.chat { links > k.spans / 2 } else { links == 0 }, "{}: {links} texts that start with an earlier one", k.name);
        assert!(!pieces || !k.chat || pointers > k.spans / 2, "{}: {pointers} texts with a pointer", k.name);
        if peak > memory + mine {
            over.push((k.name, peak / MB));
        }
    }

    testing::CUT_ALL.set(pieces);
    // The open after a hard stop applies the write log again: the same limit, one record of the log after the other
    // (`wal::Replay`).
    let stopped = dir.with_extension("stopped");
    if part.has("the replay of a log") {
        let _ = std::fs::remove_dir_all(&dir);
        let st = Store::open(&dir, Options { durability: Durability::Os, ..opts() }).unwrap();
        let k = Kind { name: "the replay of a log", input: 4_000, vocabulary: 50_000, chat: false, attributes: 4, batch: 500, spans: memory * 2 / 7 / 5_000, callers: 1, stands_still_ms: 0 };
        write_all(&st, &k, false);
        let _ = std::fs::remove_dir_all(&stopped);
        copy(&dir, &stopped);
        drop(st);
        let spans = k.spans.div_ceil(k.batch) * k.batch;
        let mut counts = [0; 6];
        let peak = peak_of(|| {
            let st = Store::open(&stopped, opts()).unwrap();
            assert_eq!(st.span_count() as usize, spans);
            counts = bulk_counts(&st);
            st.close().unwrap();
        });
        println!("{}: peak {} MB of {} MB; {counts:?}", k.name, peak / MB, memory / MB);
        assert!(counts[0] >= 2, "{}: no bulk load: {counts:?}", k.name);
        if peak > memory {
            over.push((k.name, peak / MB));
        }
    }

    // The same with small spans and with the longest log that a load leaves: the hard stop comes when the store is about
    // to commit by itself, with full queues. A span in memory is much more than its text then, and the allocator of the
    // system adds about a fifth to so many small pieces (2,773 MiB for 2,270 MB counted, F155): a fifth stays free.
    // On 4 CPUs too: fewer workers have larger groups, and a load commits where a group ends (GitHub's machines have 4:
    // 1,336 MB there, and 1,218 with 8 and more).
    for few in [true, false] {
        if few && cores == 4 {
            continue; // the machine itself
        }
        if !part.has("the replay of the longest log") {
            continue;
        }
        testing::BULK_CORES.set(if few { 4 } else { 0 });
        let k = Kind { name: if few { "the replay of the longest log, 4 CPUs" } else { "the replay of the longest log" }, input: 1_100, vocabulary: 50_000, chat: false, attributes: 2, batch: 1000, spans: 2_000_000, callers: 1, stands_still_ms: 0 };
        let until_its_commit = |stop: usize| -> usize {
            for d in [&dir, &stopped] {
                let _ = std::fs::remove_dir_all(d);
            }
            let st = Store::open(&dir, Options { durability: Durability::Os, ..opts() }).unwrap();
            let mut n = 0;
            while n < stop && st.span_count() == 0 {
                st.write(batch(&k, n, &mut (n as u64 + 1))).unwrap();
                n += k.batch;
            }
            match n == stop {
                true => copy(&dir, &stopped),
                false => return st.span_count() as usize, // what the first commit holds
            }
            assert_eq!(st.span_count(), 0, "a commit came: the log is not the longest one");
            n
        };
        let first = until_its_commit(k.spans);
        assert!(first < k.spans, "the load never committed by itself");
        let spans = until_its_commit(first - k.batch);
        let mut counts = [0; 6];
        let peak = peak_of(|| {
            let st = Store::open(&stopped, opts()).unwrap();
            assert_eq!(st.span_count() as usize, spans);
            counts = bulk_counts(&st);
            st.close().unwrap();
        });
        println!("{}: {spans} spans, peak {} MB of {} MB; {counts:?}", k.name, peak / MB, memory / MB);
        assert!(counts[0] >= 2, "{}: no bulk load: {counts:?}", k.name);
        if peak > memory / 5 * 4 {
            over.push((k.name, peak / MB));
        }
    }

    testing::BULK_CORES.set(0);

    // A second load of the same spans into the full store: every span replaces a stored one. Each of these deletes waits
    // in the index until the next commit (one_span.rs).
    if part.has("every span replaces a stored one") {
        let _ = std::fs::remove_dir_all(&dir);
        let k = Kind { name: "every span replaces a stored one", input: 300, vocabulary: 50_000, chat: false, attributes: 2, batch: 1000, spans: 800_000, callers: 4, stands_still_ms: 0 };
        let st = Store::open(&dir, opts()).unwrap();
        write_all(&st, &k, false);
        st.close().unwrap();
        let mut counts = [0; 6];
        let took = std::time::Instant::now();
        let peak = peak_of(|| {
            let st = Store::open(&dir, opts()).unwrap();
            write_all(&st, &k, true);
            st.commit().unwrap();
            assert_eq!(st.span_count() as usize, k.spans);
            counts = bulk_counts(&st);
            st.close().unwrap();
        });
        let mine = k.callers * k.batch * (k.input + k.attributes * 250 + 1000);
        println!("{}: peak {} MB of {} MB, {} MB of them can be of the callers; {counts:?} in {:.1} s", k.name, peak / MB, memory / MB, mine / MB, took.elapsed().as_secs_f64());
        assert!(counts[0] >= 2, "{}: no bulk load: {counts:?}", k.name);
        if peak > memory + mine {
            over.push((k.name, peak / MB));
        }
    }
    for d in [&dir, &stopped] {
        let _ = std::fs::remove_dir_all(d); // a part may have made only one of the two
    }
    assert!(over.is_empty(), "pieces {pieces}: over the limit of {} MB: {over:?}", memory / MB);
}
