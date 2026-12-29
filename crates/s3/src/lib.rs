//! A Magpie store on S3 (docs/S3.md, Linear ANU-67): the library that `magpie-server --s3` uses.
//!
//! - `writer`: a writer keeps its store on local disk and copies each commit to the bucket (`prepare`, then
//!   `Prepared::open`). It starts from the bucket when its folder is empty, holds the store with a lease, stops
//!   when another writer takes the store ("fenced"), and deletes old objects.
//! - `row`, `sink`, `start`, `wal`, `lifecycle`: with `Ack::Bucket` a write returns only when it is in the bucket: the log
//!   in the bucket, how a write gets into it, and how a start reads it.
//! - `reader`: a read-only store that reads the bucket by range through a block cache on local disk (`Reader`).
//! - `sync`: makes a folder that holds an older state of the store equal to a manifest, and downloads only what is
//!   missing (`sync()`). The start of a writer uses it, and `copy`.
//! - `copy`: a reader that fills a full copy of the store on local disk and then answers from it (`Reader::keep_copy`).
//!
//! Layout under `s3://<bucket>/<prefix>/`:
//!
//! ```text
//! seg/<writer id>/<file>            a segment file of the span index; seg/<writer id>/traces/<file> for the
//!                                   traces index. Written once, never changed. Each writer writes only under
//!                                   its own id, so no writer can overwrite an object of another one.
//!                                   seg/<writer id>/packs/<file>: a pack (`packs`, the test format only).
//! manifest/<20 digits>.json         one commit point (`Manifest`). Never changed. The highest number is current.
//!                                   Made with `If-None-Match: *`: only one writer can make a number.
//! cluster/wal/<20 digits>.log       only with `Ack::Bucket`: the log (`row.rs`). Numbered objects, made with
//!                                   `If-None-Match: *`, never changed.
//! probe/<writer id>                 for a moment at a writer's start: the check that a second create is refused.
//! ```
//!
//! With `Ack::Disk` (the default) the write log is not in the bucket: a writer that loses its disk loses the writes after
//! its last manifest.
//!
//! An error of the S3 service is cut down to its safe parts where it enters this crate (`redact`): no text of
//! this crate holds a request URL, an answer body or a credential id. Every request is counted where it leaves
//! the process (`wire`).

mod copy;
mod lifecycle;
mod packs;
#[cfg(test)]
mod packs_tests;
mod reader;
pub mod redact;
pub mod row;
pub mod sink;
mod start;
pub mod sync;
#[doc(hidden)] // for `magpie-server`, not an API
pub mod trouble;
pub mod wal;
pub mod wire;
mod writer;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::TryStreamExt;
use magpiedb::CommitPoint;
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::path::Path as Key;
use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions};
use serde::{Deserialize, Serialize};

pub use copy::{CopyOptions, CopyStatus};
pub use reader::{Reader, ReaderOptions, CACHE_NOTE};
pub use redact::S3Failure;
pub use sync::{sync, LocalWrites, Progress, SyncError, SyncOptions, Synced};
pub use wire::Wire;
pub use writer::{log_of_the_bucket, prepare, refuse_a_newer_epoch, restore, Ack, BeforeClaim, InBucket, NeedsUpgrade, NotInBucket, Prepared, Status, Uploader, WriterOptions};

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const MANIFEST_FORMAT: &str = "magpie-s3-1";

/// The format of a manifest while the bucket's log is in use (`Ack::Bucket`): the same fields, and one more thing to know:
/// answered writes after this manifest can be in the log (`row.rs`). A build before the log refuses this format, as a
/// writer and as a reader, before it changes anything: a writer that does not know the log would go on without them.
pub const LOG_FORMAT: &str = "magpie-s3-2";

/// The longest prefix, in bytes. A key of S3 holds at most 1,024 bytes (AWS, "Naming Amazon S3 objects"), and the
/// part that Magpie adds to the prefix is at most 102 bytes: `/seg/<32>/traces/<32>.<20 digits>.del`. The rest is
/// room for file names of a later version.
pub const MAX_PREFIX_BYTES: usize = 800;

/// A bug planted for the tests (`crates/server/tests/s3-planted.sh`): on only in a build with the feature
/// `planted-bugs` and the variable `MAGPIE_S3_PLANT=<bug>`. In a normal build this is `false` at compile time.
#[cfg(feature = "planted-bugs")]
pub(crate) fn plant(bug: &str) -> bool {
    static PLANTED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PLANTED.get_or_init(|| std::env::var("MAGPIE_S3_PLANT").unwrap_or_default()) == bug
}

#[cfg(not(feature = "planted-bugs"))]
pub(crate) fn plant(_bug: &str) -> bool {
    false
}

/// Hooks for the tests of `crates/server/tests/s3.rs`. Not an API: nothing outside this repo may use them.
#[doc(hidden)]
pub mod testing {
    use std::sync::Mutex;

