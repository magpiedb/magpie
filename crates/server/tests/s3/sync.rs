//! A folder that follows the bucket: `magpie_s3::sync` (ANU-145, docs/S3.md "A folder that is behind catches up").
//!
//! The store of these tests has a reference for each of its writes: the traces that exist after it, with their span
//! counts. A folder is right when its span index and its traces index both show the reference of one write.

use magpie_s3::{sync, LocalWrites, Manifest, SyncError, SyncOptions, Synced};
use magpiedb::{internals, testing, Compression, DeleteTraces, Filter, Options, Sort, Span, Store, TraceQuery};

use super::*;

/// Trace id -> its spans.
pub type Seen = BTreeMap<String, u64>;

/// A writer of this process that writes, deletes and purges, and knows what its store holds after each write.
pub struct Grower {
    pub w: Lib,
    pub direct: Arc<Bucket>,
    rng: Rng,
    live: BTreeMap<String, (u64, String)>,
    next: u64,
    /// What the store shows after log record `n`, for each `n` that ends a write (`state_at`).
    pub at: BTreeMap<u64, Seen>,
    /// The texts of the traces that are deleted and not purged yet, and of the ones that are.
    deleted: Vec<String>,
    pub purged: Vec<String>,
}

/// What the store of a `Grower` shows at log record `seq`. Err: no write of the test ends at `seq` (then the test
/// counts the records of the log in another way than the store).
pub fn state_at(at: &BTreeMap<u64, Seen>, seq: u64) -> Res<&Seen> {
    at.get(&seq).ok_or_else(|| format!("no write of the test ends at log record {seq} (the writes end at records {:?}): the test counts the log records wrong", at.keys().rev().take(5).collect::<Vec<_>>()))
}

/// 40 letters with no four letters twice: LZ4 keeps such a word as it is, so a raw search finds it in a file.
fn secret(rng: &mut Rng) -> String {
    let (mut used, mut w) = (BTreeSet::new(), Vec::new());
    while w.len() < 40 {
        w.push(b"qxzjvwkh"[rng.below(8) as usize]);
        if w.len() >= 4 && !used.insert(w[w.len() - 4..].to_vec()) {
            w.pop();
        }
    }
    String::from_utf8(w).unwrap_or_default()
}

/// The files of a folder that hold the middle of `text` as raw bytes.
fn holding(dir: &Path, text: &str) -> Vec<PathBuf> {
    let t = &text.as_bytes()[3..text.len() - 3];
    tree(dir).into_iter().filter(|(_, b)| b.as_ref().is_some_and(|b| b.windows(t.len()).any(|w| w == t))).map(|(p, _)| p).collect()
}

fn lz4() -> Options {
    Options { compression: Compression::Lz4, ..store_opts() }
}

impl Grower {
    pub fn start(env: &Env, prefix: &str, dir: &Path, opts: magpie_s3::WriterOptions) -> Res<Grower> {
        let direct = env.bucket(prefix)?;
        let prepared = prepare(&direct, dir, opts).map_err(s)?;
        let store = Store::open(dir, lz4()).map_err(s)?;
        let up = prepared.attach(&store).map_err(s)?;
        let status = up.status();
        let mut g = Grower { w: Lib { store, up, status, writes: 0 }, direct, rng: Rng(0x5EED_0145), live: BTreeMap::new(), next: 0, at: BTreeMap::new(), deleted: Vec::new(), purged: Vec::new() };
        g.wrote(0);
        Ok(g)
    }

    fn wrote(&mut self, records: u64) {
        self.w.writes += records;
        self.at.insert(self.w.writes, self.live.iter().map(|(t, (n, _))| (t.clone(), *n)).collect());
    }

    pub fn put(&mut self, traces: u64) -> Res<()> {
        for _ in 0..traces {
            let (t, n, word) = (format!("g{}", self.next), 1 + self.rng.below(4), secret(&mut self.rng));
            self.next += 1;
            let spans: Vec<Span> = (0..n)
                .map(|i| Span {
                    parent_span_id: (i > 0).then(|| "s0".into()),
                    input: format!("{word} {}", self.rng.text(300)),
                    ..Span::new(&t, &format!("s{i}"), "agent_run", (self.next * 1000 + i) as i64)
                })
                .collect();
            self.w.store.write(spans).map_err(s)?;
            self.live.insert(t, (n, word));
            self.wrote(1);
        }
        Ok(())
    }

    pub fn delete(&mut self, traces: u64) -> Res<()> {
        let ids: Vec<String> = (0..traces).filter_map(|_| self.live.keys().nth(self.rng.below(self.live.len().max(1) as u64) as usize).cloned()).collect::<BTreeSet<_>>().into_iter().collect();
        for t in &ids {
            self.deleted.extend(self.live.remove(t).map(|(_, word)| word));
        }
        let records = if ids.is_empty() { 0 } else { DELETE_RECORDS }; // an empty list is no record (`Store::delete_traces`)
        self.w.store.delete_traces(&DeleteTraces::TraceIds(ids)).map_err(s)?;
        self.wrote(records);
        Ok(())
    }

    pub fn purge(&mut self) -> Res<()> {
        self.w.store.purge_deleted().map_err(s)?;
        self.purged.append(&mut self.deleted);
        Ok(())
    }

    /// Some writes of every kind, then a commit, and the manifest of it.
    pub fn step(&mut self) -> Res<Manifest> {
        match self.rng.below(10) {
            0 | 1 if self.live.len() > 20 => self.delete(3)?,
            2 if !self.deleted.is_empty() => self.purge()?,
            _ => {
                let n = 1 + self.rng.below(6);
                self.put(n)?;
            }
        }
        self.upload()
    }

    /// Commits, and waits until the bucket has it.
    pub fn upload(&mut self) -> Res<Manifest> {
        self.w.store.commit().map_err(s)?;
        let ib = self.w.up.wait_uploaded(Duration::from_secs(60 * scale())).map_err(s)?;
        self.direct.manifest(ib.manifest).map_err(s)
    }

    pub fn stop(self) -> Res<()> {
        self.w.store.close().map_err(s)?;
        self.w.up.finish().map_err(s)
    }
}

/// What `st` shows, by its span index and by its traces index. Err: the two are not of one commit. (The store can take a
/// new state by itself between the questions: they are asked again then.)
pub fn shown(st: &Store) -> Res<Seen> {
    let spans = || -> Res<Seen> {
        let mut out = Seen::new();
        for s in st.search(&Filter::default(), Sort::Newest, 100_000).map_err(s)? {
            *out.entry(s.trace_id).or_default() += 1;
        }
        Ok(out)
    };
    for _ in 0..1000 {
        let a = spans()?;
        let t: Seen = st.find_traces(&TraceQuery { limit: 10_000, ..Default::default() }).map_err(s)?.traces.into_iter().map(|t| (t.trace_id, t.span_count)).collect();
        if spans()? == a {
            ensure!(a == t, "the span index and the traces index are not of one commit: {:?}", diff(&a, &t));
            return Ok(a);
        }
    }
    Err("the store changed under 1,000 looks in a row".into())
}

fn diff(a: &Seen, b: &Seen) -> Vec<String> {
    a.iter().filter(|(t, n)| b.get(*t) != Some(*n)).map(|(t, _)| t.clone()).chain(b.keys().filter(|t| !a.contains_key(*t)).cloned()).collect()
}

pub fn read_only(dir: &Path) -> magpiedb::Result<Store> {
    Store::open(dir, Options { read_only: true, ..Default::default() })
}

