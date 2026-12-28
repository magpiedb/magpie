//! What many open stores of one process hold (ANU-72 step C; F173.5, D680): `magpie-server --tenants` has up to
//! `--max-open-tenants` (100) of them. With pieces each store remembers which texts it has seen and the pieces of its open
//! traces. A store that has little traffic must not cost more for that than its texts ask for, and one with no traffic
//! nothing.
//!
//! An allocator counts the bytes of the whole process (what the program asked for), so the tests of this file run one at a
//! time (`ONE`). One measures (`--ignored`): `TENANTS=100 SPANS=3000 TEXT=3000 cargo test --release -p magpiedb --test tenant_memory
//! -- --ignored --nocapture`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use magpiedb::*;

struct Counting;

/// The bytes that are allocated now.
static LIVE: AtomicUsize = AtomicUsize::new(0);
/// `LIVE` is of the process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            LIVE.fetch_add(layout.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }
}

#[global_allocator]
static A: Counting = Counting;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
    fn text(&mut self, bytes: usize) -> String {
        let mut t = String::new();
        while t.len() < bytes {
            t.push_str(&format!("word{} ", self.below(50_000)));
        }
        t
    }
}

/// The options of a tenant's store in `magpie-server`.
fn open(dir: &std::path::Path, pieces: bool) -> Store {
    let o = Options { pieces, durability: Durability::None, load_memory_bytes: Some(0), writer_heap_bytes: 32 << 20, max_queued_bytes: 32 << 20, ..Default::default() };
    Store::open(dir, o).unwrap()
}

/// What the stores hold: [all bytes of the process over the start, of them what they know of the texts they have seen,
/// the writer's accounts].
type Held = [usize; 3];

/// `tenants` stores, each with `spans` spans of 20 agents at once: every step has `text` new bytes, and it sends the chat of
/// its last 5 steps. After all writes: what they hold, then (a `minute` of 0: not) what they hold after a long quiet time.
fn run(pieces: bool, tenants: usize, spans: usize, text: usize, minute: u64) -> (Held, Option<Held>) {
    let root: PathBuf = std::env::temp_dir().join(format!("magpie-tenants-{pieces}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let start = LIVE.load(Relaxed);
    let stores: Vec<Store> = (0..tenants).map(|t| open(&root.join(t.to_string()), pieces)).collect();
    let held = || -> Held {
        let w = stores.iter().map(|s| testing::reload_accounts(s)[0]).sum();
        [LIVE.load(Relaxed) - start, stores.iter().map(testing::seen_bytes).sum(), w]
    };
    // (Each thread has its own tenants: the writes of one after the other would leave the machine idle.)
    std::thread::scope(|s| {
        for own in stores.chunks(tenants.div_ceil(4)).enumerate() {
            s.spawn(move || {
                for (i, st) in own.1.iter().enumerate() {
                    let mut r = Rng((own.0 * 1000 + i) as u64);
                    let mut chats = vec![Vec::<String>::new(); 20];
                    for k in (0..spans).step_by(20) {
                        let step: Vec<Span> = chats
                            .iter_mut()
                            .enumerate()
                            .map(|(a, chat)| {
                                chat.push(r.text(text));
                                let last = &chat[chat.len().saturating_sub(5)..];
                                Span { input: last.concat(), output: "ok".into(), ended_at: Some(k as i64 * 10 + 5), ..Span::new(format!("t{a}"), format!("s{}", k + a), "llm_call", k as i64 * 10) }
                            })
                            .collect();
                        st.write(step).unwrap();
                    }
                    st.commit().unwrap();
                }
            });
        }
    });
    // Merges and the index writers get quiet.
    let settle = || {
        let (mut last, mut since) = (LIVE.load(Relaxed), Instant::now());
        while since.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(50));
            let now = LIVE.load(Relaxed);
            if now.abs_diff(last) > 100 << 10 {
                (last, since) = (now, Instant::now());
            }
        }
    };
    settle();
    let busy = held();
    let quiet = (minute > 0).then(|| {
        testing::REST_MINUTE_MS.store(minute, Relaxed);
        for s in &stores {
            s.write(vec![Span::new("last", "one", "agent", 1)]).unwrap(); // the clock of the writer starts again
        }
        std::thread::sleep(Duration::from_millis(minute * 40));
        settle();
        testing::REST_MINUTE_MS.store(60_000, Relaxed);
        held()
    });
    drop(stores);
    let _ = std::fs::remove_dir_all(&root);
    (busy, quiet)
}

fn mb(b: usize) -> f64 {
    b as f64 / 1e6
}

/// 30 tenants with a little traffic: pieces take less than a quarter of a megabyte for each, and nothing once the tenants
/// are quiet.
#[test]
fn a_store_with_little_traffic_holds_little_for_pieces_and_a_quiet_one_nothing() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (tenants, spans, text) = (30, 200, 2_000);
    let (off, _) = run(false, tenants, spans, text, 0);
    let (on, quiet) = run(true, tenants, spans, text, 25);
    let quiet = quiet.unwrap();
    eprintln!("{tenants} tenants with {spans} spans: {:.1} MB without pieces, {:.1} MB with (texts seen {:.2}, accounts {:.2}); quiet: {:.1} MB (texts seen {:.2}, accounts {:.2})", mb(off[0]), mb(on[0]), mb(on[1]), mb(on[2]), mb(quiet[0]), mb(quiet[1]), mb(quiet[2]));
    assert!(on[1] > 0 && on[2] > 0, "the stores share texts: {on:?}");
    assert!((on[1] + on[2]) / tenants < 250_000, "{on:?}");
    assert_eq!(quiet[1..], [0, 0], "a quiet store holds no memory of texts and no tables");
    // One store with no pieces: the facts of its spans go too (about 450 bytes for each).
    let spans = 20_000;
    let (busy, quiet) = run(false, 1, spans, 10, 25);
    let (busy, quiet) = (busy[0], quiet.unwrap()[0]);
    eprintln!("one store with {spans} spans: {:.1} MB, quiet: {:.1} MB", mb(busy), mb(quiet));
    assert!(quiet + 300 * spans < busy, "a quiet store holds no facts of its spans: {busy} bytes, then {quiet}");
}

/// A store that is open and got no write yet. (It held 5.2 MB: 4.3 MB more in the empty queues of its two index writers.)
#[test]
fn an_open_store_with_no_write_holds_little() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let root: PathBuf = std::env::temp_dir().join(format!("magpie-tenants-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    drop(open(&root.join("first"), true)); // what the process makes once
    let start = LIVE.load(Relaxed);
    let stores: Vec<Store> = (0..8).map(|t| open(&root.join(t.to_string()), true)).collect();
    let each = (LIVE.load(Relaxed) - start) / stores.len();
    eprintln!("an open store with no write: {:.2} MB", mb(each));
    drop(stores);
    let _ = std::fs::remove_dir_all(&root);
    assert!(each < 3_000_000, "an open store with no write holds {each} bytes");
}

/// The measurement: what an operator of `--max-open-tenants` sees, pieces off and on.
#[test]
#[ignore = "a measurement: some minutes"]
fn measure() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (tenants, spans, text) = (env("TENANTS", 100), env("SPANS", 3_000), env("TEXT", 3_000));
    for pieces in [false, true] {
        let (busy, quiet) = run(pieces, tenants, spans, text, 100);
        let row = |h: Held| serde_json::json!({"process": h[0], "seen": h[1], "writer_accounts": h[2]});
        println!("{}", serde_json::json!({"pieces": pieces, "tenants": tenants, "spans": spans, "text": text, "busy": row(busy), "quiet": quiet.map(row)}));
    }
}