    /// While a test holds `Some` here, `restore` notes each of its steps in order (the test of its flush order).
    pub static STEPS: Mutex<Option<Vec<&'static str>>> = Mutex::new(None);
    /// Run once by `prepare`, right before it makes its claim: a test makes that number first, so that `prepare`
    /// goes into a second round.
    #[allow(clippy::type_complexity)]
    pub static BEFORE_CLAIM: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);

    /// While this is above 0, each step of a download counts it down, and at 0 the process ends at once: the kill
    /// points of the tests, in a child process.
    pub static STOP_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

    /// The exit code of such an end.
    pub const STOPPED: i32 = 86;
    /// Each step is a line on stdout: for the parent of such a child.
    pub static SAY_STEPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub(crate) fn step(s: &'static str) {
        use std::sync::atomic::Ordering::Relaxed;
        if SAY_STEPS.load(Relaxed) {
            println!("{s}");
        }
        if STOP_AT.load(Relaxed) > 0 && STOP_AT.fetch_sub(1, Relaxed) == 1 {
            // No destructor runs: what a program leaves that was stopped by the system.
            std::process::exit(STOPPED);
        }
        if let Some(v) = STEPS.lock().unwrap().as_mut() {
            v.push(s);
        }
    }

    /// Every request that any `Bucket` of this process sent so far (`wire::Wire::json`).
    pub fn requests_of_this_process() -> serde_json::Value {
        crate::wire::process().json()
    }

    /// An object that somebody else deletes (a lifecycle rule, a person).
    pub fn delete(b: &crate::Bucket, under_prefix: &str) -> crate::Res<()> {
        b.delete(&[under_prefix.to_string()])
    }

    /// The bytes of an object. None: it is not there.
    pub fn read(b: &crate::Bucket, under_prefix: &str) -> crate::Res<Option<Vec<u8>>> {
        use object_store::ObjectStoreExt;
        match b.small(async { b.s3().get(&b.key(under_prefix)).await?.bytes().await }) {
            Ok(bytes) => Ok(Some(bytes.to_vec())),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(crate::redact::s3("GET seg", &e).into()),
        }
    }

    /// Deletes every object under the prefix of `b`: the cleanup of a test run on a bucket that was there
    /// before. Returns how many objects it deleted. Refuses a `Bucket` with no prefix, before any request:
    /// "everything under the prefix" would be every object of the bucket (a test run with `S3_TEST_PREFIX=/`
    /// once deleted the objects of someone else that way, F88).
    pub fn delete_all_under(b: &crate::Bucket) -> crate::Res<usize> {
        if b.has_no_prefix() {
            return Err(format!("{}: this bucket has no prefix: a cleanup of everything under it would delete every object of the bucket. Refused.", b.url).into());
        }
        let keys: Vec<String> = b.list("")?.into_iter().map(|o| o.key).collect();
        b.delete(&keys)?;
        Ok(keys.len())
    }

    /// A bucket in memory that refuses what a test names: the unit tests of the writer, with no service.
    #[cfg(test)]
    pub(crate) use faulty::{Fault, Faulty};

    #[cfg(test)]
    mod faulty {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use futures::stream::BoxStream;
        use futures::StreamExt;
        use object_store::memory::InMemory;
        use object_store::path::Path;
        use object_store::*;

        type Refuse = Box<dyn Fn(&str) -> bool + Send>;

        /// What one create of a log object gets instead of its answer.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub enum Fault {
            /// The service made the object, and answers with an error.
            DoneThenError,
            /// The service made the object, and no answer comes.
            DoneThenLost,
            /// The service made the object, and says "taken" (the client sent the create a second time by itself).
            DoneThenTaken,
            /// Nothing was made, and the answer is an error.
            NotDone,
            /// Nothing was made, and the service says "conflict".
            Conflict,
            /// An error, and the create lands this many milliseconds later.
            Late(u64),
        }

        pub struct Faulty {
            pub inner: Arc<InMemory>,
            /// One entry for each create of a log object that comes; None: no fault.
            pub creates: Mutex<std::collections::VecDeque<Option<Fault>>>,
            /// The answer of the next list: one that is older than the bucket.
            pub old_list: Mutex<Option<Vec<ObjectMeta>>>,
            refuse: Mutex<Refuse>,
            /// Every PUT: the key, and did the service take it.
            puts: Mutex<Vec<(String, bool)>>,
            /// Every GET of a range: the key and the range.
            gets: Mutex<Vec<(String, std::ops::Range<u64>)>>,
            lists: AtomicUsize,
            /// A PUT of a key with this ending takes 200 ms, and a PUT that is refused waits until one of them has begun
            /// (at the most 2 s).
            pub slow: Mutex<Option<&'static str>>,
            pub slow_begun: AtomicBool,
            /// While this is on, such a PUT does not end.
            pub held: AtomicBool,
        }

        impl std::fmt::Debug for Faulty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Faulty")
            }
        }

        impl std::fmt::Display for Faulty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Faulty")
            }
        }

        fn refused(status: u16) -> Error {
            Error::Generic { store: "S3", source: format!("status code: {status} <Code>AccessDenied</Code>").into() }
        }

        impl Faulty {
            pub fn bucket() -> (Arc<Faulty>, Arc<crate::Bucket>) {
                let s3 = Arc::new(Faulty { inner: Arc::new(InMemory::new()), creates: Mutex::default(), old_list: Mutex::default(), refuse: Mutex::new(Box::new(|_| false)), puts: Mutex::default(), gets: Mutex::default(), lists: AtomicUsize::new(0), slow: Mutex::default(), slow_begun: AtomicBool::new(false), held: AtomicBool::new(false) });
                let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
                let bucket = crate::Bucket { s3: s3.clone(), aws: None, root: Path::default(), prefix_len: 0, url: "s3://in-memory".into(), rt: Some(rt), wire: Arc::default(), asks_the_machine: false };
                (s3, Arc::new(bucket))
            }

            /// From now on every PUT whose key `f` names fails, and every list whose `list <folder>` it names.
            pub fn refuse(&self, f: impl Fn(&str) -> bool + Send + 'static) {
                *self.refuse.lock().unwrap() = Box::new(f);
            }

            pub fn take_puts(&self) -> Vec<(String, bool)> {
                std::mem::take(&mut self.puts.lock().unwrap())
            }

            pub fn take_gets(&self) -> Vec<(String, std::ops::Range<u64>)> {
                std::mem::take(&mut self.gets.lock().unwrap())
            }

            pub fn lists(&self) -> usize {
                self.lists.load(Relaxed)
            }

            pub fn bytes(&self, key: &str) -> Option<Vec<u8>> {
                futures::executor::block_on(async { Some(self.inner.get(&Path::from(key)).await.ok()?.bytes().await.ok()?.to_vec()) })
            }
        }

        #[async_trait::async_trait]
        impl ObjectStore for Faulty {
            async fn put_opts(&self, key: &Path, body: PutPayload, opts: PutOptions) -> Result<PutResult> {
                let slow = *self.slow.lock().unwrap();
                if slow.is_some_and(|end| key.as_ref().ends_with(end)) {
                    self.slow_begun.store(true, Relaxed);
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    while self.held.load(Relaxed) {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                }
                let no = (self.refuse.lock().unwrap())(key.as_ref());
                // Not for ever: a renewal beside an upload stops the files while it waits for its manifest, so on a busy
                // machine the slow PUT may not have begun and cannot begin (a test hung there for 25 minutes). The
                // client of the product gives such a request up after 2 s.
                let since = std::time::Instant::now();
                while no && slow.is_some() && !self.slow_begun.load(Relaxed) && since.elapsed() < Duration::from_secs(2) {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                let fault = if key.as_ref().starts_with(crate::row::FOLDER) { self.creates.lock().unwrap().pop_front().flatten() } else { None };
                let taken = |why: &str| Error::AlreadyExists { path: key.to_string(), source: why.into() };
                let res = match fault {
                    _ if no => Err(refused(503)),
                    None => self.inner.put_opts(key, body, opts).await,
                    Some(Fault::NotDone) => Err(refused(500)),
                    Some(Fault::Conflict) => Err(taken("status code: 409")),
                    Some(Fault::Late(ms)) => {
                        let (s3, key) = (self.inner.clone(), key.clone());
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                            let _ = s3.put_opts(&key, body, opts).await;
                        });
                        Err(refused(500))
                    }
                    Some(done) => self.inner.put_opts(key, body, opts).await.and(Err(match done {
                        Fault::DoneThenTaken => taken("status code: 412"),
                        Fault::DoneThenLost => Error::Generic { store: "S3", source: Box::new(client::HttpError::new(client::HttpErrorKind::Timeout, std::io::Error::from(std::io::ErrorKind::TimedOut))) },
                        _ => refused(500),
                    })),
                };
                self.puts.lock().unwrap().push((key.to_string(), res.is_ok()));
                res
            }

            async fn put_multipart_opts(&self, key: &Path, opts: PutMultipartOptions) -> Result<Box<dyn MultipartUpload>> {
                self.inner.put_multipart_opts(key, opts).await
            }

            async fn get_opts(&self, key: &Path, opts: GetOptions) -> Result<GetResult> {
                if let Some(GetRange::Bounded(r)) = &opts.range {
                    self.gets.lock().unwrap().push((key.to_string(), r.clone()));
                }
                self.inner.get_opts(key, opts).await
            }

            fn delete_stream(&self, keys: BoxStream<'static, Result<Path>>) -> BoxStream<'static, Result<Path>> {
                self.inner.delete_stream(keys)
            }

            fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, Result<ObjectMeta>> {
                self.lists.fetch_add(1, Relaxed);
                if let Some(old) = self.old_list.lock().unwrap().take() {
                    return futures::stream::iter(old.into_iter().map(Ok)).boxed();
                }
                if (self.refuse.lock().unwrap())(&format!("list {}", prefix.map_or("", |p| p.as_ref()))) {
                    return futures::stream::once(async { Err(refused(403)) }).boxed();
                }
                self.inner.list(prefix)
            }

            async fn list_with_delimiter(&self, prefix: Option<&Path>) -> Result<ListResult> {
                self.inner.list_with_delimiter(prefix).await
            }

            async fn copy_opts(&self, from: &Path, to: &Path, opts: CopyOptions) -> Result<()> {
                self.inner.copy_opts(from, to, opts).await
            }
        }
    }

    pub(crate) fn before_claim() {
        let f = BEFORE_CLAIM.lock().unwrap().take();
        if let Some(f) = f {
            f();
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Where a file of a commit is in the bucket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileAt {
    /// The object key under the prefix: `seg/<writer id>/<file>`.
    pub key: String,
    pub size: u64,
    /// A pack: how many bytes at its end an open reads (`packs::end_of`), so that a reader gets them with one request.
    /// None: every other file. Left out then, so a manifest with no pack has the bytes it had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
}

/// One commit point in the bucket: both `meta.json` at one commit, and where each file they name is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    /// The number in the object name. Only goes up.
    pub n: u64,
    /// Goes up by one each time a writer takes the store.
    pub writer_epoch: u64,
    /// The writer that made this manifest: a random id, new at each start of a writer.
    pub writer_id: String,
    /// The writer's clock when it made the manifest (ms). For people; the lease uses the bucket's time.
    pub made_at_ms: i64,
    /// The lease of the writer: a new writer waits until the newest manifest is this old (ms).
    pub lease_ms: u64,
    /// The last write-log record of the commit.
    pub wal_seq: u64,
    /// Tantivy's `meta.json` of the span index and of the traces index, as written.
    pub spans_meta: String,
    pub traces_meta: String,
    /// Every file the two `meta.json` name (`traces/...` for the second index).
    pub files: BTreeMap<String, FileAt>,
    /// The cleanup grace time of the writer (ms): it deletes an object only this long after the store stopped
    /// needing it. A reader must load a newer manifest at least every half of it. 0: a manifest of a build
    /// before this field (the time is not known).
    #[serde(default)]
    pub gc_grace_ms: u64,
    /// The name of the store: a random id of its first manifest, the same in every later one. A number alone does not
    /// say that a folder and a bucket hold the same store (a prefix that was emptied and filled again starts at 1). A
    /// build before this field drops it, and the next writer of a build with it gives a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_id: Option<String>,
}

impl Manifest {
    /// The bucket has a log that can hold answered writes after this manifest (`LOG_FORMAT`).
    pub fn log_in_use(&self) -> bool {
        self.format == LOG_FORMAT
    }

    pub fn point(&self) -> CommitPoint {
        CommitPoint { wal_seq: self.wal_seq, spans_meta: self.spans_meta.clone().into_bytes(), traces_meta: self.traces_meta.clone().into_bytes() }
    }

    /// The door on a manifest (docs/DESIGN-UPGRADE.md A3), for a reader: both `meta.json` must hold this build's
    /// compatibility number. Asked before a manifest is shown.
    pub fn check(&self, url: &str) -> Res<()> {
        let n = self.number(url)?;
        if n != magpiedb::internals::SCHEMA_VERSION {
            return Err(format!(
                "{url}: manifest {} has format version {n}: the writer of this bucket is an older release of Magpie, or its store is not upgraded yet. This build reads format version {} only. Upgrade the writer first; when its new files are in the bucket, start this reader again. Until then a reader of the older release goes on.",
                self.n,
                magpiedb::internals::SCHEMA_VERSION
            )
            .into());
        }
        Ok(())
    }

    /// The door on a manifest for a writer and a download (docs/DESIGN-UPGRADE.md B9): the compatibility number of its
    /// store, which is this build's, or an older one that this build upgrades in place. Every other number is refused,
    /// and so are two `meta.json` of two numbers.
    pub fn number(&self, url: &str) -> Res<u32> {
        let of = |meta: &str, which: &str| magpiedb::internals::commit_number(meta.as_bytes(), &format!("{url}: manifest {}, {which}", self.n));
        let (spans, traces) = (of(&self.spans_meta, "the span index")?, of(&self.traces_meta, "the traces index")?);
        if spans != traces {
            return Err(format!("{url}: manifest {}: its span index has format version {spans} and its traces index {traces}: not a store of one build", self.n).into());
        }
        Ok(spans)
    }

    /// True: `other` is the same publication as this one, made again: the same writer and epoch, the same
    /// commit (write number, both `meta.json`) and the same files at the same keys. The number is not compared
    /// (the caller asks for one number), and not `made_at_ms`: a manifest that is sent a second time has a new
    /// time and is still the same publication. A writer that finds its number taken by its OWN id must ask this
    /// before it takes the upload for done (S01): the id alone only says who made the manifest, not what is in it.
    ///
    /// Nor the format: it says only if the log is in use, and a manifest whose format is not the one that the writer wants
    /// gets the next one at once (`Up::run`). (Compared, a renewal with the new format would not be known as a renewal.)
    pub fn same_publication(&self, other: &Manifest) -> bool {
        self.writer_epoch == other.writer_epoch
            && self.writer_id == other.writer_id
            && self.lease_ms == other.lease_ms
            && self.gc_grace_ms == other.gc_grace_ms
            && self.store_id == other.store_id
            && self.wal_seq == other.wal_seq
            && self.spans_meta == other.spans_meta
            && self.traces_meta == other.traces_meta
            && self.files == other.files
    }

    /// Bytes of the files and of the two `meta.json`.
    pub fn bytes(&self) -> u64 {
        self.files.values().map(|f| f.size).sum::<u64>() + (self.spans_meta.len() + self.traces_meta.len()) as u64
    }
}

/// Is this the name of a segment file of a store, as a manifest has it: 32 hex digits, a dot and an ending, for the traces
/// index with `traces/` before it, or the name of a pack (`packs::is_name`)? No other name can be in a manifest of Magpie. A name is a path in the folder of a
/// download, so `../x` or `/etc/x` would write outside it for everybody who can write into the bucket.
pub(crate) fn file_of_a_store(name: &str) -> bool {
    if packs::is_name(name) {
        return true;
    }
    let name = name.strip_prefix("traces/").unwrap_or(name).as_bytes();
    let whole = name.len() > 33
        && name[32] == b'.'
        && name[..32].iter().all(u8::is_ascii_hexdigit)
        && name[33..].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'.');
    whole || plant("manifest-any-name")
}