/// A manifest whose file names lead out of the folder (somebody else can write into the bucket): a copy, a download and
/// the start of a writer refuse it, and no byte is written outside the folder.
pub fn a_name_never_leaves_the_folder(env: &Env) -> Res<Value> {
    let outside = env.dir("sync-name-outside");
    std::fs::create_dir_all(&outside).map_err(s)?;
    let segment = format!("{}.store", "ab".repeat(16));
    let names = [
        "../sync-name-outside/up.bin".to_string(),
        outside.join("full.bin").display().to_string(),
        format!("traces/../../sync-name-outside/{segment}"),
        format!("{}./../../sync-name-outside/x", "ab".repeat(16)),
        "meta.json".into(),
        ".magpie-writer.lock".into(),
        "wal/0.log".into(),
    ];
    let mut said = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let p = format!("sync-name-{i}");
        let before = bucket_store(env, &p, &env.dir(&format!("{p}-w")))?;
        let b = env.bucket(&p)?;
        // The bytes are in the bucket, so a program that takes the name can write them.
        let mut m = Manifest { n: before.n + 1, ..before.clone() };
        let at = before.files.values().next().cloned().ok_or("a manifest with no file")?;
        m.files.insert(name.clone(), at);
        ensure!(b.put_manifest(&m).map_err(s)?, "the manifest is not in the bucket");
        let dir = env.dir(&format!("{p}-d"));
        let copy = magpie_s3::Reader::open(&b, &env.dir(&format!("{p}-cache")), magpie_s3::ReaderOptions::default()).map(|_| ());
        let start = prepare(&b, &dir, magpie_s3::WriterOptions { take_over: true, ..quick() }).map(|_| ());
        let newest = b.newest().map(|_| ());
        for (what, res) in [("a reader", copy), ("a writer", start), ("a look", newest)] {
            let e = res.err().ok_or_else(|| format!("{what} took a manifest that names {name:?}"))?.to_string();
            ensure!(e.contains("that no store has") && e.contains(&format!("manifest {}", m.n)), "{what}: {e}");
            said.push(e);
        }
        ensure!(tree(&dir).keys().all(|f| f.extension().is_some_and(|e| e == "lock")), "the refused start left {:?}", tree(&dir).keys());
    }
    // The server itself, as a person starts it: on an empty folder, with the manifest of the first name.
    let e = Srv::writer(env, "sync-name-srv", "sync-name-0", &env.dir("sync-name-srv"), &["--s3-take-over"]).err().ok_or("a server took a manifest that names a file outside its folder")?;
    ensure!(e.contains("that no store has"), "{e}");
    let left: Vec<_> = tree(&outside).into_keys().collect();
    ensure!(left.is_empty(), "files outside the folder: {left:?}");
    Ok(json!({"names": names.len(), "refused": said.len() + 1}))
}

/// Every file of a store folder with its bytes, but for lock files (they are empty) and the token of a switch.
fn files(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut t = tree(dir);
    t.retain(|p, _| p.extension().is_none_or(|e| e != "lock") && p != Path::new(".magpie-switch"));
    t
}

/// What a download of manifest `n` into an empty folder gives: the files and their bytes. Made once for each manifest.
fn fresh(env: &Env, b: &Arc<Bucket>, n: u64) -> Res<Files> {
    static MADE: Mutex<BTreeMap<(String, u64), Files>> = Mutex::new(BTreeMap::new());
    if let Some(f) = MADE.lock().unwrap().get(&(b.url.clone(), n)) {
        return Ok(f.clone());
    }
    let d = env.dir(&format!("fresh-{n}-{}", magpie_s3::now_ms()));
    magpie_s3::restore(b, &d, &b.manifest(n).map_err(s)?).map_err(s)?;
    let f = Arc::new(files(&d));
    std::fs::remove_dir_all(&d).map_err(s)?;
    MADE.lock().unwrap().insert((b.url.clone(), n), f.clone());
    Ok(f)
}

type Files = Arc<BTreeMap<PathBuf, Option<Vec<u8>>>>;

/// The folder `dir` is what a download of manifest `n` into an empty folder gives: the same files, the same bytes.
fn is_a_restore_of(env: &Env, b: &Arc<Bucket>, dir: &Path, n: u64, what: &str) -> Res<()> {
    let d = changes(&*fresh(env, b, n)?, &files(dir));
    ensure!(d.is_empty(), "{what}: the folder is not a download of manifest {n}: {d:?}");
    Ok(())
}

/// A copy of a folder, for a test that needs the same start many times.
fn copy_dir(from: &Path, to: &Path) -> Res<()> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).map_err(s)?;
    for (p, bytes) in tree(from).iter() {
        match bytes {
            None => std::fs::create_dir_all(to.join(p)).map_err(s)?,
            Some(b) => {
                if let Some(up) = p.parent() {
                    std::fs::create_dir_all(to.join(up)).map_err(s)?;
                }
                std::fs::write(to.join(p), b).map_err(s)?;
            }
        }
    }
    Ok(())
}

fn gets(b: &Bucket) -> u64 {
    b.wire().json()["get"].as_u64().unwrap_or(0)
}

fn drops() -> SyncOptions {
    SyncOptions { local_writes: LocalWrites::Drop, ..Default::default() }
}

/// A store in the bucket with at least `manifests` manifests, every kind of write in it, and no writer.
fn grown(env: &Env, prefix: &str, manifests: u64) -> Res<(Arc<Bucket>, BTreeMap<u64, Seen>)> {
    let mut g = Grower::start(env, prefix, &env.dir(&format!("{prefix}-w")), quick())?;
    g.put(30)?;
    g.upload()?;
    while g.upload()?.n < manifests {
        g.step()?;
    }
    let (direct, at) = (g.direct.clone(), std::mem::take(&mut g.at));
    g.stop()?;
    Ok((direct, at))
}

/// A folder at manifest 5 goes to manifest 9: it is then what a download of 9 gives, file by file, with fewer requests.
/// Again: no request. To an older manifest: only with the word of the caller.
pub fn takes_only_what_is_missing(env: &Env) -> Res<Value> {
    let p = "sync-missing";
    let (direct, at) = grown(env, p, 9)?;
    let (d, fresh) = (env.dir("sync-missing-a"), env.dir("sync-missing-b"));
    let (five, nine) = (direct.manifest(5).map_err(s)?, direct.manifest(9).map_err(s)?);
    magpie_s3::restore(&direct, &d, &five).map_err(s)?;
    let whole = env.bucket(p)?;
    magpie_s3::restore(&whole, &fresh, &nine).map_err(s)?;
    let st = read_only(&d).map_err(s)?;
    ensure!(shown(&st)? == *state_at(&at, five.wal_seq)?, "the folder at manifest 5 does not show write {}", five.wal_seq);
    let some = env.bucket(p)?;
    *magpie_s3::testing::STEPS.lock().unwrap() = Some(Vec::new());
    let done = sync(&some, &d, &nine, &SyncOptions::default());
    let mut steps = magpie_s3::testing::STEPS.lock().unwrap().take().unwrap_or_default();
    let done = done.map_err(s)?;
    let missing: Vec<&String> = nine.files.iter().filter(|(n, at)| five.files.get(*n) != Some(at)).map(|(n, _)| n).collect();
    ensure!(!missing.is_empty() && missing.len() < nine.files.len(), "{} of {} files are new: the test says nothing", missing.len(), nine.files.len());
    ensure!(done.fetched_files == missing.len() as u64 && gets(&some) == missing.len() as u64, "{} files are missing: {done:?}, {} GETs", missing.len(), gets(&some));
    ensure!(gets(&some) < gets(&whole) && done.kept_files + done.fetched_files == nine.files.len() as u64 && done.manifest == 9 && done.wal_seq == nine.wal_seq, "{done:?}; the whole download: {} GETs", gets(&whole));
    ensure!(changes(&files(&fresh), &files(&d)).is_empty(), "the folder is not a download of manifest 9: {:?}", changes(&files(&fresh), &files(&d)));
    // Both states are whole at every step: the files are there before the switch, the traces index comes first, the old
    // files go last.
    steps.retain(|s| *s != "a file" && *s != "a file that waited");
    let want = ["download files", "begin switch", "drop log", "write traces/meta.json", "write meta.json", "flush traces/", "flush folder", "write note", "end switch", "delete old files"];
    ensure!(steps == want, "the steps: {steps:?}");
    st.refresh().map_err(s)?;
    ensure!(shown(&st)? == *state_at(&at, nine.wal_seq)?, "the open reader does not show write {} after the sync", nine.wal_seq);
    // Nothing to do: no request and no write.
    let (before, sent) = (tree(&d), gets(&some));
    let again = sync(&some, &d, &nine, &SyncOptions::default()).map_err(s)?;
    ensure!(again.fetched_files == 0 && gets(&some) == sent && changes(&before, &tree(&d)).is_empty(), "a second sync did something: {again:?}, {:?}", changes(&before, &tree(&d)));
    // Back in time: the newer writes may be nowhere else.
    let e = sync(&some, &d, &five, &SyncOptions::default()).err().ok_or("a folder went back to an older manifest")?;
    ensure!(matches!(e.downcast_ref(), Some(SyncError::LocalWrites { .. })) && e.to_string().contains("is older") && changes(&before, &tree(&d)).is_empty(), "{e}");
    let back = sync(&some, &d, &five, &drops()).map_err(s)?;
    is_a_restore_of(env, &direct, &d, 5, "back to manifest 5")?;
    st.refresh().map_err(s)?;
    ensure!(shown(&st)? == *state_at(&at, five.wal_seq)?, "the open reader does not show write {} after the way back", five.wal_seq);
    drop(st);
    // And a writer starts on such a folder, with no more downloads than it needs.
    let w = Grower::start(env, p, &d, quick())?;
    ensure!(shown(&w.w.store)? == *state_at(&at, direct.newest().map_err(s)?.ok_or("no manifest")?.0.wal_seq)?, "the store of a writer on the folder");
    w.stop()?;
    Ok(json!({"files": nine.files.len(), "fetched": done.fetched_files, "getsOfAWholeDownload": gets(&whole), "back": back.fetched_files}))
}

