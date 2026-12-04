//! A Magpie store on S3 (docs/S3.md, Linear ANU-67): the library that `magpie-server --s3` uses.
//!
//! - `writer`: a writer keeps its store on local disk and copies each commit to the bucket (`prepare`, then
//!   `Prepared::attach`). It starts from the bucket when its folder is empty, holds the store with a lease, stops
//!   when another writer takes the store ("fenced"), and deletes old objects.
//! - `reader`: a read-only store that reads the bucket by range through a block cache on local disk (`Reader`).
//!
//! Layout under `s3://<bucket>/<prefix>/`:
//!
//! ```text
//! seg/<writer id>/<file>            a segment file of the span index; seg/<writer id>/traces/<file> for the
//!                                   traces index. Written once, never changed. Each writer writes only under
//!                                   its own id, so no writer can overwrite an object of another one.
//! manifest/<20 digits>.json         one commit point (`Manifest`). Never changed. The highest number is current.
//!                                   Made with `If-None-Match: *`: only one writer can make a number.
//! probe/<writer id>                 for a moment at a writer's start: the check that a second create is refused.
//! ```
//!
//! The write log is not in the bucket: a writer that loses its disk loses the writes after its last manifest.

mod reader;
mod writer;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use futures::TryStreamExt;
use magpiedb::CommitPoint;
use object_store::aws::AmazonS3Builder;
use object_store::path::Path as Key;
use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions};
use serde::{Deserialize, Serialize};

pub use reader::{Reader, ReaderOptions};
pub use writer::{prepare, restore, Prepared, Status, Uploader, WriterOptions};

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const MANIFEST_FORMAT: &str = "magpie-s3-1";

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

    pub(crate) fn step(s: &'static str) {
        if let Some(v) = STEPS.lock().unwrap().as_mut() {
            v.push(s);
        }
    }

    /// Deletes every object under the prefix of `b`: the cleanup of a test run on a bucket that was there
    /// before. Returns how many objects it deleted.
    pub fn delete_all_under(b: &crate::Bucket) -> crate::Res<usize> {
        let keys: Vec<String> = b.list("")?.into_iter().map(|o| o.key).collect();
        b.delete(&keys)?;
        Ok(keys.len())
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
}

impl Manifest {
    pub fn point(&self) -> CommitPoint {
        CommitPoint { wal_seq: self.wal_seq, spans_meta: self.spans_meta.clone().into_bytes(), traces_meta: self.traces_meta.clone().into_bytes() }
    }

    /// The door on a manifest (docs/DESIGN-UPGRADE.md A3): both `meta.json` must hold this build's compatibility
    /// number. Asked before a manifest is downloaded, claimed or shown to a reader.
    pub fn check(&self, url: &str) -> Res<()> {
        for (meta, which) in [(&self.spans_meta, "the span index"), (&self.traces_meta, "the traces index")] {
            magpiedb::internals::check_commit(meta.as_bytes(), &format!("{url}: manifest {}, {which}", self.n))?;
        }
        Ok(())
    }

    /// Bytes of the files and of the two `meta.json`.
    pub fn bytes(&self) -> u64 {
        self.files.values().map(|f| f.size).sum::<u64>() + (self.spans_meta.len() + self.traces_meta.len()) as u64
    }
}

/// An object in a listing: its key under the prefix, when the bucket got it (ms, the bucket's clock), its size.
#[derive(Clone, Debug)]
pub struct Listed {
    pub key: String,
    pub modified_ms: i64,
    pub size: u64,
}