/// An object in a listing: its key under the prefix, when the bucket got it (ms, the bucket's clock), its size.
#[derive(Clone, Debug)]
pub struct Listed {
    pub key: String,
    pub modified_ms: i64,
    pub size: u64,
}

impl Listed {
    /// None: not a manifest.
    fn manifest_number(&self) -> Option<u64> {
        self.key.strip_prefix("manifest/")?.strip_suffix(".json")?.parse().ok()
    }
}

/// A bucket and a prefix: one store. Calls block the calling thread; do not call them from async code (use
/// `spawn_blocking`). It has its own small runtime for the requests.
pub struct Bucket {
    s3: Arc<dyn ObjectStore>,
    /// The same client, for what `ObjectStore` does not have (`lifecycle.rs`). None: a bucket in memory.
    aws: Option<Arc<AmazonS3>>,
    /// The prefix as an object key: exactly the text of the URL. Empty: the store is at the top of the bucket.
    root: Key,
    /// The length of the prefix as it is in the URL (for a planted bug only).
    prefix_len: usize,
    /// `s3://<bucket>/<prefix>`, as a writer's note and a reader's cache dir remember it.
    pub url: String,
    rt: Option<tokio::runtime::Runtime>,
    wire: Arc<Wire>,
    /// The environment has no credentials: `object_store` then asks the machine for its role.
    asks_the_machine: bool,
}