/// Writes of the folder that the bucket does not have: refused, with no byte changed, until the caller says so.
pub fn never_drops_local_writes(env: &Env) -> Res<Value> {
    let p = "sync-local";
    let (b, _) = grown(env, p, 6)?;
    let newest = b.newest().map_err(s)?.ok_or("no manifest")?.0;
    let older = b.manifest(4).map_err(s)?;
    let span = |t: &str| vec![Span::new(t, "r", "agent_run", 7)];
    // Each case: a folder at manifest 4, changed. And the words of the refusal.
    type Case = (&'static str, fn(&Path, &dyn Fn(&str) -> Vec<Span>) -> Res<()>, &'static str);
    let cases: [Case; 6] = [
        ("a commit", |d, span| {
            let st = Store::open(d, store_opts()).map_err(s)?;
            st.write(span("own")).map_err(s)?;
            st.close().map_err(s)
        }, "holds writes after write"),
        // The process stopped before its commit: only the write log has the write.
        ("a record of the write log", |d, span| {
            let from = d.with_extension("open");
            copy_dir(d, &from)?;
            let st = Store::open(&from, store_opts()).map_err(s)?;
            st.write(span("own")).map_err(s)?;
            copy_dir(&from, d)?;
            drop(st);
            // And it stopped while it wrote the two lists of each index: their names while they are written (dir.rs).
            for sub in ["", "traces"] {
                for tmp in ["..managed.json.4711.8.tmp", ".meta.json.4711.9.tmp"] {
                    std::fs::write(testing::live(d).join(sub).join(tmp), "[").map_err(s)?;
                }
            }
            std::fs::remove_dir_all(&from).map_err(s)
        }, "holds writes after write"),
        ("another store", |d, span| {
            std::fs::remove_dir_all(d).map_err(s)?;
            let st = Store::open(d, store_opts()).map_err(s)?;
            st.write(span("own")).map_err(s)?;
            st.close().map_err(s)
        }, "never was in this bucket"),
        ("the store of another prefix", |d, _| edit_note(d, |n| n["url"] = "s3://elsewhere/p".into()), "belongs to s3://elsewhere/p"),
        ("the store that was under this prefix before", |d, _| edit_note(d, |n| n["store_id"] = "another".into()), "another store"),
        ("the note of an older release", |d, _| edit_note(d, |n| drop(n.as_object_mut().map(|n| n.remove("wal_seq")))), "older release"),
    ];
    for (what, change, says) in cases {
        let d = env.dir("sync-local-d");
        let _ = std::fs::remove_dir_all(&d);
        magpie_s3::restore(&b, &d, &older).map_err(s)?;
        change(&d, &span)?;
        let before = tree(&d);
        let e = sync(&b, &d, &newest, &SyncOptions::default()).err().ok_or_else(|| format!("{what}: it was dropped"))?;
        ensure!(matches!(e.downcast_ref(), Some(SyncError::LocalWrites { .. })) && e.to_string().contains(says), "{what}: the refusal does not say why: {e}");
        ensure!(changes(&before, &tree(&d)).is_empty(), "{what}: a refused folder changed: {:?}", changes(&before, &tree(&d)));
        sync(&b, &d, &newest, &drops()).map_err(|e| format!("{what}: {e}"))?;
        is_a_restore_of(env, &b, &d, newest.n, what)?;
    }
    // A store that is open for writing.
    let d = env.dir("sync-local-open");
    magpie_s3::restore(&b, &d, &older).map_err(s)?;
    let st = Store::open(&d, store_opts()).map_err(s)?;
    let e = sync(&b, &d, &newest, &drops()).err().ok_or("a sync ran under an open writer")?.to_string();
    ensure!(e.contains("another writer"), "{e}");
    st.close().map_err(s)?;
    // A store that lost both `meta.json`: its write log can be all that is left.
    for meta in ["meta.json", "traces/meta.json"] {
        std::fs::remove_file(testing::live(&d).join(meta)).map_err(s)?;
    }
    let before = tree(&d);
    let e = sync(&b, &d, &newest, &SyncOptions::default()).err().ok_or("a store that lost its files was replaced")?.to_string();
    ensure!(e.contains("the store lost files") && changes(&before, &tree(&d)).is_empty(), "{e}");
    sync(&b, &d, &newest, &drops()).map_err(s)?;
    is_a_restore_of(env, &b, &d, newest.n, "a store that lost its files")?;
    Ok(json!({"cases": 8}))
}

fn edit_note(d: &Path, f: impl Fn(&mut Value)) -> Res<()> {
    let p = d.join("s3-writer.json");
    let mut n: Value = serde_json::from_slice(&std::fs::read(&p).map_err(s)?).map_err(s)?;
    f(&mut n);
    std::fs::write(&p, n.to_string()).map_err(s)
}

/// A manifest of another format, and a folder of another format: refused before a byte changes.
pub fn refuses_another_format(env: &Env) -> Res<Value> {
    let p = "sync-format";
    let d = env.dir("sync-format-d");
    let m = bucket_store(env, p, &env.dir("sync-format-w"))?;
    let b = env.bucket(p)?;
    magpie_s3::restore(&b, &d, &m).map_err(s)?;
    let this = u64::from(internals::SCHEMA_VERSION);
    let later = later_manifest(&b, &m, this + 1)?;
    for opts in [SyncOptions::default(), drops()] {
        let before = tree(&d);
        let e = sync(&b, &d, &later, &opts).err().ok_or("a manifest of a later format was taken")?.to_string();
        ensure!(names_both(&e, this + 1, this) && changes(&before, &tree(&d)).is_empty(), "{e}; {:?}", changes(&before, &tree(&d)));
    }
    let none = env.dir("sync-format-none");
    ensure!(sync(&b, &none, &later, &drops()).is_err() && !none.exists(), "a refused manifest made the folder");
    // The folder of a later build.
    std::fs::write(d.join("store.json"), json!({"format": "magpie-store", "compat": this + 1}).to_string()).map_err(s)?;
    let before = tree(&d);
    ensure!(sync(&b, &d, &m, &drops()).is_err() && changes(&before, &tree(&d)).is_empty(), "a store of a later build was replaced: {:?}", changes(&before, &tree(&d)));
    Ok(json!({"refused": 4}))
}