/// A bucket and a prefix: one store. Calls block the calling thread; do not call them from async code (use
/// `spawn_blocking`). It has its own small runtime for the requests.
pub struct Bucket {
    s3: Arc<dyn ObjectStore>,
    prefix: String,
    /// `s3://<bucket>/<prefix>`, as a writer's note and a reader's cache dir remember it.
    pub url: String,
    rt: Option<tokio::runtime::Runtime>,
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
        let mut b = AmazonS3Builder::from_env().with_bucket_name(bucket);
        if let Some(e) = endpoint {
            b = b.with_endpoint(e).with_allow_http(e.starts_with("http://"));
        }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).thread_name("magpie-s3").enable_all().build()?;
        let url = if prefix.is_empty() { format!("s3://{bucket}") } else { format!("s3://{bucket}/{prefix}") };
        Ok(Arc::new(Bucket { s3: Arc::new(b.build()?), prefix: prefix.into(), url, rt: Some(rt) }))
    }

    /// Runs a request of `s3()` to its end on the calling thread.
    pub fn block<T>(&self, f: impl Future<Output = T>) -> T {
        self.rt.as_ref().expect("runtime").block_on(f)
    }

    /// The full object key of a key under the prefix.
    pub fn key(&self, under_prefix: &str) -> Key {
        if self.prefix.is_empty() {
            Key::from(under_prefix)
        } else {
            Key::from(format!("{}/{under_prefix}", self.prefix))
        }
    }

    fn manifest_key(&self, n: u64) -> Key {
        self.key(&format!("manifest/{n:020}.json"))
    }

    /// Every object under `<prefix>/<dir>/`, with keys under the prefix.
    pub fn list(&self, dir: &str) -> Res<Vec<Listed>> {
        let listed: Vec<_> = self.block(self.s3.list(Some(&self.key(dir))).try_collect())?;
        let cut = if self.prefix.is_empty() { 0 } else { self.prefix.len() + 1 };
        Ok(listed.into_iter().map(|o| Listed { key: o.location.as_ref()[cut..].to_string(), modified_ms: o.last_modified.timestamp_millis(), size: o.size }).collect())
    }

    /// The manifests in the bucket: (number, when the bucket got it in ms), lowest number first.
    pub fn manifests(&self) -> Res<Vec<(u64, i64)>> {
        let mut out: Vec<(u64, i64)> =
            self.list("manifest")?.iter().filter_map(|o| Some((o.key.strip_prefix("manifest/")?.strip_suffix(".json")?.parse().ok()?, o.modified_ms))).collect();
        out.sort_unstable();
        Ok(out)
    }

    pub fn manifest(&self, n: u64) -> Res<Manifest> {
        let body = self.block(async { self.s3.get(&self.manifest_key(n)).await?.bytes().await })?;
        let m: Manifest = serde_json::from_slice(&body).map_err(|e| format!("{}: manifest {n} cannot be read: {e}", self.url))?;
        if m.format != MANIFEST_FORMAT {
            return Err(format!("{}: manifest {n} has format {:?}, this build reads {MANIFEST_FORMAT:?}", self.url, m.format).into());
        }
        Ok(m)
    }

    /// The newest manifest and when the bucket got it (ms). None: the prefix has no manifest.
    pub fn newest(&self) -> Res<Option<(Manifest, i64)>> {
        let all = self.manifests()?;
        let Some(&(n, at)) = all.last() else { return Ok(None) };
        Ok(Some((self.manifest(n)?, at)))
    }

    /// Makes manifest `m.n`, only if the bucket has no object with that number (`If-None-Match: *`). False:
    /// it has one, so another writer made that number.
    #[doc(hidden)] // for the tests: a manifest of another build
    pub fn put_manifest(&self, m: &Manifest) -> Res<bool> {
        let mode = if plant("no-if-none-match") { PutMode::Overwrite } else { PutMode::Create };
        match self.block(self.s3.put_opts(&self.manifest_key(m.n), serde_json::to_vec(m)?.into(), PutOptions { mode, ..Default::default() })) {
            Ok(_) => Ok(true),
            Err(object_store::Error::AlreadyExists { .. }) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// True: the service refuses a second create of one object (`If-None-Match: *`). Without that, two writers
    /// could each make the same manifest number. `id`: a name no other process uses.
    pub(crate) fn refuses_a_second_create(&self, id: &str) -> Res<bool> {
        let k = self.key(&format!("probe/{id}"));
        let create = || PutOptions { mode: PutMode::Create, ..Default::default() };
        self.block(async {
            self.s3.put_opts(&k, "1".into(), create()).await?;
            let second = self.s3.put_opts(&k, "2".into(), create()).await;
            let _ = self.s3.delete(&k).await;
            match second {
                Err(object_store::Error::AlreadyExists { .. }) => Ok(true),
                Ok(_) => Ok(false),
                Err(e) => Err(e.into()),
            }
        })
    }

    pub(crate) fn delete(&self, keys: &[String]) -> Res<()> {
        let locations = futures::stream::iter(keys.iter().map(|k| Ok(self.key(k))).collect::<Vec<_>>());
        let _: Vec<Key> = self.block(self.s3.delete_stream(Box::pin(locations)).try_collect())?;
        Ok(())
    }

    /// The object store, for requests this type has no call for.
    pub fn s3(&self) -> &Arc<dyn ObjectStore> {
        &self.s3
    }
}