impl Drop for Bucket {
    fn drop(&mut self) {
        // A runtime must not be dropped inside another runtime (the server's): let it end in the background.
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

impl std::fmt::Debug for Bucket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bucket({})", self.url)
    }
}

/// The prefix of a store as an object key. The key is EXACTLY the text of the prefix (S02): `team%prod` is the
/// key prefix `team%prod`, and an IAM policy or a lifecycle rule for that name fits. (`object_store` writes some
/// characters of a key in another way when a key is made from plain text, `%` as `%25` and every letter that is
/// not ASCII: a store under such a prefix was then written under another name, and its manifests could not be
/// seen again.) What `object_store` cannot hold as a key is refused here, with the reason, before any request:
/// an empty part (`a//b`), a part `.` or `..`, a control character. And a prefix above `MAX_PREFIX_BYTES`.
fn root_of(url: &str, prefix: &str) -> Res<Key> {
    if prefix.is_empty() {
        return Ok(Key::default());
    }
    let bad = |why: &str| -> Box<dyn std::error::Error + Send + Sync> { format!("{url:?}: the prefix {why}").into() };
    if prefix.len() > MAX_PREFIX_BYTES {
        return Err(bad(&format!("has {} bytes; at most {MAX_PREFIX_BYTES} (a key of S3 holds 1,024 bytes, and the store's own part of a key needs the rest)", prefix.len())));
    }
    for part in prefix.split('/') {
        if part.is_empty() {
            return Err(bad("has an empty part (two slashes in a row): this build cannot name such a key"));
        }
        if part == "." || part == ".." {
            return Err(bad("has a part that is only `.` or `..`: this build cannot name such a key"));
        }
        if part.chars().any(|c| c.is_control()) {
            return Err(bad("has a control character"));
        }
    }
    if plant("escaped-prefix") {
        return Ok(Key::from(prefix)); // the bug of S02: `%` becomes `%25`, and `list` cuts by the length of the text
    }
    let key = Key::parse(prefix).map_err(|_| bad("cannot be used as a key"))?;
    // The proof that nothing was written in another way.
    if key.as_ref() != prefix {
        return Err(bad("cannot be used as a key as it is"));
    }
    Ok(key)
}

/// What is wrong with the AWS variables, by the fixed texts of `object_store`'s builder (`aws/builder.rs`,
/// `config.rs`). A fixed text of this crate: never a value of a variable.
fn config_fault(text: &str) -> &'static str {
    if text.contains("Missing SecretAccessKey") {
        "AWS_ACCESS_KEY_ID is set and AWS_SECRET_ACCESS_KEY is not"
    } else if text.contains("Missing AccessKeyId") {
        "AWS_SECRET_ACCESS_KEY is set and AWS_ACCESS_KEY_ID is not"
    } else if text.contains("as boolean") {
        "a variable that must be true or false holds another value (AWS_ALLOW_HTTP, AWS_VIRTUAL_HOSTED_STYLE_REQUEST, AWS_UNSIGNED_PAYLOAD, AWS_SKIP_SIGNATURE, AWS_S3_EXPRESS, AWS_IMDSV1_FALLBACK, AWS_SSE_BUCKET_KEY_ENABLED)"
    } else if text.contains("as Duration") || text.contains("as usize") || text.contains("as u32") {
        "a variable that must be a time or a number holds another value (AWS_TIMEOUT, AWS_CONNECT_TIMEOUT and the like)"
    } else if text.contains("ncryption") {
        "the encryption variables do not fit (AWS_SERVER_SIDE_ENCRYPTION, AWS_SSE_KMS_KEY_ID, AWS_SSE_CUSTOMER_KEY_BASE64)"
    } else if text.contains("url") || text.contains("Url") || text.contains("URL") {
        "an endpoint is no URL (--s3-endpoint, AWS_ENDPOINT_URL, AWS_ENDPOINT_URL_S3)"
    } else {
        "one of the AWS_ variables has a value that cannot be used"
    }
}

/// True: the environment names credentials in one of the ways that `object_store` reads before it asks the
/// machine (keys, a web identity, the two container forms). `set`: is this variable set and not empty?
fn credentials_in(set: impl Fn(&str) -> bool) -> bool {
    (set("AWS_ACCESS_KEY_ID") && set("AWS_SECRET_ACCESS_KEY"))
        || (set("AWS_WEB_IDENTITY_TOKEN_FILE") && set("AWS_ROLE_ARN"))
        || set("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI")
        || set("AWS_CONTAINER_CREDENTIALS_FULL_URI")
}