/// Two writers start from one commit and each delete one trace: both make a delete file with the same name and other
/// bytes (D62). A folder of the first one, with a reader on it, goes to the state of the second one.
pub fn takes_a_delete_file_by_its_object(env: &Env) -> Res<Value> {
    let p = "sync-del";
    let mut g = Grower::start(env, p, &env.dir("sync-del-w"), quick())?;
    g.put(40)?;
    let base = g.upload()?;
    let (direct, all) = (g.direct.clone(), state_at(&g.at, base.wal_seq)?.clone());
    g.stop()?;
    let base = direct.newest().map_err(s)?.ok_or("no manifest")?.0.n.max(base.n);
    let without = |t: &str| all.iter().filter(|(k, _)| *k != t).map(|(k, n)| (k.clone(), *n)).collect::<Seen>();
    // The folder: at the base, then its own delete, which never goes to the bucket.
    let d = env.dir("sync-del-d");
    magpie_s3::restore(&direct, &d, &direct.manifest(base).map_err(s)?).map_err(s)?;
    let delete = |st: &Store, t: &str| st.delete_traces(&DeleteTraces::TraceIds(vec![t.into()])).map(drop).map_err(s);
    let st = Store::open(&d, store_opts()).map_err(s)?;
    delete(&st, "g1")?;
    st.close().map_err(s)?;
    // The bucket: another writer deletes another trace.
    let w = Grower::start(env, p, &env.dir("sync-del-w2"), quick())?;
    delete(&w.w.store, "g2")?;
    w.stop()?;
    let target = direct.newest().map_err(s)?.ok_or("no manifest")?.0;
    let same_names: Vec<&String> = target.files.iter().filter(|(n, at)| n.ends_with(".del") && std::fs::metadata(d.join(n)).is_ok_and(|md| md.len() == at.size)).map(|(n, _)| n).collect();
    ensure!(!same_names.is_empty(), "the two writers made no delete file with one name and one size: the test says nothing");
    let reader = read_only(&d).map_err(s)?;
    ensure!(shown(&reader)? == without("g1"), "the folder before the sync");
    let mut opts = drops();
    let done = sync(&direct, &d, &target, &opts).map_err(s)?;
    is_a_restore_of(env, &direct, &d, target.n, "after the sync")?;
    reader.refresh().map_err(s)?;
    ensure!(shown(&reader)? == without("g2"), "the open reader shows the delete file of the other writer: {:?}", diff(&shown(&reader)?, &without("g2")));
    // Now the note knows the delete files: none is fetched again.
    opts.check_bytes = true;
    let again = sync(&direct, &d, &target, &opts).map_err(s)?;
    ensure!(again.fetched_files == 0, "{again:?}");
    Ok(json!({"sameNames": same_names.len(), "fetched": done.fetched_files, "kept": done.kept_files}))
}

/// What a sync finds in a folder whose files were changed under it, and what not.
pub fn finds_lost_and_cut_files(env: &Env) -> Res<Value> {
    let p = "sync-damage";
    let (b, at) = grown(env, p, 6)?;
    let m = b.newest().map_err(s)?.ok_or("no manifest")?.0;
    let d = env.dir("sync-damage-d");
    magpie_s3::restore(&b, &d, &m).map_err(s)?;
    let live = testing::live(&d);
    let (mut lost, mut cut, mut end, mut middle, mut seen_by_its_end) = (0, 0, 0, 0, 0);
    let big: Vec<String> = m.files.iter().filter(|(_, at)| at.size > 4000).map(|(n, _)| n.clone()).collect();
    ensure!(big.len() > 5, "only {} files above 4,000 bytes", big.len());
    for name in m.files.keys() {
        let path = live.join(name);
        let good = std::fs::read(&path).map_err(s)?;
        std::fs::remove_file(&path).map_err(s)?;
        lost += sync(&b, &d, &m, &SyncOptions::default()).map_err(s)?.fetched_files;
        std::fs::write(&path, &good[..good.len() - 1]).map_err(s)?;
        cut += sync(&b, &d, &m, &SyncOptions::default()).map_err(s)?.fetched_files;
        let mut bad = good.clone();
        let n = bad.len();
        bad[n - 8..].fill(0);
        std::fs::write(&path, &bad).map_err(s)?;
        end += sync(&b, &d, &m, &SyncOptions::default()).map_err(s)?.fetched_files;
        ensure!(std::fs::read(&path).map_err(s)? == good, "{name} did not come again");
    }
    let all = m.files.len() as u64;
    ensure!((lost, cut, end) == (all, all, all), "of {all} files: {lost} lost, {cut} cut, {end} with no end were found");
    for name in &big {
        let path = live.join(name);
        let good = std::fs::read(&path).map_err(s)?;
        let mut bad = good.clone();
        bad[good.len() / 2] ^= 1;
        std::fs::write(&path, &bad).map_err(s)?;
        seen_by_its_end += sync(&b, &d, &m, &SyncOptions::default()).map_err(s)?.fetched_files;
        middle += sync(&b, &d, &m, &SyncOptions { check_bytes: true, ..Default::default() }).map_err(s)?.fetched_files;
        ensure!(std::fs::read(&path).map_err(s)? == good, "{name}: one wrong bit in the middle was not repaired with check_bytes");
    }
    // This is a limit, and the docs say so: if it changes, change them.
    ensure!(seen_by_its_end == 0 && middle == big.len() as u64, "one wrong bit in the middle: {seen_by_its_end} of {} found by the end, {middle} by reading all", big.len());
    is_a_restore_of(env, &b, &d, m.n, "after every repair")?;
    ensure!(shown(&read_only(&d).map_err(s)?)? == *state_at(&at, m.wal_seq)?, "the store after every repair");
    Ok(json!({"files": all, "lostCutOrNoEnd": "every one found", "oneWrongBitInTheMiddle": {"files": big.len(), "foundWithoutCheckBytes": 0, "foundWithCheckBytes": middle}}))
}

