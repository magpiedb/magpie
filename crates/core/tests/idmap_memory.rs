//! What the builder of an id map asks of the allocator, against its budget (disk step I, part 1).
//!
//! An allocator of this file counts the bytes that the test thread holds: a count of the Rust allocations, not the
//! memory of the process (`docs/agent-storage.md`: the peak of a process holds what the allocator of macOS keeps).
//! The builder runs on one thread, so the count of the thread is the count of the builder. The file has an allocator
//! of its own, so it is a test file of its own.
//!
//! `MAGPIE_IDMAP_MEMORY_OUT=<file>` writes the measured peaks as JSON (`results/disk-i/build-memory.json`).

#[allow(dead_code)]
#[path = "../src/idmap_build.rs"]
mod idmap_build;
#[allow(dead_code)]
#[path = "../src/idmap_format.rs"]
mod idmap_format;
mod idmap_support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Write;

use tantivy::HasLen;

use idmap_build::{build_from_fast, Builder, DEFAULT_BUDGET, MIN_BUDGET};
use idmap_format::{IdMap, Mem, MODE_DUPLICATE, MODE_UNIQUE};
use idmap_support::{fields_of, Scratch};

thread_local! {
    /// Of this thread: the bytes it holds now, the most it held since `PEAK` was set, the largest block it asked for.
    static HELD: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
}

fn took(bytes: usize) {
    // `try_with`: a thread that ends still frees and asks.
    let _ = HELD.try_with(|held| {
        held.set(held.get() + bytes as isize);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(held.get())));
    });
    let _ = LARGEST.try_with(|largest| largest.set(largest.get().max(bytes)));
}