/// Directory buckets (S3 Express One Zone) are refused (S14): they have their own endpoints, sign in with
/// sessions and list in another way, and no test of Magpie ran on one. Every directory bucket has a name of the
/// form `<name>--<zone id>--x-s3` (AWS, "Directory bucket naming rules"); `AWS_S3_EXPRESS` turns the mode of
/// `object_store` for them on.
fn not_a_directory_bucket(url: &str, bucket: &str, s3_express: Option<&str>) -> Res<()> {
    let on = s3_express.is_some_and(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "false" | "no" | "off"));
    if bucket.ends_with("--x-s3") || on {
        return Err(format!("{url:?}: a directory bucket (S3 Express One Zone{}) is not supported. Use a general purpose bucket.", if on { ", AWS_S3_EXPRESS is set" } else { "" }).into());
    }
    Ok(())
}

impl Bucket {
    /// `url`: `s3://<bucket>/<prefix>`. Keys and region come from the usual AWS environment variables
    /// (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION`, ...). `endpoint`: another S3 service (MinIO),
    /// for example `http://127.0.0.1:9000`; without it, `AWS_ENDPOINT_URL` if set, or else AWS.
    pub fn open(url: &str, endpoint: Option<&str>) -> Res<Arc<Bucket>> {
        let rest = url.strip_prefix("s3://").ok_or_else(|| format!("{url:?}: must be s3://<bucket>/<prefix>"))?;
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        let prefix = prefix.trim_matches('/');
        if bucket.is_empty() {
            return Err(format!("{url:?}: must be s3://<bucket>/<prefix>").into());
        }
        let root = root_of(url, prefix)?;
        not_a_directory_bucket(url, bucket, std::env::var("AWS_S3_EXPRESS").ok().as_deref())?;
        let wire = Arc::new(Wire::default());
        let mut b = AmazonS3Builder::from_env().with_bucket_name(bucket).with_http_connector(wire::Connector(wire.clone()));
        if let Some(e) = endpoint {
            b = b.with_endpoint(e).with_allow_http(e.starts_with("http://"));
        }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).thread_name("magpie-s3").enable_all().build()?;
        let url = if prefix.is_empty() { format!("s3://{bucket}") } else { format!("s3://{bucket}/{prefix}") };
        // An error of the builder can hold a value of a variable: only a fixed text of this crate is shown.
        let s3 = b.build().map_err(|e| format!("the S3 client could not be made from the AWS variables of the environment: {}", config_fault(&e.to_string())))?;
        let asks_the_machine = !credentials_in(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()));
        let s3 = Arc::new(s3);
        Ok(Arc::new(Bucket { s3: s3.clone(), aws: Some(s3), root, prefix_len: prefix.len(), url, rt: Some(rt), wire, asks_the_machine }))
    }

    /// A list is the first request of every start. With no credentials in the environment, `object_store` first
    /// asks the machine for its role (the instance metadata service), and a failure there looks like a failure
    /// of the list ("could not connect"). Say so: it is the most likely mistake of a first run.
    fn with_hint(&self, f: S3Failure) -> Box<dyn std::error::Error + Send + Sync> {
        if self.asks_the_machine && f.status.is_none() {
            return format!("{f}. The environment has no credentials (AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, or the variables of a role), so the role of this machine was asked for first: the request may have failed there. Set the two variables, or run where a role sets its own.").into();
        }
        Box::new(f)
    }

    /// Runs a request of `s3()` to its end on the calling thread.
    pub fn block<T>(&self, f: impl Future<Output = T>) -> T {
        self.rt.as_ref().expect("runtime").block_on(f)
    }

    /// Runs a small request that `object_store` tries again by itself (`wire::small`).
    fn small<T>(&self, request: impl Future<Output = T>) -> T {
        self.block(wire::small(0, request))
    }

    /// Runs a small request that `object_store` does NOT send again after a lost answer (a PUT with a condition, a
    /// delete): sent again here while the answer is not clear (`S3Failure::unclear`), at most once for each wait of
    /// `wire::WAITS`. Only for a request that may be done twice, and of which a first try may still land after a later
    /// one. `bytes`: of its body (`wire::again`).
    fn until_clear<T, F: Future<Output = object_store::Result<T>>>(&self, what: &'static str, bytes: u64, send: impl Fn() -> F) -> Result<T, S3Failure> {
        let mut tries = 0;
        loop {
            match self.block(wire::again(tries, bytes, send())).map_err(|e| redact::s3(what, &e)) {
                Err(f) if f.unclear && tries + 1 < wire::WAITS.len() => tries += 1,
                res => return res,
            }
        }
    }

    /// Makes an object, only if the bucket has none with that key (`If-None-Match: *`). False: it has one. That can be
    /// the object of THIS call: the answer to a try was lost, and the next try met what it had made. So after a
    /// `false` the object is read. A try that lands later still never replaces an object.
    fn create(&self, what: &'static str, key: &Key, body: object_store::PutPayload) -> Result<bool, S3Failure> {
        let mode = || if plant("no-if-none-match") && what == "PUT manifest" { PutMode::Overwrite } else { PutMode::Create };
        let bytes = if what == "PUT log" { body.content_length() as u64 } else { 0 }; // a manifest is a small request
        let made = self.until_clear(what, bytes, || async {
            match self.s3.put_opts(key, body.clone(), PutOptions { mode: mode(), ..Default::default() }).await {
                Ok(_) => Ok(true),
                Err(e) if matches!(e, object_store::Error::AlreadyExists { .. }) && !redact::s3(what, &e).unclear => Ok(false),
                Err(e) => Err(e),
            }
        });
        match made {
            Err(f) if f.status == Some(409) => Ok(false), // to the end: a service that says so for an object it has
            made => made,
        }
    }

    /// The full object key of a key under the prefix. The prefix is taken as it is; the parts under it are the
    /// names that Magpie makes (digits, letters, dots), which no key writes in another way.
    pub fn key(&self, under_prefix: &str) -> Key {
        under_prefix.split('/').filter(|part| !part.is_empty()).fold(self.root.clone(), |key, part| key.join(part))
    }

    fn manifest_key(&self, n: u64) -> Key {
        self.key(&format!("manifest/{n:020}.json"))
    }

    /// True: the store is at the top of the bucket.
    pub fn has_no_prefix(&self) -> bool {
        self.root.as_ref().is_empty()
    }

    /// The requests that this `Bucket` sent so far, each try counted (`wire`).
    pub fn wire(&self) -> &Arc<Wire> {
        &self.wire
    }

    /// Every object under `<prefix>/<dir>/`, with keys under the prefix.
    pub fn list(&self, dir: &str) -> Res<Vec<Listed>> {
        self.list_after(dir, None)
    }

    /// `list`, from after the key `after` (which need not be there any more). A service that does not know
    /// `start-after` answers with every object: the caller must look at the names too.
    fn list_after(&self, dir: &str, after: Option<&Key>) -> Res<Vec<Listed>> {
        let what = match dir {
            "manifest" => "LIST manifest",
            "seg" => "LIST seg",
            "probe" => "LIST probe",
            row::FOLDER => "LIST log",
            _ => "LIST",
        };
        let folder = self.key(dir);
        let pages = match after {
            Some(after) => self.s3.list_with_offset(Some(&folder), after),
            None => self.s3.list(Some(&folder)),
        };
        let listed: Vec<_> = self.small(pages.try_collect()).map_err(|e| self.with_hint(redact::s3(what, &e)))?;
        let root = self.root.as_ref();
        let mut out = Vec::with_capacity(listed.len());
        for o in listed {
            let full = o.location.as_ref();
            // The key under the prefix: the prefix is taken off as text, and checked. Never by a length alone.
            let by_length = if self.prefix_len == 0 { 0 } else { self.prefix_len + 1 };
            let key = if plant("escaped-prefix") {
                full.get(by_length..).unwrap_or_default()
            } else if root.is_empty() {
                full
            } else {
                full.strip_prefix(root).and_then(|k| k.strip_prefix('/')).ok_or_else(|| format!("{}: the service listed an object that is not under the prefix", self.url))?
            };
            out.push(Listed { key: key.to_string(), modified_ms: o.last_modified.timestamp_millis(), size: o.size });
        }
        Ok(out)
    }

    /// The manifests in the bucket: (number, when the bucket got it in ms), lowest number first.
    pub fn manifests(&self) -> Res<Vec<(u64, i64)>> {
        let mut out: Vec<(u64, i64)> = self.list("manifest")?.iter().filter_map(|o| Some((o.manifest_number()?, o.modified_ms))).collect();
        out.sort_unstable();
        Ok(out)
    }

    /// The number of the newest manifest above `n`, which need not be in the bucket any more. None: there is none.
    /// The names have 20 digits, so their order in the bucket is the order of the numbers.
    pub(crate) fn newest_after(&self, n: u64) -> Res<Option<u64>> {
        let listed = self.list_after("manifest", Some(&self.manifest_key(n)))?;
        Ok(listed.iter().filter_map(Listed::manifest_number).filter(|&k| k > n).max())
    }

    pub fn manifest(&self, n: u64) -> Res<Manifest> {
        let body = self.small(async { self.s3.get(&self.manifest_key(n)).await?.bytes().await }).map_err(redact::on("GET manifest"))?;
        let m: Manifest = serde_json::from_slice(&body).map_err(|e| format!("{}: manifest {n} cannot be read: {e}", self.url))?;
        if m.format != MANIFEST_FORMAT && m.format != LOG_FORMAT {
            return Err(format!("{}: manifest {n} has format {:?}, this build reads {MANIFEST_FORMAT:?} and {LOG_FORMAT:?}", self.url, m.format).into());
        }
        // The one door for names: each of them becomes a path in a folder of this machine (a download, a copy).
        if let Some(name) = m.files.keys().find(|name| !file_of_a_store(name)) {
            return Err(format!("{}: manifest {n} names a file {name:?} that no store has: this manifest is not from Magpie, or it was changed. Nothing was downloaded", self.url).into());
        }
        Ok(m)
    }

    /// The newest manifest and when the bucket got it (ms). None: the prefix has no manifest.
    pub fn newest(&self) -> Res<Option<(Manifest, i64)>> {
        let all = self.manifests()?;
        let Some(&(n, at)) = all.last() else { return Ok(None) };
        Ok(Some((self.manifest(n)?, at)))
    }

    /// The number of the newest manifest. 0: the prefix has no manifest.
    pub(crate) fn newest_number(&self) -> Res<u64> {
        Ok(self.manifests()?.last().map_or(0, |m| m.0))
    }

    /// Makes manifest `m.n`, only if the bucket has no object with that number (`If-None-Match: *`). False: it has
    /// one. It is another writer's, or one of this writer, `m` itself too (`create`): the caller reads it and
    /// compares (`Manifest::same_publication`).
    #[doc(hidden)] // for the tests: a manifest of another build
    pub fn put_manifest(&self, m: &Manifest) -> Res<bool> {
        Ok(self.create("PUT manifest", &self.manifest_key(m.n), serde_json::to_vec(m)?.into())?)
    }

    /// The manifest with number `n`, or None when the bucket has no object with that number.
    pub(crate) fn manifest_if_there(&self, n: u64) -> Res<Option<Manifest>> {
        match self.manifest(n) {
            Ok(m) => Ok(Some(m)),
            Err(e) if e.downcast_ref::<S3Failure>().is_some_and(|f| f.not_found) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// True: the service refuses a second create of one object (`If-None-Match: *`). Without that, two writers
    /// could each make the same manifest number. `id`: a name no other process uses.
    ///
    /// An answer can be lost after the service did the request (S08): a timeout, a broken connection, a 500
    /// (AWS: "an InternalError may be returned although the request was done"). A lost answer is no reason not
    /// to start, and it is no proof either. `create` sends again after one; after a create with no clear "made", the
    /// test object is READ: its value says which create the service took.
    ///
    /// - The first create writes `1`. The object holds `1`: it was made, now or by a try whose answer was lost.
    /// - The second create writes `2`. It counts as refused only when the service says "exists already" AND the
    ///   object still holds `1`. An object that holds `2` was written over: not refused.
    ///
    /// The test object is deleted on every way out, with one try: if that fails, the cleanup of the writer deletes it
    /// later (`probe/`, older than the grace time).
    pub(crate) fn refuses_a_second_create(&self, id: &str) -> Res<bool> {
        let k = self.key(&format!("probe/{id}"));
        let res = self.probe(&k);
        let _ = self.small(self.s3.delete(&k));
        res
    }

    fn probe(&self, k: &Key) -> Res<bool> {
        let create = |value: &'static str| self.create("PUT probe", k, value.into());
        // The value of the test object now. None: it is not there.
        let read = || match self.small(async { self.s3.get(k).await?.bytes().await }) {
            Ok(b) => Ok(Some(b.to_vec())),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(redact::s3("GET probe", &e)),
        };
        let why = |create: Result<bool, S3Failure>| create.err().map_or("no answer".into(), |f| f.to_string());
        let first = create("1");
        if !matches!(first, Ok(true)) {
            if plant("probe-no-read-back") {
                return Err(why(first).into()); // the bug of S08: a lost answer stops the start
            }
            match read()? {
                Some(v) if v == b"1" => {}
                Some(_) => return Err(format!("{}: the test object of the start-up check holds a value that this start did not write", self.url).into()),
                None => return Err(format!("{}: the start-up check could not make its test object: {}", self.url, why(first)).into()),
            }
        }
        let second = create("2");
        if let Ok(true) = second {
            return Ok(false);
        }
        match read()? {
            Some(v) if v == b"2" => Ok(false), // the service took the second create
            Some(v) if v == b"1" && second.is_ok() => Ok(true),
            Some(v) if v == b"1" => Err(format!("{}: the start-up check got no clear answer to its second create (is the service reachable?): {}", self.url, why(second)).into()),
            _ => Err(format!("{}: the test object of the start-up check changed under the check", self.url).into()),
        }
    }

    pub(crate) fn delete(&self, keys: &[String]) -> Res<()> {
        self.until_clear("DELETE", 0, || {
            let locations: Vec<_> = keys.iter().map(|k| Ok(self.key(k))).collect();
            self.s3.delete_stream(Box::pin(futures::stream::iter(locations))).try_collect::<Vec<Key>>()
        })?;
        Ok(())
    }

    /// The object store, for requests this type has no call for.
    pub fn s3(&self) -> &Arc<dyn ObjectStore> {
        &self.s3
    }
}

/// A moment of this machine's clock that other threads read (ms since 1970; 0: not set).
#[derive(Debug, Default)]
pub(crate) struct Moment(AtomicI64);

impl Moment {
    pub(crate) fn set_now(&self) {
        self.0.store(now_ms(), Relaxed);
    }

    /// It was so long ago. A later time that is known already stays.
    pub(crate) fn set_ago(&self, ago: Duration) {
        self.0.fetch_max(now_ms() - ago.as_millis() as i64, Relaxed);
    }

    /// How long ago it was (ms). None: not set.
    pub(crate) fn age_ms(&self) -> Option<i64> {
        match self.0.load(Relaxed) {
            0 => None,
            at => Some((now_ms() - at).max(0)),
        }
    }
}

/// `1500ms`, `90s`, `30m`: a time span as the flags of the server take it.
pub(crate) fn show(d: Duration) -> String {
    let ms = d.as_millis();
    match ms {
        _ if ms % 3_600_000 == 0 && ms > 0 => format!("{}h", ms / 3_600_000),
        _ if ms % 60_000 == 0 && ms > 0 => format!("{}m", ms / 60_000),
        _ if ms % 1000 == 0 => format!("{}s", ms / 1000),
        _ => format!("{ms}ms"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_of(prefix: &str, under: &str) -> Res<String> {
        // No request is sent: only the keys are looked at.
        let b = Bucket::open(&format!("s3://some-bucket/{prefix}"), Some("http://127.0.0.1:9"))?;
        Ok(b.key(under).as_ref().to_string())
    }

    #[test]
    fn a_key_is_exactly_the_prefix_and_the_name() {
        for prefix in ["traces", "a/b/c", "team%prod", "100%25", "with space", "caf\u{e9}-\u{4e16}\u{754c}", "a#b?c&d=e+f", "q[1]{2}~^`|\"<>*\\x", "..x/.y", "a.b_c-d"] {
            assert_eq!(key_of(prefix, "manifest/00000000000000000042.json").unwrap(), format!("{prefix}/manifest/00000000000000000042.json"), "{prefix:?}");
            assert_eq!(key_of(prefix, "seg/0123456789abcdef0123456789abcdef/traces/5f36c9703baa4212b2b3a58c989c7d04.41.del").unwrap(), format!("{prefix}/seg/0123456789abcdef0123456789abcdef/traces/5f36c9703baa4212b2b3a58c989c7d04.41.del"));
            assert_eq!(key_of(prefix, "").unwrap(), prefix);
        }
        // Slashes at the ends of the URL are not part of the prefix; no prefix at all is the top of the bucket.
        assert_eq!(key_of("/a/b/", "probe/x").unwrap(), "a/b/probe/x");
        assert_eq!(key_of("", "probe/x").unwrap(), "probe/x");
    }

    #[test]
    fn a_prefix_that_cannot_be_a_key_is_refused_with_the_reason() {
        for (prefix, why) in [("a//b", "empty part"), ("a/./b", "`.` or `..`"), ("a/../b", "`.` or `..`"), ("a\u{7}b", "control character"), ("a\nb", "control character")] {
            let e = key_of(prefix, "x").expect_err(prefix).to_string();
            assert!(e.contains(why), "{prefix:?}: {e}");
        }
        // The longest prefix, and one byte more.
        let longest = format!("{}/{}", "a".repeat(399), "b".repeat(400));
        assert_eq!(longest.len(), MAX_PREFIX_BYTES);
        assert!(key_of(&longest, "x").is_ok());
        let e = key_of(&format!("{longest}c"), "x").expect_err("too long").to_string();
        assert!(e.contains("801 bytes") && e.contains("1,024"), "{e}");
        // The longest key that the store makes under the longest prefix fits into a key of S3.
        let longest_own = "seg/0123456789abcdef0123456789abcdef/traces/5f36c9703baa4212b2b3a58c989c7d04.18446744073709551615.del";
        assert!(key_of(&longest, longest_own).unwrap().len() <= 1024);
    }

    #[test]
    fn the_cleanup_of_a_test_run_refuses_the_top_of_a_bucket() {
        // A bucket with no prefix: "everything under the prefix" would be every object of the bucket. Refused
        // before any request (the service of this test does not exist: a request would end in another error).
        for url in ["s3://some-bucket", "s3://some-bucket/", "s3://some-bucket//"] {
            let b = Bucket::open(url, Some("http://127.0.0.1:9")).unwrap();
            let e = testing::delete_all_under(&b).expect_err(url).to_string();
            assert!(e.contains("no prefix") && !e.contains("S3 request failed"), "{url}: {e}");
        }
    }

    #[test]
    fn a_wrong_aws_variable_is_named_and_its_value_is_not_shown() {
        // The texts of `object_store` 0.14.2 (`aws/builder.rs`, `config.rs`), with a value that must not show.
        for (text, names) in [
            ("Generic S3 error: Missing SecretAccessKey", "AWS_SECRET_ACCESS_KEY is not"),
            ("Generic S3 error: Missing AccessKeyId", "AWS_ACCESS_KEY_ID is not"),
            ("Generic Config error: failed to parse \"canary-value\" as boolean", "AWS_ALLOW_HTTP"),
            ("Generic Config error: failed to parse \"canary-value\" as Duration", "AWS_TIMEOUT"),
            ("Generic S3 error: Unable parse source url. Url: canary-value, Error: relative URL without a base", "AWS_ENDPOINT_URL"),
            ("Generic S3 error: Invalid encryption type: canary-value. Valid values are ...", "AWS_SERVER_SIDE_ENCRYPTION"),
            ("something new with canary-value", "one of the AWS_ variables"),
        ] {
            let shown = config_fault(text);
            assert!(shown.contains(names) && !shown.contains("canary"), "{text:?} gave {shown:?}");
        }
    }

    #[test]
    fn credentials_in_the_environment_are_seen_as_object_store_reads_them() {
        let with = |names: &'static [&'static str]| credentials_in(move |n| names.contains(&n));
        assert!(with(&["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"]));
        assert!(with(&["AWS_WEB_IDENTITY_TOKEN_FILE", "AWS_ROLE_ARN"]));
        assert!(with(&["AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"]) && with(&["AWS_CONTAINER_CREDENTIALS_FULL_URI"]));
        // Half a pair, a profile, a token alone: the machine is asked.
        for names in [&[][..], &["AWS_ACCESS_KEY_ID"], &["AWS_SECRET_ACCESS_KEY"], &["AWS_ROLE_ARN"], &["AWS_PROFILE"], &["AWS_SESSION_TOKEN"]] {
            let names: Vec<&'static str> = names.to_vec();
            assert!(!credentials_in(|n| names.contains(&n)), "{names:?}");
        }
    }

    #[test]
    fn a_directory_bucket_is_refused() {
        let url = "s3://x";
        assert!(not_a_directory_bucket(url, "traces", None).is_ok());
        assert!(not_a_directory_bucket(url, "traces", Some("false")).is_ok());
        for (bucket, express) in [("traces--use1-az4--x-s3", None), ("traces", Some("true")), ("traces", Some("1"))] {
            let e = not_a_directory_bucket(url, bucket, express).expect_err(bucket).to_string();
            assert!(e.contains("directory bucket") && e.contains("general purpose bucket"), "{e}");
        }
        let e = Bucket::open("s3://traces--use1-az4--x-s3/p", None).expect_err("a directory bucket").to_string();
        assert!(e.contains("directory bucket"), "{e}");
    }

    #[test]
    fn a_manifest_sent_again_is_the_same_publication_and_another_commit_is_not() {
        let file = |key: &str| FileAt { key: key.into(), size: 7, end: None };
        let a = Manifest {
            format: MANIFEST_FORMAT.into(),
            n: 5,
            writer_epoch: 2,
            writer_id: "w".into(),
            made_at_ms: 1000,
            lease_ms: 60_000,
            wal_seq: 31,
            spans_meta: "{\"s\":1}".into(),
            traces_meta: "{\"t\":1}".into(),
            files: [("a.idx".to_string(), file("seg/w/a.idx"))].into(),
            gc_grace_ms: 1_800_000,
            store_id: Some("s".into()),
        };
        // Sent again a second later (also under another number: the caller asks for one number).
        assert!(a.same_publication(&Manifest { made_at_ms: 2000, ..a.clone() }));
        assert!(a.same_publication(&Manifest { n: 6, ..a.clone() }));
        // The format says only if the log is in use: a renewal that changes it is still a renewal of this commit.
        assert!(a.same_publication(&Manifest { format: LOG_FORMAT.into(), ..a.clone() }));
        // Everything else is another publication.
        for other in [
            Manifest { wal_seq: 32, ..a.clone() },
            Manifest { writer_epoch: 3, ..a.clone() },
            Manifest { writer_id: "x".into(), ..a.clone() },
            Manifest { spans_meta: "{\"s\":2}".into(), ..a.clone() },
            Manifest { traces_meta: "{\"t\":2}".into(), ..a.clone() },
            Manifest { files: [("a.idx".to_string(), file("seg/w2/a.idx"))].into(), ..a.clone() },
            Manifest { files: [("a.idx".to_string(), FileAt { key: "seg/w/a.idx".into(), size: 8, end: None })].into(), ..a.clone() },
            Manifest { files: BTreeMap::new(), ..a.clone() },
            Manifest { lease_ms: 1, ..a.clone() },
            Manifest { gc_grace_ms: 1, ..a.clone() },
            Manifest { store_id: None, ..a.clone() },
        ] {
            assert!(!a.same_publication(&other), "{other:?}");
        }
    }

    /// The door on a manifest: a reader takes this build's format only, a writer also an older one that this build
    /// upgrades, and nobody a manifest whose two indexes have two formats. (Two formats that this build knows exist
    /// only in a build with the test format.)
    #[test]
    fn the_door_on_a_manifest() {
        let this = magpiedb::internals::SCHEMA_VERSION;
        let of = |spans: u32, traces: u32| -> Manifest {
            let meta = |v: u32| json_text(&serde_json::json!({"segments": [], "payload": json_text(&serde_json::json!({"format": "magpie", "schema_version": v, "wal_seq": 7}))}));
            serde_json::from_value(serde_json::json!({"format": MANIFEST_FORMAT, "n": 3, "writer_epoch": 1, "writer_id": "w", "made_at_ms": 1, "lease_ms": 1, "wal_seq": 7,
                "spans_meta": meta(spans), "traces_meta": meta(traces), "files": {}}))
            .unwrap()
        };
        assert_eq!(of(this, this).number("s3://b").unwrap(), this);
        of(this, this).check("s3://b").unwrap();
        for (spans, traces) in [(this + 1, this + 1), (13, 13), (this, this + 1), (this, 13)] {
            assert!(of(spans, traces).number("s3://b").is_err(), "{spans} and {traces}");
            assert!(of(spans, traces).check("s3://b").is_err(), "{spans} and {traces}");
        }
        // Format 14 (releases 0.1.0 to 0.4.0) is an older store that every build of today upgrades.
        {
            assert_eq!(of(14, 14).number("s3://b").unwrap(), 14);
            let e = of(14, 14).check("s3://b").unwrap_err().to_string();
            assert!(e.starts_with("s3://b: manifest 3 has format version 14") && e.contains("Upgrade the writer first"), "{e}");
            for (spans, traces) in [(14, this), (this, 14)] {
                let e = of(spans, traces).number("s3://b").unwrap_err().to_string();
                assert!(e.contains("not a store of one build"), "{e}");
            }
        }
    }

    fn json_text(v: &serde_json::Value) -> String {
        v.to_string()
    }

    #[test]
    fn a_manifest_of_a_build_before_the_grace_time_is_read() {
        let old = r#"{"format":"magpie-s3-1","n":1,"writer_epoch":1,"writer_id":"w","made_at_ms":1,"lease_ms":60000,"wal_seq":3,"spans_meta":"{}","traces_meta":"{}","files":{}}"#;
        let m: Manifest = serde_json::from_str(old).unwrap();
        assert_eq!((m.gc_grace_ms, m.wal_seq), (0, 3));
        // And an older build reads a manifest of this one: it has no rule against a field it does not know.
        assert!(serde_json::to_string(&m).unwrap().contains("\"gc_grace_ms\":0"));
    }

    #[test]
    fn a_time_span_is_shown_as_a_flag_takes_it() {
        assert_eq!([show(Duration::from_millis(1500)), show(Duration::from_secs(90)), show(Duration::from_secs(1800)), show(Duration::from_secs(7200)), show(Duration::ZERO)], ["1500ms", "90s", "30m", "2h", "0s"]);
    }
}