/// No room: refused before the first byte, with what it needs. And a disk that another program fills during the
/// download: what was fetched goes, the old state stays and answers.
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))] // the full disk is a macOS disk image
pub fn needs_room(env: &Env) -> Res<Value> {
    let p = "sync-room";
    let (b, at) = grown(env, p, 9)?;
    let proxy = env.proxy()?;
    let slow = Bucket::open(&env.url(p), Some(&proxy.endpoint())).map_err(s)?;
    let (from, to) = (b.manifest(3).map_err(s)?, b.newest().map_err(s)?.ok_or("no manifest")?.0);
    let d = env.dir("sync-room-d");
    magpie_s3::restore(&b, &d, &from).map_err(s)?;
    let before = tree(&d);
    let none = env.dir("sync-room-none");
    let huge = SyncOptions { min_free_bytes: Some(u64::MAX / 2), ..Default::default() };
    for dir in [&d, &none] {
        let e = sync(&b, dir, &to, &huge).err().ok_or("a download went under the reserve")?;
        let Some(SyncError::NoRoom { need, reserve, free, .. }) = e.downcast_ref() else { return Err(format!("not an error of room: {e}")) };
        ensure!(*need > 0 && *need <= to.files.values().map(|f| f.size).sum() && *reserve == u64::MAX / 2 && *free > 0 && e.to_string().contains("no room"), "{e}");
    }
    ensure!(changes(&before, &tree(&d)).is_empty(), "a refused download changed the folder: {:?}", changes(&before, &tree(&d)));
    ensure!(files(&none).is_empty(), "a refused download left files in an empty folder: {:?}", files(&none).keys());
    #[cfg(target_os = "macos")]
    {
        let root = env.dir("sync-room-disk");
        std::fs::create_dir_all(&root).map_err(s)?;
        let disk = disk_image::Disk::at(root, 64);
        let d = disk.mnt.join("store");
        let opts = SyncOptions { min_free_bytes: Some(1 << 20), parallel: 1, ..Default::default() };
        sync(&b, &d, &from, &opts).map_err(s)?;
        let (before, reader) = (files(&d), read_only(&d).map_err(s)?);
        // The other program: it takes the whole volume as soon as the first new file is there.
        let hog = disk.mnt.join("hog");
        let names: Vec<String> = to.files.keys().filter(|n| !from.files.contains_key(*n)).cloned().collect();
        let filled = AtomicBool::new(false);
        // Every file takes half a second: the other program is faster.
        proxy.add(Rule::on("GET", "/seg/", Fault::Delay(Duration::from_millis(500))).times(1000));
        let res = std::thread::scope(|scope| {
            scope.spawn(|| {
                let end = Instant::now() + Duration::from_secs(60);
                while !names.iter().any(|n| d.join(n).exists()) && Instant::now() < end {
                    std::thread::sleep(Duration::from_micros(200));
                }
                if let Ok(mut f) = std::fs::File::create(&hog) {
                    for piece in [1 << 20, 4096] {
                        let chunk = vec![7u8; piece];
                        while f.write_all(&chunk).is_ok() {}
                    }
                    let _ = f.sync_all();
                }
                filled.store(true, Relaxed);
            });
            sync(&slow, &d, &to, &opts)
        });
        proxy.clear();
        let e = res.err().ok_or_else(|| format!("the download of {} files ended, with {:?} of other bytes on the volume: the test says nothing", names.len(), std::fs::metadata(&hog).map(|m| m.len())))?;
        ensure!(matches!(e.downcast_ref(), Some(SyncError::NoRoom { .. })), "a full disk is not said: {e}");
        ensure!(filled.load(Relaxed) && changes(&before, &files(&d)).is_empty(), "the old state changed: {:?}", changes(&before, &files(&d)));
        ensure!(shown(&reader)? == *state_at(&at, from.wal_seq)?, "the old state does not answer any more");
        std::fs::remove_file(&hog).map_err(s)?;
        sync(&b, &d, &to, &opts).map_err(s)?;
        is_a_restore_of(env, &b, &d, to.n, "after there was room again")?;
        reader.refresh().map_err(s)?;
        ensure!(shown(&reader)? == *state_at(&at, to.wal_seq)?, "the new state");
        drop(reader);
        drop(disk);
    }
    Ok(json!({"refusedBeforeTheFirstByte": 2, "diskFilledDuringTheDownload": cfg!(target_os = "macos")}))
}

/// The cleanup of the bucket deletes the files of the manifest that a sync downloads: it goes on with the newest one. A
/// file that the newest manifest names and the bucket lost: an error that says so, and the folder keeps its state.
pub fn starts_again_after_a_cleanup(env: &Env) -> Res<Value> {
    let p = "sync-gone";
    let mut g = Grower::start(env, p, &env.dir("sync-gone-w"), cleans_at_once())?;
    g.put(30)?;
    let old = g.upload()?;
    let d = env.dir("sync-gone-d");
    magpie_s3::restore(&g.direct, &d, &old).map_err(s)?;
    g.put(5)?;
    let seen = g.upload()?;
    // Its own files go from the bucket with the merge of a purge, and the cleanup deletes them.
    let is_gone = |g: &Grower| g.direct.list("seg").map(|l| seen.files.values().any(|at| !l.iter().any(|o| o.key == at.key))).map_err(s);
    for _ in 0..50 {
        g.delete(2)?;
        g.purge()?;
        g.upload()?;
        if is_gone(&g)? {
            break;
        }
    }
    ensure!(is_gone(&g)?, "the cleanup deleted no file of manifest {}", seen.n);
    let at = std::mem::take(&mut g.at);
    let direct = g.direct.clone();
    g.stop()?;
    let done: Synced = sync(&direct, &d, &seen, &SyncOptions::default()).map_err(s)?;
    let newest = direct.newest().map_err(s)?.ok_or("no manifest")?.0;
    ensure!(done.restarts == 1 && done.manifest == newest.n && done.manifest > seen.n, "asked for manifest {}, the newest is {}: {done:?}", seen.n, newest.n);
    is_a_restore_of(env, &direct, &d, newest.n, "after the cleanup")?;
    // The bucket lost a file of its newest manifest.
    let w = Grower::start(env, p, &env.dir("sync-gone-w2"), quick())?;
    w.w.store.write(vec![Span::new("last", "r", "agent_run", 1)]).map_err(s)?;
    w.stop()?;
    let broken = direct.newest().map_err(s)?.ok_or("no manifest")?.0;
    let (name, at_key) = broken.files.iter().find(|(n, _)| !newest.files.contains_key(*n)).ok_or("no new file")?;
    magpie_s3::testing::delete(&direct, &at_key.key).map_err(s)?;
    let before = files(&d);
    let e = sync(&direct, &d, &broken, &SyncOptions::default()).err().ok_or("a store with a lost file was taken")?;
    ensure!(matches!(e.downcast_ref(), Some(SyncError::Lost { file, .. }) if file == name), "{e}");
    let st = read_only(&d).map_err(s)?;
    ensure!(shown(&st)? == *state_at(&at, newest.wal_seq)?, "the folder lost its state");
    ensure!(before.iter().all(|(p, b)| files(&d).get(p) == Some(b)), "a file of the old state changed");
    Ok(json!({"askedFor": seen.n, "got": done.manifest}))
}

