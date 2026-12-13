//! The check of every file at the start and at the end of an upgrade in place needs no memory for a file, whatever
//! its size (ANU-118, gate M): an upgrade that needs a larger machine than the store would not run where the store is.
//!
//! An allocator counts the bytes of the whole process, so this file has one test only.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use magpiedb::testing;
use magpiedb::*;
use tantivy::{Directory, HasLen};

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
            up(new_size);
            LIVE.fetch_sub(layout.size(), Relaxed);
        }
        p
    }
}

#[global_allocator]
static A: Counting = Counting;

const MB: usize = 1 << 20;

/// A store whose files `.pos` and `.idx` are large, with one damaged file: the upgrade reads every file to its end, names
/// the damaged one and stops. So the peak of the call is the peak of the check.
#[test]
fn the_check_of_the_files_reads_no_file_whole() -> Result<()> {
    // In the generation layout with a decoy the decoy is an old copy, and an upgrade refuses the store (`tests/upgrade.rs`).
    if testing::GEN_LAYOUT.get() == 1 {
        testing::GEN_LAYOUT.set(2);
    }
    let dir: PathBuf = std::env::temp_dir().join(format!("magpie-upgrade-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let opts = Options { commit_interval: None, durability: Durability::None, load_memory_bytes: Some(0), ..Options::default() };
    let st = Store::open(&dir, opts.clone())?;
    let mut n = 1u64;
    for i in 0..800 {
        let mut s = Span::new(&format!("t{i}"), "s", "llm_call", 1_000 + i);
        for _ in 0..50_000 {
            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            s.input += &format!("word{} ", (n >> 33) % 50_000);
        }
        st.write(vec![s])?;
    }
    st.commit()?;
    st.close()?;
    // The largest packed file as a reader sees it, and the largest file of stored texts, with one changed byte.
    let live = testing::live(&dir);
    let index = magpiedb::internals::open_index(&dir)?;
    let (mut largest, mut texts) = (0, (0, PathBuf::new()));
    for file in std::fs::read_dir(&live)?.map(|e| e.unwrap().path()) {
        let bytes = std::fs::metadata(&file)?.len();
        match file.extension().and_then(|x| x.to_str()) {
            Some("pos" | "idx") => largest = largest.max(index.directory().open_read(file.file_name().unwrap().as_ref()).map_err(tantivy::TantivyError::from)?.len()),
            Some("store") if bytes > texts.0 => texts = (bytes, file),
            _ => {}
        }
    }
    drop(index);
    assert!(largest > 16 * MB, "the largest packed file has {largest} bytes: the test proves nothing");
    let mut bytes = std::fs::read(&texts.1)?;
    let at = bytes.len() / 2;
    bytes[at] ^= 0x55;
    std::fs::write(&texts.1, &bytes)?;
    drop(bytes);

    testing::UPGRADE_WORKERS.store(4, Relaxed);
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let e = magpiedb::upgrade::rebuild_same(&dir, &opts).unwrap_err().to_string();
    let peak = PEAK.load(Relaxed) - before;
    println!("the largest packed file: {} MB; the most memory of the check with 4 threads: {:.1} MB", largest / MB, peak as f64 / MB as f64);
    assert!(e.contains("the checksum of") && e.contains("Nothing was changed"), "{e}");
    assert!(peak < 12 * MB, "the check took {} MB", peak / MB);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}