fn gave(bytes: usize) {
    let _ = HELD.try_with(|held| held.set(held.get() - bytes as isize));
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        took(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        took(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        gave(l.size());
        unsafe { System.dealloc(p, l) }
    }
    /// A block that grows can be copied: for that moment the thread holds the old block and the new one.
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        took(new);
        gave(l.size());
        unsafe { System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// Runs `f` and gives the most bytes that the thread held above what it held at the start, and the largest block.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    let start = HELD.with(Cell::get);
    PEAK.with(|peak| peak.set(start));
    LARGEST.with(|largest| largest.set(0));
    let out = f();
    ((out), (PEAK.with(Cell::get) - start) as usize, LARGEST.with(Cell::get))
}

/// An output that counts and keeps nothing: the bytes of the file are the caller's, not the builder's.
struct Count(u64);

impl Write for Count {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The pairs of a field, made as they are pushed (nothing is kept): `ids` ids over `max_doc` documents.
#[derive(Clone, Copy)]
enum Shape {
    /// Document `d` has the id `(d * 7919) % max_doc`: every id once.
    Unique,
    /// Document `d` has the id `d % ids`: lists of `max_doc / ids` documents.
    Lists { ids: u64 },
    /// One id on every document (a trace as long as the segment), and every 1,000th document has a second id.
    OneLongList,
}

struct Case {
    name: &'static str,
    budget: usize,
    max_doc: u32,
    fields: &'static [Shape],
}

const CASES: &[Case] = &[
    Case { name: "least budget, 1 M pairs in lists of 20", budget: MIN_BUDGET, max_doc: 1_000_000, fields: &[Shape::Lists { ids: 50_000 }] },
    Case { name: "least budget, one list of 3 M documents", budget: MIN_BUDGET, max_doc: 3_000_000, fields: &[Shape::OneLongList] },
    Case { name: "least budget, 16 small fields", budget: MIN_BUDGET, max_doc: 2_000, fields: &[Shape::Lists { ids: 300 }; 16] },
    Case { name: "1 MiB, 2 M ids of one document each", budget: 1 << 20, max_doc: 2_000_000, fields: &[Shape::Unique] },
    Case { name: "8 MiB, two fields of 400,000 pairs, all in memory", budget: 8 << 20, max_doc: 400_000, fields: &[Shape::Lists { ids: 30_000 }, Shape::Unique] },
    Case { name: "8 MiB, two fields of 3 M pairs", budget: 8 << 20, max_doc: 3_000_000, fields: &[Shape::Lists { ids: 200_000 }, Shape::Unique] },
    Case { name: "default budget (64 MiB), two fields of 12 M pairs", budget: DEFAULT_BUDGET, max_doc: 12_000_000, fields: &[Shape::Lists { ids: 700_000 }, Shape::Unique] },
];

fn run(case: &Case, scratch: &Scratch) -> (idmap_build::Summary, u64) {
    let mut builder = Builder::new(case.max_doc, &scratch.options(case.budget)).unwrap();
    for (field_id, shape) in case.fields.iter().enumerate() {
        let n = u64::from(case.max_doc);
        let (ids, pairs) = match shape {
            Shape::Unique => (n, n),
            Shape::Lists { ids } => (*ids, n),
            Shape::OneLongList => (n / 1000 + 1, n + n.div_ceil(1000)),
        };
        let mut sorter = builder.field(field_id as u32, ids, [field_id as u8; 32], pairs).unwrap();
        for doc in 0..case.max_doc {
            match shape {
                Shape::Unique => sorter.push(u64::from(doc) * 7919 % n, doc).unwrap(),
                Shape::Lists { ids } => sorter.push(u64::from(doc) % ids, doc).unwrap(),
                Shape::OneLongList => {
                    sorter.push(0, doc).unwrap();
                    if doc % 1000 == 0 {
                        sorter.push(1 + u64::from(doc) / 1000, doc).unwrap();
                    }
                }
            }
        }
        sorter.finish().unwrap();
    }
    let mut out = Count(0);
    let summary = builder.write(&mut out).unwrap();
    (summary, out.0)
}

#[test]
fn the_builder_stays_under_its_budget() {
    let scratch = Scratch::new("memory");
    let mut rows = Vec::new();
    for case in CASES {
        let ((summary, written), peak, largest) = peak_of(|| run(case, &scratch));
        assert_eq!(written, summary.file_length, "{}", case.name);
        let pairs: u64 = summary.fields.iter().map(|d| d.entry_count).sum();
        println!(
            "{}: budget {} bytes, {pairs} pairs, peak {peak} bytes ({:.1}% of the budget), largest block {largest}, {} scratch files, {} bytes of them at most, map {} bytes",
            case.name,
            case.budget,
            100.0 * peak as f64 / case.budget as f64,
            summary.spill_files,
            summary.spill_peak_bytes,
            summary.file_length
        );
        assert!(peak <= case.budget, "{}: the builder held {peak} bytes with a budget of {}", case.name, case.budget);
        // The pairs alone are more than the budget in every case but the one that says "all in memory".
        let in_memory = case.name.contains("all in memory");
        assert_eq!(summary.spill_files == 0, in_memory, "{}: {} scratch files", case.name, summary.spill_files);
        assert!(in_memory || pairs * 8 > case.budget as u64 || case.fields.len() == 16, "{}: the case does not fill its budget", case.name);
        for (d, shape) in summary.fields.iter().zip(case.fields) {
            assert_eq!(d.mode, if matches!(shape, Shape::Unique) { MODE_UNIQUE } else { MODE_DUPLICATE }, "{}", case.name);
        }
        rows.push(serde_json::json!({
            "case": case.name, "budget_bytes": case.budget, "pairs": pairs, "fields": case.fields.len(),
            "peak_bytes": peak, "largest_block_bytes": largest, "scratch_files": summary.spill_files,
            "scratch_peak_bytes": summary.spill_peak_bytes, "map_bytes": summary.file_length,
        }));
    }

    // Through the column file of a real segment: the builder and what the open column itself asks for.
    let through = through_a_segment(&scratch);
    if let Ok(out) = std::env::var("MAGPIE_IDMAP_MEMORY_OUT") {
        let result = serde_json::json!({
            "what": "bytes that the thread of the builder held above its start, counted by an allocator of the test (crates/core/tests/idmap_memory.rs); not the memory of the process",
            "builder_alone": rows, "through_a_segment": through,
        });
        std::fs::write(out, format!("{}\n", serde_json::to_string_pretty(&result).unwrap())).unwrap();
    }
}

/// A segment of 600,000 documents on disk (mapped files), and `build_from_fast` on it with two budgets. The count
/// holds the builder AND what Tantivy asks for when it opens the two columns (the index of each dictionary, the
/// blocks it reads). The map must be the same with both budgets.
fn through_a_segment(scratch: &Scratch) -> serde_json::Value {
    use tantivy::schema::{IndexRecordOption, Schema, TextFieldIndexing, TextOptions};
    let raw = TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic);
    let exact = TextOptions::default().set_indexing_options(raw).set_fast("raw");
    let mut b = Schema::builder();
    let trace = b.add_text_field("trace_id", exact.clone());
    let span = b.add_text_field("span_id", exact);
    let dir = scratch.path().join("index");
    std::fs::create_dir(&dir).unwrap();
    let docs = 600_000u32;
    // The index is made on another thread: its allocations are not the builder's.
    let made = dir.clone();
    std::thread::spawn(move || {
        let index = tantivy::Index::create_in_dir(&made, b.build()).unwrap();
        let mut writer: tantivy::IndexWriter = index.writer_with_num_threads(1, 400_000_000).unwrap();
        for i in 0..docs {
            let mut doc = tantivy::TantivyDocument::default();
            doc.add_text(trace, format!("{:032x}", u128::from(i / 12) * 0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835));
            doc.add_text(span, format!("{:016x}", u64::from(i).wrapping_mul(0x9e37_79b9_7f4a_7c15)));
            writer.add_document(doc).unwrap();
        }
        writer.commit().unwrap();
        writer.wait_merging_threads().unwrap();
    })
    .join()
    .unwrap();
    let index = tantivy::Index::open_in_dir(&dir).unwrap();
    let segments = index.searchable_segments().unwrap();
    assert_eq!(segments.len(), 1, "one segment");
    let reader = tantivy::SegmentReader::open(&segments[0]).unwrap();
    assert_eq!(reader.max_doc(), docs);
    let fields = fields_of(&index.schema(), &["trace_id", "span_id"]);
    let fields: Vec<(u32, &str)> = fields.iter().map(|(id, name)| (*id, name.as_str())).collect();
    let mut rows = Vec::new();
    let mut maps = Vec::new();
    for budget in [DEFAULT_BUDGET, 1 << 20] {
        let fast = reader.open_read(tantivy::index::SegmentComponent::FastFields).unwrap();
        let column_file = fast.len();
        let mut out = Vec::with_capacity(8 << 20); // the caller's, made before the count starts
        let (summary, peak, largest) = peak_of(|| build_from_fast(fast, docs, &fields, &scratch.options(budget), &mut out).unwrap());
        assert!(out.capacity() == 8 << 20, "the output did not grow inside the count");
        println!("through a segment of {docs} documents: budget {budget}, peak {peak} bytes, largest block {largest}, {} scratch files, map {} bytes, column file {column_file} bytes", summary.spill_files, out.len());
        // 1.2 M pairs are 9.6 MB: in memory with the default budget, in scratch files with 1 MiB.
        assert_eq!(summary.spill_files > 0, budget == 1 << 20);
        // The open columns ask for memory of their own. Measured on 2026-12-04: see `results/disk-i/build-memory.json`.
        assert!(peak <= budget.min(12 << 20) + (4 << 20), "budget {budget}: {peak} bytes held with the two columns open");
        IdMap::open(Mem(&out)).unwrap().verify().unwrap();
        rows.push(serde_json::json!({
            "budget_bytes": budget, "documents": docs, "pairs": 2 * u64::from(docs), "peak_bytes": peak, "largest_block_bytes": largest,
            "scratch_files": summary.spill_files, "map_bytes": out.len(), "column_file_bytes": column_file,
        }));
        maps.push(out);
    }
    assert!(maps[0] == maps[1], "the two budgets give the same map");
    serde_json::json!(rows)
}