/// The folder of a store after an upgrade in place: its files are in a generation (docs/DESIGN-UPGRADE.md B3). And one
/// that still has the old files next to it: a person must end the upgrade first.
pub fn keeps_the_generation_of_a_folder(env: &Env) -> Res<Value> {
    let p = "sync-gen";
    let (b, at) = grown(env, p, 8)?;
    let (from, to) = (b.manifest(4).map_err(s)?, b.newest().map_err(s)?.ok_or("no manifest")?.0);
    let into_a_generation = |d: &Path| -> Res<()> {
        magpie_s3::restore(&b, d, &from).map_err(s)?;
        let live = d.join("gen-0000000003");
        std::fs::create_dir_all(&live).map_err(s)?;
        for e in std::fs::read_dir(d).map_err(s)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let stays = ["store.json", "s3-writer.json", "gen-0000000003", ".magpie-writer.lock"].contains(&name.as_str());
            if !stays {
                std::fs::rename(e.path(), live.join(&name)).map_err(s)?;
            }
        }
        std::fs::write(d.join("store.json"), json!({"format": "magpie-store", "compat": internals::SCHEMA_VERSION, "generation": 3}).to_string()).map_err(s)
    };
    let d = env.dir("sync-gen-d");
    into_a_generation(&d)?;
    ensure!(testing::live(&d) == d.join("gen-0000000003"), "the test made no generation");
    let whole = |d: &Path, what: &str| -> Res<()> {
        ensure!(testing::live(d) == d.join("gen-0000000003"), "{what}: the record names {:?}", testing::live(d));
        let in_root: Vec<_> = files(d).into_keys().filter(|p| !p.starts_with("gen-0000000003") && p != Path::new("store.json") && p != Path::new("s3-writer.json")).collect();
        ensure!(in_root.is_empty(), "{what}: files next to the generation: {in_root:?}");
        let names: BTreeSet<String> = files(&d.join("gen-0000000003")).into_iter().filter(|(_, b)| b.is_some()).map(|(p, _)| p.to_string_lossy().into_owned()).collect();
        let want: BTreeSet<String> = to.files.keys().cloned().chain(["meta.json", ".managed.json", "traces/meta.json", "traces/.managed.json"].map(String::from)).collect();
        ensure!(names == want, "{what}: {:?}", names.symmetric_difference(&want).collect::<Vec<_>>());
        ensure!(shown(&read_only(d).map_err(s)?)? == *state_at(&at, to.wal_seq)?, "{what}: the store");
        Ok(())
    };
    let st = read_only(&d).map_err(s)?;
    sync(&b, &d, &to, &SyncOptions::default()).map_err(s)?;
    st.refresh().map_err(s)?;
    ensure!(shown(&st)? == *state_at(&at, to.wal_seq)?, "the open reader of a generation");
    drop(st);
    whole(&d, "a sync of a generation")?;
    // Stopped in the middle of the switch: the next call finds the generation again, and does not write into the store
    // folder.
    for stop_at in ["begin switch", "write traces/meta.json", "end switch"] {
        let d = env.dir("sync-gen-d2");
        let _ = std::fs::remove_dir_all(&d);
        into_a_generation(&d)?;
        let mut at_step = 0;
        loop {
            at_step += 1;
            let (code, steps) = child(env, env.endpoint.as_deref(), p, &d, to.n, at_step, &[])?.wait()?;
            ensure!(code != 0, "the child never stopped at {stop_at:?}: {steps}");
            if steps.trim_end().ends_with(stop_at) {
                break;
            }
            let _ = std::fs::remove_dir_all(&d);
            into_a_generation(&d)?;
        }
        sync(&b, &d, &to, &SyncOptions::default()).map_err(s)?;
        whole(&d, stop_at)?;
    }
    // The old files of an upgrade that was not finalized.
    let d = env.dir("sync-gen-old");
    into_a_generation(&d)?;
    let other = env.dir("sync-gen-other");
    magpie_s3::restore(&b, &other, &from).map_err(s)?;
    for f in ["meta.json", "traces/meta.json"] {
        std::fs::create_dir_all(d.join("traces")).map_err(s)?;
        std::fs::copy(other.join(f), d.join(f)).map_err(s)?;
    }
    let before = tree(&d);
    for opts in [SyncOptions::default(), drops()] {
        let e = sync(&b, &d, &to, &opts).err().ok_or("the old files of an upgrade were ignored")?.to_string();
        ensure!(e.contains("--finalize") && changes(&before, &tree(&d)).is_empty(), "{e}");
    }
    Ok(json!({"stops": 3}))
}

// ---------- kills ----------

/// A `sync` in a process of its own, which can be stopped at a step or killed.
pub struct Kid(Child, PathBuf);

impl Kid {
    /// Its exit code (-1: killed), and the steps that it noted.
    pub fn wait(mut self) -> Res<(i32, String)> {
        let code = self.0.wait().map_err(s)?.code().unwrap_or(-1);
        Ok((code, std::fs::read_to_string(&self.1).unwrap_or_default()))
    }
}

/// Starts a child of this test program that runs one `sync` of `dir` to manifest `n`. `stop_at`: it ends right after its
/// step of this number (0: never).
pub fn child(env: &Env, endpoint: Option<&str>, prefix: &str, dir: &Path, n: u64, stop_at: i64, more: &[&str]) -> Res<Kid> {
    let log = env.dir("sync-child.log");
    let out = std::fs::File::create(&log).map_err(s)?;
    let args = [&env.url(prefix), endpoint.unwrap_or(""), &dir.to_string_lossy(), &n.to_string(), &stop_at.to_string()].map(str::to_string);
    let kid = Command::new(std::env::current_exe().map_err(s)?).env("MAGPIE_S3_SYNC_CHILD", "1").args(args).args(more).stdout(out.try_clone().map_err(s)?).stderr(out).spawn().map_err(s)?;
    Ok(Kid(kid, log))
}

/// `main` of such a child. Its exit code: 0 done, 86 stopped at its step, 1 an error (the last line says it).
pub fn child_main() -> ! {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let run = || -> Res<()> {
        let b = Bucket::open(&a[0], Some(a[1].as_str()).filter(|e| !e.is_empty())).map_err(s)?;
        let m = b.manifest(a[3].parse().map_err(s)?).map_err(s)?;
        magpie_s3::testing::SAY_STEPS.store(true, Relaxed);
        magpie_s3::testing::STOP_AT.store(a[4].parse().map_err(s)?, Relaxed);
        let opts = if a.get(5).is_some_and(|w| w == "drop") { drops() } else { SyncOptions::default() };
        sync(&b, Path::new(&a[2]), &m, &opts).map_err(s)?;
        Ok(())
    };
    let res = run();
    if let Err(e) = &res {
        println!("{e}");
    }
    std::process::exit(i32::from(res.is_err()));
}

/// The folder after a stop at any step: a reader that was open shows one whole state; a new open gets one whole state,
/// or is refused because of the mark. The next call ends it: the folder is then a download of the target.
pub fn killed_at_each_step(env: &Env) -> Res<Value> {
    let p = "sync-steps";
    let (b, at) = grown(env, p, 9)?;
    let to = b.newest().map_err(s)?.ok_or("no manifest")?.0;
    // A folder with a whole store; one with a delete file that another writer made (its file waits for the switch);
    // an empty one.
    let start = env.dir("sync-steps-start");
    let from = b.manifest(4).map_err(s)?;
    magpie_s3::restore(&b, &start, &from).map_err(s)?;
    let del = to.files.keys().find(|n| n.ends_with(".del")).cloned();
    // The state of the target, with a delete file that another writer made.
    let other = env.dir("sync-steps-other");
    let del = del.ok_or("the newest manifest has no delete file: the test needs one")?;
    copy_dir(&start, &other)?;
    sync(&b, &other, &to, &SyncOptions::default()).map_err(s)?;
    edit_note(&other, |n| n["dels"][&del] = "seg/nobody/x.del".into())?;
    let mut seen = BTreeMap::new();
    for (what, full) in [("a store", true), ("a store with another delete file", true), ("an empty folder", false)] {
        let another = what.contains("another");
        let make = || -> Res<PathBuf> {
            let d = env.dir("sync-steps-d");
            let _ = std::fs::remove_dir_all(&d);
            if full {
                copy_dir(if another { &other } else { &start }, &d)?;
            }
            Ok(d)
        };
        let old = state_at(&at, if another { to.wal_seq } else { from.wal_seq })?;
        // Every step of one whole run. Then a run for each step that ends right after it (of the files: after the first
        // one, one in the middle, the last one).
        let (code, steps) = child(env, env.endpoint.as_deref(), p, &make()?, to.n, 0, &[])?.wait()?;
        let steps: Vec<&str> = steps.lines().collect();
        ensure!(code == 0 && steps.len() >= if full { 11 } else { 13 }, "{what}: a whole run: {code}, {steps:?}");
        ensure!(!another || steps.contains(&"a file that waited"), "{what}: no file waited for the switch: {steps:?}");
        let fetched: Vec<usize> = (0..steps.len()).filter(|i| steps[*i] == "a file").collect();
        let stops = (0..steps.len()).filter(|i| steps[*i] != "a file" || [fetched.first(), fetched.get(fetched.len() / 2), fetched.last()].contains(&Some(i)));
        let mut done = 0;
        for i in stops {
            let d = make()?;
            let reader = match full {
                true => Some(read_only(&d).map_err(s)?),
                false => None,
            };
            let (code, said) = child(env, env.endpoint.as_deref(), p, &d, to.n, i as i64 + 1, &[])?.wait()?;
            let when = format!("{what}, stopped after step {}, {:?}", i + 1, steps[i]);
            ensure!(code == magpie_s3::testing::STOPPED && said.lines().last() == Some(steps[i]), "{when}: it ended with {code}: {said}");
            let whole = |st: &Store, who: &str| -> Res<()> {
                let s = shown(st).map_err(|e| format!("{when}: {who}: {e}"))?;
                ensure!(&s == old || s == *state_at(&at, to.wal_seq)?, "{when}: {who} shows a state that no manifest has");
                Ok(())
            };
            if let Some(st) = &reader {
                // With the mark there, a refresh waits for the end of the switch, and here none comes: 10 s for nothing.
                testing::READ_WAIT_MS.store(200, Relaxed);
                let _ = st.refresh();
                testing::READ_WAIT_MS.store(10_000, Relaxed);
                whole(st, "the open reader")?;
            }
            let marked = d.join("s3-restoring").exists();
            match read_only(&d) {
                Ok(st) => whole(&st, "a new reader")?,
                Err(e) => ensure!(marked && e.to_string().contains("did not finish"), "{when}: {e}"),
            }
            sync(&b, &d, &to, &SyncOptions::default()).map_err(|e| format!("{when}: the next call: {e}"))?;
            is_a_restore_of(env, &b, &d, to.n, &when)?;
            if let Some(st) = &reader {
                st.refresh().map_err(s)?;
                ensure!(shown(st)? == *state_at(&at, to.wal_seq)?, "{when}: the open reader after the next call");
            }
            done += 1;
        }
        seen.insert(what, json!({"steps": steps.len(), "stops": done}));
    }
    Ok(json!({"stops": seen}))
}

