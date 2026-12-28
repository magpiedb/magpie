//! The tests of the review of change 21 (`review/purge-leaves-review.md`), with Tantivy alone.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;

use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, WatchCallback, WatchHandle, WritePtr};
use tantivy::schema::{Schema, STORED, TEXT};
use tantivy::{doc, Index, IndexWriter, Term};

/// A folder whose `meta.json` cannot be saved while `fail` is set (a full disk).
#[derive(Clone, Debug)]
struct Failing(MmapDirectory, Arc<AtomicBool>);

impl Directory for Failing {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        self.0.get_file_handle(path)
    }
    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        self.0.delete(path)
    }
    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.0.exists(path)
    }
    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        self.0.open_write(path)
    }
    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        self.0.atomic_read(path)
    }
    fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        if self.1.load(SeqCst) && path == Path::new("meta.json") {
            return Err(io::Error::other("no room"));
        }
        self.0.atomic_write(path, data)
    }
    fn sync_directory(&self) -> io::Result<()> {
        self.0.sync_directory()
    }
    fn watch(&self, watch_callback: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.0.watch(watch_callback)
    }
    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.0.acquire_lock(lock)
    }
}

fn stems(folder: &Path) -> BTreeSet<String> {
    std::fs::read_dir(folder)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().split('.').next().map(String::from))
        .filter(|s| s.len() == 32)
        .collect()
}

fn listed(index: &Index) -> BTreeSet<String> {
    index.searchable_segment_ids().unwrap().iter().map(|id| id.uuid_string()).collect()
}

fn fill(index: &Index, segments: usize, docs: usize) -> IndexWriter {
    let text = index.schema().get_field("text").unwrap();
    let mut writer: IndexWriter = index.writer_with_num_threads(1, 30_000_000).unwrap();
    writer.set_merge_policy(Box::new(tantivy::indexer::NoMergePolicy));
    for s in 0..segments {
        for n in 0..docs {
            writer.add_document(doc!(text => format!("made-up s{s} n{n} {}", "word ".repeat(100)))).unwrap();
        }
        writer.commit().unwrap();
    }
    writer
}

fn index(root: &Path, fail: &Arc<AtomicBool>) -> Index {
    let mut schema = Schema::builder();
    schema.add_text_field("text", TEXT | STORED);
    Index::create(Failing(MmapDirectory::open(root).unwrap(), fail.clone()), schema.build(), tantivy::IndexSettings::default()).unwrap()
}

/// The end of a merge that cannot save `meta.json` now collects the garbage too. The file on the disk still names the
/// old segments: their files must stay, through that collection and every later one.
#[test]
fn a_merge_whose_save_fails_keeps_the_files_that_the_disk_names() {
    let (root, fail) = (tempfile::tempdir().unwrap(), Arc::new(AtomicBool::new(false)));
    let ix = index(root.path(), &fail);
    let writer = fill(&ix, 3, 200);
    let old = ix.searchable_segment_ids().unwrap();
    fail.store(true, SeqCst);
    assert!(writer.merge(&old).wait().is_err());
    for _ in 0..3 {
        writer.garbage_collect_files().wait().unwrap();
    }
    assert!(listed(&ix).is_subset(&stems(root.path())), "a file that meta.json names is gone");
    let read = |ix: &Index| ix.reader().unwrap().searcher().num_docs();
    assert_eq!(read(&ix), 600);
    // A process that ends here: the folder opens.
    assert_eq!(read(&Index::open_in_dir(root.path()).unwrap()), 600);
    // With room again the next commit names the new segment.
    fail.store(false, SeqCst);
    let mut writer = writer;
    let text = ix.schema().get_field("text").unwrap();
    writer.add_document(doc!(text => "one more")).unwrap();
    writer.commit().unwrap();
    assert_eq!(read(&ix), 601);
    assert_eq!(stems(root.path()), listed(&ix));
}

/// A merge also loses at a COMMIT: the commit deletes every document of one of its segments, and takes that segment out
/// of the list. No second merge is needed. `lost_merges` says so, and the end of the merge leaves no file.
#[test]
fn a_merge_that_loses_at_a_commit() {
    let mut seen = 0;
    for _ in 0..10 {
        let (root, fail) = (tempfile::tempdir().unwrap(), Arc::new(AtomicBool::new(false)));
        let ix = index(root.path(), &fail);
        let mut writer = fill(&ix, 3, 2_000);
        let text = ix.schema().get_field("text").unwrap();
        let merge = writer.merge(&ix.searchable_segment_ids().unwrap());
        writer.delete_term(Term::from_field_text(text, "s1"));
        writer.commit().unwrap();
        seen += usize::from(writer.lost_merges().wait().unwrap());
        let lost = merge.wait().is_err();
        assert!(!writer.lost_merges().wait().unwrap());
        assert_eq!(stems(root.path()), listed(&ix), "lost: {lost}");
        assert_eq!(ix.reader().unwrap().searcher().num_docs(), 4_000);
    }
    println!("LOST AT A COMMIT: {seen} of 10 seen by lost_merges");
    assert!(seen > 0);
}