/// Kills at random moments, with a bucket that refuses, cuts and holds back some requests. One folder goes from manifest
/// to manifest, under a reader that stays open.
pub fn killed_at_any_moment(env: &Env) -> Res<Value> {
    let p = "sync-kills";
    let kills: usize = std::env::var("S3_SYNC_KILLS").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
    let (b, at) = grown(env, p, 30)?;
    let manifests: Vec<Manifest> = b.manifests().map_err(s)?.into_iter().map(|(n, _)| b.manifest(n).map_err(s)).collect::<Res<_>>()?;
    let proxy = env.proxy()?;
    let mut rng = Rng(0xA5A5_0145);
    let d = env.dir("sync-kills-d");
    let first = manifests.iter().position(|m| at.contains_key(&m.wal_seq) && m.wal_seq > 0).ok_or("no manifest with writes")?;
    magpie_s3::restore(&b, &d, &manifests[first]).map_err(s)?;
    let reader = read_only(&d).map_err(s)?;
    let all: BTreeSet<Seen> = at.values().cloned().collect();
    // How long a whole run takes: the kills are spread over it.
    let t = Instant::now();
    let (code, out) = child(env, Some(&proxy.endpoint()), p, &d, manifests[first + 4].n, 0, &[])?.wait()?;
    ensure!(code == 0, "a run with no fault: {out}");
    let mut most = t.elapsed().as_millis() as u64;
    let (mut killed, mut marked, mut done, mut steps, mut target) = (0, 0, 0, BTreeMap::<String, u64>::new(), first + 4);
    let mut runs = 0;
    while killed < kills {
        runs += 1;
        ensure!(runs < kills * 20, "{killed} kills in {runs} runs: the runs end before the kill");
        if runs % 7 == 0 || target + 1 >= manifests.len() {
            target = if target + 1 >= manifests.len() { first } else { target };
        }
        let faults = [Fault::slow_down(), Fault::Cut, Fault::Delay(Duration::from_millis(40)), Fault::internal_error()];
        proxy.clear();
        if rng.below(3) == 0 {
            proxy.add(Rule::on("GET", "/seg/", faults[rng.below(4) as usize].clone()).skip(rng.below(5)).times(1 + rng.below(2)));
        }
        let mut kid = child(env, Some(&proxy.endpoint()), p, &d, manifests[target].n, 0, &["drop"])?;
        let after = Duration::from_micros(rng.below(most * 1200));
        let t = Instant::now();
        while t.elapsed() < after && kid.0.try_wait().map_err(s)?.is_none() {
            std::thread::sleep(Duration::from_micros(300));
        }
        let ran = kid.0.try_wait().map_err(s)?.is_some();
        let _ = kid.0.kill();
        let (code, out) = kid.wait()?;
        // A reader that was open the whole time: one whole state, whatever the folder holds now.
        // (With the mark there, a refresh waits 10 s for the end of the switch, then fails.)
        let mark = d.join("s3-restoring").exists();
        if !mark || killed % 10 == 0 {
            let _ = reader.refresh();
        }
        ensure!(all.contains(&shown(&reader).map_err(|e| format!("after kill {killed}: {e}"))?), "after kill {killed}: the open reader shows a state that no manifest has");
        if !mark {
            let st = read_only(&d).map_err(|e| format!("after kill {killed}, no mark: {e}"))?;
            ensure!(all.contains(&shown(&st)?), "after kill {killed}: a new reader shows a state that no manifest has");
        }
        if ran {
            ensure!(code == 0, "the run to manifest {} failed: {out}", manifests[target].n);
            is_a_restore_of(env, &b, &d, manifests[target].n, &format!("after {killed} kills"))?;
            (done, target) = (done + 1, target + 1);
            continue;
        }
        (killed, marked) = (killed + 1, marked + u64::from(mark));
        *steps.entry(out.lines().last().unwrap_or("before the first step").to_string()).or_default() += 1;
        // The runs after a kill have less to do.
        most = most.max(40);
        if killed % 10 == 0 {
            // And the next call, with no kill, ends it.
            proxy.clear();
            sync(&b, &d, &manifests[target], &drops()).map_err(s)?;
            is_a_restore_of(env, &b, &d, manifests[target].n, &format!("the call after {killed} kills"))?;
            reader.refresh().map_err(s)?;
            ensure!(shown(&reader)? == *state_at(&at, manifests[target].wal_seq)?, "the open reader after {killed} kills");
            target += 1;
        }
    }
    ensure!(steps.len() > 3, "every kill came at the same place: {steps:?}");
    Ok(json!({"kills": killed, "withTheMark": marked, "runsThatEnded": done, "lastStepBeforeTheKill": steps}))
}

// ---------- a reader on the folder ----------

/// A writer that writes, deletes, purges and merges, and a folder that follows it through 50 states, under a reader that
/// stays open and under new ones: every answer is of one manifest, and never older than the answer before. After the sync
/// that brings a purge, no file of the folder holds a purged text.
pub fn an_open_reader_sees_one_manifest(env: &Env) -> Res<Value> {
    let p = "sync-reader";
    let mut g = Grower::start(env, p, &env.dir("sync-reader-w"), quick())?;
    g.put(40)?;
    let m = g.upload()?;
    let d = env.dir("sync-reader-d");
    let b = env.bucket(p)?;
    magpie_s3::restore(&b, &d, &m).map_err(s)?;
    // Every state that a manifest can have so far, by its last write. (A purge and a merge change no answer.)
    let states: Mutex<BTreeMap<u64, Seen>> = Mutex::new(g.at.clone());
    let done = AtomicBool::new(false);
    testing::FOLLOW_PAUSE_MS.store(3, Relaxed); // a reader in the middle of its open meets a switch more often
    let (mut syncs, mut dels, mut purges, mut merges) = (0, 0, 0, 0);
    let looks = std::thread::scope(|scope| -> Res<[u64; 2]> {
        let look = |open_again: bool| {
            let (states, done, d) = (&states, &done, &d);
            move || -> Res<u64> {
                let (mut st, mut last, mut n) = (read_only(d).map_err(s)?, 0, 0);
                while !done.load(Relaxed) {
                    if open_again {
                        // (A switch that takes longer than the wait of an open refuses it.)
                        st = match read_only(d) {
                            Ok(st) => st,
                            Err(e) if e.to_string().contains("did not finish") => continue,
                            Err(e) => return Err(format!("a new reader: {e}")),
                        };
                    } else {
                        let _ = st.refresh();
                    }
                    let now = shown(&st)?;
                    let states = states.lock().unwrap();
                    let at = states.iter().filter(|(_, v)| **v == now).map(|(k, _)| *k).max().ok_or_else(|| format!("a state that no manifest has, after write {last}: {:?}", states.values().last().map(|v| diff(v, &now))))?;
                    ensure!(at >= last, "an answer went back from write {last} to {at}");
                    (last, n) = (at, n + 1);
                }
                Ok(n)
            }
        };
        let readers = [scope.spawn(look(false)), scope.spawn(look(true))];
        let mut run = || -> Res<()> {
            let mut before = m.clone();
            while syncs < 50 {
                let purged = g.purged.len();
                let m = {
                    let m = g.step()?;
                    // Known to the readers before the folder can show it.
                    states.lock().unwrap().extend(g.at.iter().map(|(k, v)| (*k, v.clone())));
                    m
                };
                if syncs == 25 {
                    let text = g.deleted.first().or(g.purged.last()).cloned();
                    ensure!(text.is_some(), "no trace was deleted in 25 steps");
                }
                let done = sync(&b, &d, &m, &SyncOptions::default()).map_err(s)?;
                if done.fetched_files == 0 {
                    continue;
                }
                syncs += 1;
                dels += u64::from(m.files.keys().any(|n| n.ends_with(".del") && !before.files.contains_key(n)));
                merges += u64::from(before.files.keys().filter(|n| n.ends_with(".store") && !m.files.contains_key(*n)).count() > 1);
                for text in &g.purged[purged..] {
                    purges += 1;
                    ensure!(holding(&d, text).is_empty(), "a purged text is in {:?} after the sync of the purge", holding(&d, text));
                }
                before = m;
            }
            Ok(())
        };
        let ran = run();
        done.store(true, Relaxed);
        let mut looks = [0; 2];
        for (r, n) in readers.into_iter().zip(&mut looks) {
            *n = r.join().map_err(|_| "a reader panicked")??;
        }
        ran.map(|()| looks)
    });
    testing::FOLLOW_PAUSE_MS.store(0, Relaxed);
    let looks = looks?;
    ensure!(dels >= 3 && purges >= 3 && merges >= 1 && looks[0] > 50 && looks[1] > 50, "the test looked at too little: {dels} syncs with a delete file, {purges} purged texts, {merges} merges, {looks:?} looks");
    // The raw search does find a text that is there: without that the line above proves nothing.
    g.put(1)?;
    let text = g.live[&format!("g{}", g.next - 1)].1.clone();
    let m = g.upload()?;
    sync(&b, &d, &m, &SyncOptions::default()).map_err(s)?;
    ensure!(!holding(&d, &text).is_empty(), "the raw search does not find a text that the folder has");
    g.stop()?;
    Ok(json!({"syncs": syncs, "looks": {"open": looks[0], "new": looks[1]}, "syncsWithADeleteFile": dels, "syncsWithAMerge": merges, "purgedTexts": purges}))
}

/// The start of a writer on a folder that is behind and has nothing of its own: it fetches what is missing, and no more
/// in a second round (another writer uploads right before the claim) or after a check of the caller that refused.
pub fn a_start_of_a_writer_catches_up(env: &Env) -> Res<Value> {
    let p = "sync-start";
    let (direct, _) = grown(env, p, 9)?;
    let (four, newest) = (direct.manifest(4).map_err(s)?, direct.newest().map_err(s)?.ok_or("no manifest")?.0);
    let d = env.dir("sync-start-d");
    magpie_s3::restore(&direct, &d, &four).map_err(s)?;
    let missing = newest.files.iter().filter(|(n, at)| four.files.get(*n) != Some(at)).count() as u64;
    // The caller says no at the claim: the folder has caught up, and the next start has no file to fetch.
    let b = env.bucket(p)?;
    let refuse: magpie_s3::BeforeClaim = Arc::new(|_| Err("not now".into()));
    let e = prepare(&b, &d, magpie_s3::WriterOptions { before_claim: Some(refuse), ..quick() }).err().ok_or("a start went past a check that refuses")?.to_string();
    ensure!(e.contains("not now") && e.contains("was behind, and is at this manifest now"), "{e}");
    is_a_restore_of(env, &direct, &d, newest.n, "after a refused claim")?;
    let first = gets(&b);
    ensure!(first >= missing && first < newest.files.len() as u64 && missing > 0, "{first} GETs for {missing} missing files of {}", newest.files.len());
    // Another writer commits right before the claim of the next start: a second round, with only the new files.
    let w = Grower::start(env, p, &env.dir("sync-start-w2"), quick())?;
    let w = Arc::new(Mutex::new(Some(w)));
    {
        let w = w.clone();
        *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = Some(Box::new(move || {
            if let Some(g) = w.lock().unwrap().as_mut() {
                if let Err(e) = g.put(3).and_then(|()| g.upload()) {
                    eprintln!("the commit before the claim failed: {e}");
                }
            }
        }));
    }
    let b = env.bucket(p)?;
    let prepared = prepare(&b, &d, quick());
    *magpie_s3::testing::BEFORE_CLAIM.lock().unwrap() = None;
    let prepared = prepared.map_err(s)?;
    let g = w.lock().unwrap().take().ok_or("no writer")?;
    let target = direct.manifest(prepared.caught_up.as_ref().ok_or("the start did not say that it caught up")?.manifest).map_err(s)?;
    let claimed = direct.newest().map_err(s)?.ok_or("no manifest")?.0;
    ensure!(prepared.restored.is_none() && target.wal_seq == claimed.wal_seq && target.wal_seq > newest.wal_seq && claimed.n == target.n + 1, "{:?}, then the claim is manifest {}", prepared.caught_up, claimed.n);
    ensure!(gets(&b) < first, "{} GETs in the second start, {first} in the first", gets(&b));
    let want = shown(&g.w.store)?;
    let st = Store::open(&d, lz4()).map_err(s)?;
    ensure!(shown(&st)? == want, "the store after the start");
    let up = prepared.attach(&st).map_err(s)?;
    st.write(vec![Span::new("after", "r", "agent_run", 1)]).map_err(s)?;
    st.commit().map_err(s)?;
    let at = up.wait_uploaded(Duration::from_secs(60 * scale())).map_err(s)?;
    is_a_restore_of_store(env, &direct, &st, at.manifest)?;
    st.close().map_err(s)?;
    up.finish().map_err(s)?;
    g.w.store.close().map_err(s)?;
    let _ = g.w.up.finish(); // fenced by the start
    Ok(json!({"missing": missing, "filesOfTheNewest": newest.files.len(), "getsOfTheFirstStart": first, "getsOfTheSecond": gets(&b)}))
}

/// Manifest `n` is the state of `st`.
fn is_a_restore_of_store(env: &Env, b: &Arc<Bucket>, st: &Store, n: u64) -> Res<()> {
    let fresh = env.dir(&format!("fresh-store-{n}"));
    magpie_s3::restore(b, &fresh, &b.manifest(n).map_err(s)?).map_err(s)?;
    ensure!(shown(&read_only(&fresh).map_err(s)?)? == shown(st)?, "manifest {n} is not the state of the store");
    std::fs::remove_dir_all(&fresh).map_err(s)
}
