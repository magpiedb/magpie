//! The open of a writer's store when the bucket has a log (`row.rs`): `Prepared::open` (docs/S3.md "An answer after the
//! bucket").
//!
//! The steps, in this order, after `prepare` took the store with a manifest of its own:
//!
//! 1. The close fence, then the row down to the manifest, strictly checked: every record that a writer before this one
//!    answered is below the fence.
//! 2. The records that the folder lacks go into its write log.
//! 3. `Store::open` applies them. With `Ack::Bucket` the store has the sink from here on, which holds every write.
//! 4. The uploader. When the store holds a record that neither the row nor the manifest has, the start waits until a
//!    manifest has it.
//! 5. The start fence, right after the close fence: the records go on from here.
//! 6. The sink sends, and writes are answered.
//!
//! A start with `Ack::Disk` on a bucket whose log is in use does 1 to 5 with no sink, waits for a manifest that holds the
//! whole row, deletes the records objects, and turns the use of the log off.

use std::sync::Arc;
use std::time::Duration;

use magpiedb::{internals, Options, Store};

use crate::row::Row;
use crate::sink::RowSink;
use crate::writer::{commit_in, local_seq, Ack, Prepared, Uploader};
use crate::{plant, sync, Res};

/// Where the records of the row are written before they take the place of the folder's write log.
const PART: &str = "wal.from-bucket";

impl Prepared {
    /// Opens the store of the folder and starts its uploader: `Store::open` and `attach`, and before, between and after
    /// them what the log in the bucket needs. The only way to open a store with `Ack::Bucket`, or one whose bucket has a
    /// log with records in it.
    ///
    /// It blocks until every record of the log is applied.
    pub fn open(self, opts: Options) -> Res<(Store, Uploader)> {
        if self.log_in_use() {
            return self.open_with_the_log(opts);
        }
        let store = Store::open(&self.dir, opts).map_err(|e| format!("cannot open store {}: {e}", self.dir.display()))?;
        let up = self.attach(&store)?;
        Ok((store, up))
    }

    fn open_with_the_log(self, mut opts: Options) -> Res<(Store, Uploader)> {
        let (dir, bucket) = (self.dir.clone(), self.bucket.clone());
        let on = self.opts.ack == Ack::Bucket;
        let row = Row::new(&bucket);
        let first = self.last.is_none();
        let manifest_record = self.last.as_ref().map_or(0, |m| m.wal_seq);

        // 1.
        let (taker, tail) = row.close(self.epoch, &self.id, manifest_record, first).map_err(|e| self.about(e))?;
        if first && bucket.newest_number()? > 0 {
            return Err(format!("another writer started on {} at the same time, and has it now", bucket.url).into());
        }
        crate::testing::step("after-close");

        // 2. A folder that has the last record of the row has all of them: it wrote them itself. What it holds after that
        // record stays too (writes that a server with no such log answered): step 4 brings it to the bucket.
        let whole = sync::whole_store(&dir)? || self.unfinished.is_some();
        let live = internals::live_folder_of_any(&dir)?;
        // A commit that was cut between its two indexes (the traces index is first): the engine finishes a delete or a
        // drop, which keeps its record number, and takes back everything else. Its number must be known here: it can be in
        // no object of the row, because nobody was told that it was done.
        if whole && self.unfinished.is_none() && commit_in(&live.join("traces/meta.json"))? > local_seq(&dir)? && !plant("no-repair") {
            internals::repair(&dir, &opts)?;
        }
        let commit = if whole { local_seq(&dir)? } else { 0 };
        let last = tail.last_record();
        let lacks = last > commit && !(self.unfinished.is_none() && whole && internals::writes_after(&dir, last - 1)?);
        if last > commit && !whole {
            return Err(format!("{}: the log in the bucket holds writes {} to {last}, and the bucket has no manifest that they follow: the store in the bucket is damaged", bucket.url, manifest_record + 1).into());
        }
        if lacks {
            let lock = internals::writer_lock(&dir)?;
            let part = live.join(PART);
            row.download(&tail, commit, &part).map_err(|e| self.about(e))?;
            // The mark: a process that stops between here and `end_switch` leaves a folder that no store opens on, never
            // one that lacks writes in silence. The next start downloads what the folder needs.
            internals::begin_switch(&dir)?;
            crate::testing::step("in-the-switch");
            let wal = live.join("wal");
            match std::fs::remove_dir_all(&wal) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => std::fs::rename(&part, &wal)?,
            }
            sync::flush_folder(&live)?;
            if self.unfinished.is_none() {
                internals::end_switch(&dir)?;
            }
            drop(lock);
        }
        if let Some(number) = self.unfinished {
            let _lock = internals::writer_lock(&dir)?;
            sync::finish(&dir, number)?;
        }

        // 3.
        let sink = Arc::new(RowSink::new(commit.max(last), self.opts.linger));
        if on {
            opts.log_sink = Some(sink.clone());
        }
        opts.strict_log |= lacks;
        let store = Store::open(&dir, opts).map_err(|e| self.not_opened(e, last))?;
        let guard = FailOnDrop(&sink); // after the store: dropped before it
        let held = if on { sink.opened() } else { last };
        store.commit()?; // what the open applied: the first point of the uploader holds it
        crate::testing::step("after-open");

        // 4.
        let up = self.attach_with(&store, Some(row.clone()))?;
        let status = up.status();
        if !on && plant("off-before-the-manifest") {
            row.empty(last)?;
        }
        if (held > last || first || !on) && !plant("start-fence-before-manifest") {
            // The uploader sends the commit of the open at once, and tries for ever (and says so).
            while status.in_bucket_up_to() < held {
                if let Some(why) = status.stopped() {
                    return Err(why.into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        crate::testing::step("after-upload");

        // 5. and 6.
        let writer = taker.start(if on { held } else { status.in_bucket_up_to() })?;
        crate::testing::step("after-start");
        if on {
            sink.release(writer)?;
            status.log_is(sink.clone());
        } else {
            row.empty(status.in_bucket_up_to())?;
            status.log_is_empty();
            eprintln!("magpie-server: {}: --s3-ack bucket was on before, and is off now. Every write that it answered is in the store.", bucket.url);
        }
        guard.done();
        Ok((store, up))
    }

    fn about(&self, e: crate::row::Error) -> Box<dyn std::error::Error + Send + Sync> {
        use crate::row::Error;
        match e {
            Error::Damaged { .. } => format!("{}: {e}. The log of --s3-ack bucket has a gap or damage, and a start that went on would lose writes in silence: it stops. Nothing was changed in the folder. Did something delete or change objects under {}/ (a lifecycle rule, a person)? What to do: 'A damaged log' on the page 'S3 with the server' of the docs.", self.bucket.url, crate::row::FOLDER).into(),
            Error::Fenced { .. } => format!("{}: {e}. This start gives up: only one writer can have the store", self.bucket.url).into(),
            e => format!("{}: {e}", self.bucket.url).into(),
        }
    }

    fn not_opened(&self, e: magpiedb::Error, last: u64) -> Box<dyn std::error::Error + Send + Sync> {
        let show = self.dir.display();
        format!("cannot open store {show}: {e} (The bucket holds the writes up to {last}: when the write log of this folder is damaged, start with an empty --dir.)").into()
    }
}

/// A start that stops: the store closes, and a `keep` that waits for the start fence would hold it for ever.
struct FailOnDrop<'a>(&'a RowSink);

impl FailOnDrop<'_> {
    fn done(self) {
        std::mem::forget(self);
    }
}

impl Drop for FailOnDrop<'_> {
    fn drop(&mut self) {
        self.0.fail("the start of the writer stopped");
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::Ordering::Relaxed;

    use object_store::path::Path as Key;
    use object_store::ObjectStoreExt;

    use super::*;
    use crate::testing::Faulty;
    use crate::wal::tests::record;
    use crate::{prepare, wal, NotInBucket, WriterOptions, LOG_FORMAT, MANIFEST_FORMAT};

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Dir {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let d = std::env::temp_dir().join(format!("magpie-start-{tag}-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            let _ = std::fs::remove_dir_all(&d);
            Dir(d)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Commits by itself go to the bucket only at a start and at a stop: every other write is in the log alone.
    fn opts(ack: Ack) -> WriterOptions {
        WriterOptions { ack, linger: Duration::from_millis(5), upload_interval: Duration::from_secs(3600), lease: Duration::from_secs(7200), take_over: true, ..Default::default() }
    }

    fn start(bucket: &Arc<Bucket>, dir: &Dir, ack: Ack) -> Res<(Store, Uploader)> {
        prepare(bucket, &dir.0, opts(ack))?.open(Options { durability: magpiedb::Durability::Os, ..Default::default() })
    }

    use crate::Bucket;

    fn write(store: &Store, from: i64, to: i64) {
        for i in from..=to {
            store.write([magpiedb::Span::new(format!("t{i}"), "r", "agent_run", i)]).unwrap();
        }
    }

    fn traces(store: &Store) -> u64 {
        store.commit().unwrap();
        store.trace_count()
    }

    /// The heads of the row.
    fn row(bucket: &Arc<Bucket>) -> Vec<wal::Kind> {
        let row = Row::new(bucket);
        row.heads(&row.numbers().unwrap()).unwrap().into_values().map(|h| h.kind).collect()
    }

    /// The writer ends, and no manifest of its last commits gets into the bucket.
    fn end(s3: &Faulty, store: Store, up: Uploader) {
        s3.refuse(|key| key.starts_with("manifest/"));
        store.close().unwrap();
        assert!(up.finish().is_err());
        s3.refuse(|_| false);
    }

    #[test]
    fn a_new_folder_has_every_answered_write_and_the_writer_before_answers_none() {
        let (_, bucket) = Faulty::bucket();
        let (a, b, c) = (Dir::new("a"), Dir::new("b"), Dir::new("c"));
        let (first, _up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&first, 1, 9);
        assert_eq!(bucket.newest().unwrap().unwrap().0.wal_seq, 0, "the writes are in the log alone");
        // The folder of the first one is lost, and the process still runs.
        let (second, up) = start(&bucket, &b, Ack::Bucket).unwrap();
        assert_eq!(traces(&second), 9);
        assert!(first.write([magpiedb::Span::new("late", "r", "agent_run", 1)]).is_err(), "a writer that was replaced answered a write");
        write(&second, 10, 12);
        assert!(up.status().failed().is_none());
        let (third, _) = start(&bucket, &c, Ack::Bucket).unwrap();
        assert_eq!(traces(&third), 12);
    }

    #[test]
    fn the_same_folder_goes_on_with_its_own_log() {
        let (s3, bucket) = Faulty::bucket();
        let a = Dir::new("own");
        for round in 0..3 {
            let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
            assert_eq!(traces(&store), round * 4);
            write(&store, round as i64 * 4 + 1, round as i64 * 4 + 4);
            if round == 1 {
                store.close().unwrap();
                up.finish().unwrap();
            } else {
                end(&s3, store, up);
            }
        }
        // The disk lost the end of its log, and the bucket did not: the folder as it was before the last start, with the
        // note of that start. (A copy of a folder at rest: an open store takes files away while it is copied.)
        let before = Dir::new("own-before");
        copy(&a.0, &before.0);
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 13, 15);
        end(&s3, store, up);
        std::fs::copy(a.0.join("s3-writer.json"), before.0.join("s3-writer.json")).unwrap();
        std::fs::remove_dir_all(&a.0).unwrap();
        std::fs::rename(&before.0, &a.0).unwrap();
        let (store, _) = start(&bucket, &a, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 15);
    }

    #[test]
    fn a_start_with_the_option_off_takes_every_write_of_the_log_and_empties_it() {
        let (s3, bucket) = Faulty::bucket();
        let (a, b, c) = (Dir::new("on"), Dir::new("off"), Dir::new("again"));
        let (on, _up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&on, 1, 5);
        assert_eq!(bucket.newest().unwrap().unwrap().0.format, LOG_FORMAT);
        assert!(log_of(&a).is_some(), "a start of this folder with no bucket is told where the rest can be");
        let (off, up) = start(&bucket, &b, Ack::Disk).unwrap();
        assert_eq!(traces(&off), 5);
        assert!(!row(&bucket).contains(&wal::Kind::Records), "records of the log were left behind");
        write(&off, 6, 7);
        off.close().unwrap();
        up.finish().unwrap();
        assert_eq!(bucket.newest().unwrap().unwrap().0.format, MANIFEST_FORMAT, "an older build may start again");
        assert!(log_of(&b).is_none());
        // And on again, on the same folder and on a new one.
        let (on, up) = start(&bucket, &b, Ack::Bucket).unwrap();
        write(&on, 8, 9);
        end(&s3, on, up);
        let (on, _) = start(&bucket, &c, Ack::Bucket).unwrap();
        assert_eq!(traces(&on), 9);
    }

    /// No cleanup of the log comes after that start, so it takes more objects than one cleanup looks at. The text of a trace
    /// that is deleted later would stay in the bucket.
    #[test]
    fn a_start_with_the_option_off_empties_a_long_log() {
        let (_, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("long"), Dir::new("long-off"));
        let often = WriterOptions { upload_interval: Duration::from_millis(1), linger: Duration::ZERO, ..opts(Ack::Bucket) };
        let (on, up) = prepare(&bucket, &a.0, often).unwrap().open(Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
        let n = 3 * crate::row::HEADS_PER_CLEANUP;
        write(&on, 1, n as i64);
        on.close().unwrap();
        up.finish().unwrap(); // the newest manifest holds every write: the next start reads the end of the log only
        let records = || row(&bucket).iter().filter(|k| **k == wal::Kind::Records).count();
        assert!(records() > n - 5, "the test needs a long log: {}", records());
        let (off, _up) = start(&bucket, &b, Ack::Disk).unwrap();
        assert_eq!((traces(&off), records()), (n as u64, 0), "records of the log were left behind");
    }

    /// The folder can lack answered writes (a power cut), and only its own bucket has them. A bucket with no store does not
    /// take it as a new store in silence.
    #[test]
    fn a_folder_of_the_option_does_not_go_to_another_bucket_without_its_log() {
        let (s3, bucket) = Faulty::bucket();
        let a = Dir::new("moved");
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 1, 3);
        end(&s3, store, up);
        let (_, mut other) = Faulty::bucket();
        Arc::get_mut(&mut other).unwrap().url = "s3://another".into();
        for ack in [Ack::Disk, Ack::Bucket] {
            let why = start(&other, &a, ack).err().expect("the folder became a new store in another bucket").to_string();
            assert!(why.contains("--s3-ack disk") && why.contains(&bucket.url), "{why}");
        }
        assert!(other.newest().unwrap().is_none() && row(&other).is_empty(), "the refused start wrote to the other bucket");
        // The way that the text names.
        let (store, up) = start(&bucket, &a, Ack::Disk).unwrap();
        store.close().unwrap();
        up.finish().unwrap();
        let (store, _up) = start(&other, &a, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 3);
    }

    /// The start that turns the option on makes two manifests. It is paused between them, another writer takes the store
    /// meanwhile, and the cleanup of that writer deletes the number that the second one wants. A create of it works, and
    /// takes nothing.
    #[test]
    fn a_start_paused_between_its_two_claims_does_not_take_a_number_that_was_cleaned() {
        let (s3, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("claims"), Dir::new("claims-paused"));
        let (off, up) = start(&bucket, &a, Ack::Disk).unwrap();
        write(&off, 1, 2);
        off.close().unwrap();
        up.finish().unwrap();
        let newest = bucket.newest().unwrap().unwrap().0;
        let second = newest.n + 2;
        let inner = s3.inner.clone();
        s3.refuse(move |key| {
            if key == format!("manifest/{second:020}.json") {
                let later = crate::Manifest { n: second + 3, writer_epoch: newest.writer_epoch + 2, writer_id: "later".into(), ..newest.clone() };
                let at = Key::from(format!("manifest/{:020}.json", later.n));
                futures::executor::block_on(inner.put(&at, serde_json::to_vec(&later).unwrap().into())).unwrap();
            }
            false
        });
        let why = prepare(&bucket, &b.0, opts(Ack::Bucket)).err().expect("the start took a number that was cleaned").to_string();
        assert!(why.contains("another writer took"), "{why}");
    }

    /// The server stops in the moment after that start: the last manifest says that the log is empty all the same.
    #[test]
    fn a_stop_right_after_the_option_was_turned_off_still_says_so() {
        for _ in 0..5 {
            let (_, bucket) = Faulty::bucket();
            let (a, b) = (Dir::new("on"), Dir::new("off"));
            let (on, _up) = start(&bucket, &a, Ack::Bucket).unwrap();
            write(&on, 1, 2);
            let (off, up) = start(&bucket, &b, Ack::Disk).unwrap();
            off.close().unwrap();
            up.finish().unwrap();
            assert_eq!(bucket.newest().unwrap().unwrap().0.format, MANIFEST_FORMAT);
        }
    }

    fn log_of(d: &Dir) -> Option<String> {
        crate::log_of_the_bucket(&d.0)
    }

    #[test]
    fn the_first_start_with_the_option_brings_the_writes_that_only_the_disk_has() {
        // A store with a bucket, and one that never had one: both with writes that no manifest holds.
        for had_a_bucket in [true, false] {
            let (s3, bucket) = Faulty::bucket();
            let dir = Dir::new("local");
            if had_a_bucket {
                let (store, up) = start(&bucket, &dir, Ack::Disk).unwrap();
                write(&store, 1, 6);
                end(&s3, store, up);
            } else {
                write(&Store::open(&dir.0, Options::default()).unwrap(), 1, 6);
            }
            let (store, _up) = start(&bucket, &dir, Ack::Bucket).unwrap();
            write(&store, 7, 8);
            let c = Dir::new("next");
            let (next, _) = start(&bucket, &c, Ack::Bucket).unwrap();
            assert_eq!(traces(&next), 8, "had a bucket: {had_a_bucket}");
        }
    }

    #[test]
    fn attach_alone_refuses_a_bucket_with_a_log() {
        let (_, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("a"), Dir::new("b"));
        drop(start(&bucket, &a, Ack::Bucket).unwrap());
        let p = prepare(&bucket, &b.0, opts(Ack::Disk)).unwrap();
        // The folder is a download that lacks the log: it does not open at all.
        assert!(Store::open(&b.0, Options::default()).is_err());
        let elsewhere = Dir::new("c");
        let store = Store::open(&elsewhere.0, Options::default()).unwrap();
        assert!(p.attach(&store).err().unwrap().to_string().contains("Prepared::open"));
    }

    /// A commit that comes while an upload runs is in no manifest yet. The cleanup after that upload goes by the manifest,
    /// not by the newest commit of the store.
    #[test]
    fn the_cleanup_leaves_the_records_that_no_manifest_holds() {
        let (s3, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("a"), Dir::new("b"));
        let often = WriterOptions { upload_interval: Duration::from_millis(1), gc_interval: Duration::ZERO, gc_grace: Duration::ZERO, ..opts(Ack::Bucket) };
        let (store, up) = prepare(&bucket, &a.0, often).unwrap().open(Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
        let until = |what: &str, ok: &dyn Fn() -> bool| {
            let end = std::time::Instant::now() + Duration::from_secs(60);
            while !ok() {
                assert!(std::time::Instant::now() < end, "waited for: {what}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let newest = || bucket.newest().unwrap().unwrap().0;
        up.wait_uploaded(Duration::from_secs(60)).unwrap(); // no commit waits, so no manifest comes by itself
        // One more manifest, which takes a while, and none after it.
        let last = format!("manifest/{:020}.json", newest().n + 1);
        s3.refuse(move |key| key.starts_with("manifest/") && key > last.as_str());
        *s3.slow.lock().unwrap() = Some(".json");
        write(&store, 1, 1);
        store.commit().unwrap();
        until("the manifest on its way", &|| s3.slow_begun.load(Relaxed));
        write(&store, 2, 6);
        store.commit().unwrap();
        until("that manifest", &|| newest().wal_seq == 1);
        // The cleanup runs right after it, before the uploader sees that it must end.
        end(&s3, store, up);
        let (next, _) = start(&bucket, &b, Ack::Bucket).unwrap();
        assert_eq!(traces(&next), 6);
    }

    #[test]
    fn a_restore_has_the_writes_of_the_log() {
        let (_, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("a"), Dir::new("copy"));
        let (store, _up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 1, 4);
        let (m, _) = bucket.newest().unwrap().unwrap();
        crate::restore(&bucket, &b.0, &m).unwrap();
        assert_eq!(traces(&Store::open(&b.0, Options::default()).unwrap()), 4);
        assert!(log_of(&b).is_none(), "a copy is a store of its own");
        // It took nothing from the writer. A writer does not start on the copy: it says so, and changes nothing.
        write(&store, 5, 5);
        assert!(start(&bucket, &b, Ack::Bucket).err().unwrap().to_string().contains("--s3-ack bucket is in the bucket"));
    }

    /// A delete is two records: the delete, and what came of it. A writer that was killed between them leaves the first
    /// one alone, and the open of the next one adds the second. The sink takes it before the start fence, or the start
    /// waits for itself for ever.
    #[test]
    fn an_open_that_adds_a_record_does_not_wait_for_the_fence() {
        let (s3, bucket) = Faulty::bucket();
        let (a, b, c) = (Dir::new("a"), Dir::new("b"), Dir::new("c"));
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        let id = up.status().writer_id.clone();
        store.close().unwrap();
        up.finish().unwrap();
        let mut span = serde_json::to_value(magpiedb::Span::new("gone", "r", "agent_run", 1)).unwrap();
        span["input"] = "a text".into();
        let filter = serde_json::to_value(magpiedb::DeleteTraces::TraceIds(vec!["gone".into()])).unwrap();
        let records = [serde_json::json!({"Spans": {"replace": false, "spans": [span]}}), serde_json::json!({"Delete": filter})];
        let bytes: Vec<u8> = (1u64..).zip(&records).flat_map(|(n, r)| record(n, r.to_string().as_bytes())).collect();
        let key = Key::from(format!("{}/{:020}.log", crate::row::FOLDER, 3));
        futures::executor::block_on(s3.inner.put(&key, wal::encode_records(1, &id, &bytes).unwrap().into())).unwrap();

        let (done, ended) = std::sync::mpsc::channel();
        let (bucket2, dir) = (bucket.clone(), b.0.clone());
        std::thread::spawn(move || {
            let _ = done.send(start(&bucket2, &Dir(dir), Ack::Bucket).map_err(|e| e.to_string()));
        });
        let (store, _up) = ended.recv_timeout(Duration::from_secs(20)).expect("the start waits for itself").unwrap();
        assert_eq!(traces(&store), 0);
        // The added record is below a manifest, and the log goes on after it.
        assert!(bucket.newest().unwrap().unwrap().0.wal_seq >= 3);
        write(&store, 1, 2);
        let (next, _) = start(&bucket, &c, Ack::Bucket).unwrap();
        assert_eq!(traces(&next), 2);
    }

    fn copy(from: &std::path::Path, to: &std::path::Path) {
        assert!(std::process::Command::new("cp").arg("-R").args([from, to]).status().unwrap().success());
    }

    /// A kill between the two commits of one commit (the traces index is first). The next open finishes a delete that was
    /// cut there, and takes a write back. The delete keeps its record number, and its record is in no object of the row:
    /// nobody was told that it was done. The start must go on from the number that the store has.
    #[test]
    fn a_start_goes_on_after_a_commit_that_was_cut_between_the_two_indexes() {
        for (what, holds) in [("write", 5), ("delete", 4)] {
            let (s3, bucket) = Faulty::bucket();
            let (dir, before) = (Dir::new("half"), Dir::new("half-before"));
            let (store, up) = start(&bucket, &dir, Ack::Bucket).unwrap();
            write(&store, 1, 5);
            end(&s3, store, up);
            // One more change that is on this disk alone.
            let live = internals::live_folder(&dir.0).unwrap();
            copy(&live, &before.0);
            let store = Store::open(&dir.0, Options::default()).unwrap();
            match what {
                "write" => write(&store, 9, 9),
                _ => assert_eq!(store.delete_traces(&magpiedb::DeleteTraces::TraceIds(vec!["t1".into()])).unwrap().traces_deleted, 1),
            }
            store.close().unwrap();
            // The cut: the traces index of after, the span index of before.
            let files = |d: &std::path::Path| std::fs::read_dir(d).unwrap().flatten().filter(|e| e.file_type().unwrap().is_file()).map(|e| e.path()).collect::<Vec<_>>();
            files(&live).iter().for_each(|f| std::fs::remove_file(f).unwrap());
            files(&before.0).iter().for_each(|f| assert!(std::fs::copy(f, live.join(f.file_name().unwrap())).is_ok()));
            let (store, _up) = start(&bucket, &dir, Ack::Bucket).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(traces(&store), holds, "{what}");
            write(&store, 20, 20);
            let next = Dir::new("half-next");
            let (store, _up) = start(&bucket, &next, Ack::Bucket).unwrap_or_else(|e| panic!("{what}, on an empty folder: {e}"));
            assert_eq!(traces(&store), holds + 1, "{what}, on an empty folder");
        }
    }

    #[test]
    fn a_start_whose_manifest_does_not_get_into_the_bucket_answers_no_write() {
        let (s3, bucket) = Faulty::bucket();
        let a = Dir::new("a");
        let store = Store::open(&a.0, Options::default()).unwrap();
        write(&store, 1, 3);
        drop(store);
        // Manifest 1 must hold these three before the start fence.
        s3.refuse(|key| key.starts_with("manifest/"));
        assert!(start(&bucket, &a, Ack::Bucket).is_err());
        s3.refuse(|_| false);
        assert!(!row(&bucket).contains(&wal::Kind::Start), "the log goes on from a record that no manifest holds");
        assert_eq!(traces(&start(&bucket, &a, Ack::Bucket).unwrap().0), 3);
    }

    #[test]
    fn the_cleanup_takes_the_records_that_the_kept_manifests_hold() {
        let (_, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("a"), Dir::new("b"));
        let o = WriterOptions { upload_interval: Duration::from_millis(10), gc_interval: Duration::from_millis(10), gc_grace: Duration::from_millis(50), lease: Duration::from_millis(100), ..opts(Ack::Bucket) };
        let (store, up) = prepare(&bucket, &a.0, o).unwrap().open(Options::default()).unwrap();
        let before = std::time::Instant::now();
        let mut n = 0;
        while up.status().gc_runs.load(std::sync::atomic::Ordering::Relaxed) < 5 || n < 40 {
            n += 1;
            write(&store, n, n);
            store.commit().unwrap();
            assert!(before.elapsed() < Duration::from_secs(60));
        }
        store.commit().unwrap();
        up.wait_uploaded(Duration::from_secs(20)).unwrap();
        while row(&bucket).iter().filter(|k| **k == wal::Kind::Records).count() > 1 {
            assert!(before.elapsed() < Duration::from_secs(60), "the cleanup leaves records that every manifest holds");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(row(&bucket)[..2], [wal::Kind::Close, wal::Kind::Start], "a fence stays for ever");
        store.close().unwrap();
        up.finish().unwrap();
        let (next, _) = start(&bucket, &b, Ack::Bucket).unwrap();
        assert_eq!(traces(&next), n as u64);
    }

    #[test]
    fn a_wait_for_a_manifest_ends_when_another_writer_has_the_store() {
        let (_, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("a"), Dir::new("b"));
        let o = WriterOptions { upload_interval: Duration::from_millis(10), ..opts(Ack::Bucket) };
        let (store, up) = prepare(&bucket, &a.0, o).unwrap().open(Options::default()).unwrap();
        write(&store, 1, 1);
        let _second = start(&bucket, &b, Ack::Bucket).unwrap();
        store.commit().unwrap();
        assert!(matches!(up.wait_uploaded(Duration::from_secs(20)), Err(NotInBucket::Fenced(why)) if why.contains("Every write that it answered is in the bucket")));
        assert!(up.status().failed().is_some());
    }

    fn records_in(bucket: &Arc<Bucket>) -> usize {
        row(bucket).iter().filter(|k| **k == wal::Kind::Records).count()
    }

    fn open_in(bucket: &Arc<Bucket>, dir: &std::path::Path, ack: Ack) -> Res<(Store, Uploader)> {
        prepare(bucket, dir, opts(ack))?.open(Options { durability: magpiedb::Durability::Os, ..Default::default() })
    }

    /// One object of the log is gone, above the newest manifest: no start goes on, not even the one of the folder that has
    /// every write. Then the two ways out that docs-site/reference/server-s3.mdx ("A damaged log") gives to a person.
    #[test]
    fn a_damaged_log_stops_every_start_and_the_steps_of_the_page_end_it() {
        let (s3, bucket) = Faulty::bucket();
        let (a, b, copied) = (Dir::new("hole"), Dir::new("hole-empty"), Dir::new("hole-copy"));
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 1, 5);
        end(&s3, store, up);
        let delete = |n: u64| futures::executor::block_on(s3.inner.delete(&Key::from(format!("{}/{n:020}.log", crate::row::FOLDER)))).unwrap();
        let numbers = Row::new(&bucket).numbers().unwrap();
        let gone = numbers[numbers.len() - 2];
        delete(gone);
        for (dir, ack) in [(&a, Ack::Bucket), (&a, Ack::Disk), (&b, Ack::Bucket), (&b, Ack::Disk)] {
            let why = start(&bucket, dir, ack).err().expect("a start went on over a hole").to_string();
            assert!(why.contains("gap or damage") && why.contains(&format!("log object {gone} ")), "{why}");
        }
        // With the folder of the last writer: a copy of it, without its note, goes to a new prefix. It has every write.
        copy(&a.0, &copied.0);
        std::fs::remove_file(copied.0.join("s3-writer.json")).unwrap();
        let (_, mut new_prefix) = Faulty::bucket();
        Arc::get_mut(&mut new_prefix).unwrap().url = "s3://in-memory/new".into();
        let (store, _up) = start(&new_prefix, &copied, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 5);
        // With no folder: the object that the message names and all above it go. The writes below it are in the store.
        Row::new(&bucket).numbers().unwrap().into_iter().filter(|n| *n >= gone).for_each(delete);
        let (store, _up) = start(&bucket, &b, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 3);
        write(&store, 6, 6);
    }

    /// A folder whose writer was replaced, with a record in its own log that never got into the bucket (the
    /// process ended between its local log and the PUT). The next writer gave the same record numbers to other writes.
    /// A start of the old folder must never go on with its own log: it is refused, or it has what the bucket has.
    #[test]
    fn a_folder_whose_writer_was_replaced_does_not_go_on_with_its_own_log() {
        for the_next_one_uploads in [false, true] {
            let (s3, bucket) = Faulty::bucket();
            let (a, b, c) = (Dir::new("old"), Dir::new("new"), Dir::new("after"));
            let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
            write(&store, 1, 3);
            end(&s3, store, up);
            let alone = Store::open(&a.0, Options::default()).unwrap();
            write(&alone, 100, 100);
            alone.close().unwrap();
            let (store, up) = start(&bucket, &b, Ack::Bucket).unwrap();
            assert_eq!(traces(&store), 3);
            write(&store, 4, 5);
            if the_next_one_uploads {
                store.close().unwrap();
                up.finish().unwrap();
            } else {
                end(&s3, store, up);
            }
            let mut extra = 0;
            match start(&bucket, &a, Ack::Bucket) {
                Err(e) => assert!(e.to_string().contains("empty --dir"), "uploads: {the_next_one_uploads}: {e}"),
                Ok((store, up)) => {
                    extra = traces(&store) - 5; // panics below 5: answered writes are missing
                    store.close().unwrap();
                    up.finish().unwrap();
                }
            }
            let (store, _up) = start(&bucket, &c, Ack::Bucket).unwrap();
            assert_eq!(traces(&store), 5 + extra, "uploads: {the_next_one_uploads}");
        }
    }

    /// The same folder, when the server before stopped with everything uploaded: it holds nothing of its own, so
    /// it catches up from the bucket and from the log.
    #[test]
    fn a_folder_with_nothing_of_its_own_catches_up_after_another_writer() {
        let (s3, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("idle"), Dir::new("idle-other"));
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 1, 3);
        store.close().unwrap();
        up.finish().unwrap();
        let (store, up) = start(&bucket, &b, Ack::Bucket).unwrap();
        write(&store, 4, 5);
        end(&s3, store, up);
        let (store, _up) = start(&bucket, &a, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 5);
    }

    /// A disk that was put back to an older state (a snapshot of the volume), with the note of that time. The
    /// bucket has a later manifest of this folder's writer, and writes after it that the log alone has.
    #[test]
    fn an_older_copy_of_the_folder_has_every_answered_write() {
        let (s3, bucket) = Faulty::bucket();
        let (a, snapshot, c) = (Dir::new("snap"), Dir::new("snap-copy"), Dir::new("snap-next"));
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 1, 4);
        store.close().unwrap();
        up.finish().unwrap();
        copy(&a.0, &snapshot.0);
        let often = WriterOptions { upload_interval: Duration::from_millis(1), ..opts(Ack::Bucket) };
        let (store, up) = prepare(&bucket, &a.0, often).unwrap().open(Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
        write(&store, 5, 6);
        store.commit().unwrap();
        up.wait_uploaded(Duration::from_secs(60)).unwrap();
        s3.refuse(|key| key.starts_with("manifest/")); // from here on the log alone has the writes
        write(&store, 7, 8);
        end(&s3, store, up);
        assert!(bucket.newest().unwrap().unwrap().0.wal_seq < 8, "the test needs writes that the log alone has");
        std::fs::remove_dir_all(&a.0).unwrap();
        std::fs::rename(&snapshot.0, &a.0).unwrap();
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 8);
        write(&store, 9, 9);
        end(&s3, store, up);
        let (store, _up) = start(&bucket, &c, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 9);
    }

    /// A record that the local log has and the bucket lacks (the process ended between the two): the next start
    /// of the folder keeps it, puts it below a manifest, and the log goes on after it.
    #[test]
    fn a_record_that_only_the_local_log_has_is_below_a_manifest_before_the_log_goes_on() {
        let (s3, bucket) = Faulty::bucket();
        let (a, c) = (Dir::new("ahead"), Dir::new("ahead-next"));
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 1, 3);
        end(&s3, store, up);
        let alone = Store::open(&a.0, Options::default()).unwrap();
        write(&alone, 100, 100);
        alone.close().unwrap();
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 4);
        assert!(bucket.newest().unwrap().unwrap().0.wal_seq >= 4, "the log goes on from a record that no manifest holds");
        write(&store, 5, 6);
        end(&s3, store, up);
        let (store, _up) = start(&bucket, &c, Ack::Bucket).unwrap();
        assert_eq!(traces(&store), 6);
    }

    /// The start that turns the option off, while no manifest gets into the bucket: it does not go on, it deletes
    /// nothing of the log, and it ends well when the bucket takes manifests again.
    #[test]
    fn the_option_is_not_turned_off_before_a_manifest_holds_the_log() {
        let (s3, bucket) = Faulty::bucket();
        let (a, b, c) = (Dir::new("drain"), Dir::new("drain-off"), Dir::new("drain-on"));
        let (store, up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&store, 1, 5);
        end(&s3, store, up);
        let before = records_in(&bucket);
        assert!(before >= 1);
        // The claim of the next start gets through, and no manifest after it.
        let claim = format!("manifest/{:020}.json", bucket.newest().unwrap().unwrap().0.n + 1);
        s3.refuse(move |key| key.starts_with("manifest/") && key > claim.as_str());
        let (done, ended) = std::sync::mpsc::channel();
        let (bucket2, dir) = (bucket.clone(), b.0.clone());
        std::thread::spawn(move || {
            let _ = done.send(open_in(&bucket2, &dir, Ack::Disk).map_err(|e| e.to_string()));
        });
        assert!(ended.recv_timeout(Duration::from_secs(3)).is_err(), "the start went on with no manifest that holds the log");
        assert_eq!(records_in(&bucket), before, "records of the log were deleted before a manifest held them");
        assert_eq!(bucket.newest().unwrap().unwrap().0.format, LOG_FORMAT);
        // A start with the option on, on an empty folder, at this moment: it has every write (and takes the store).
        s3.refuse(|_| false);
        let (on, up) = start(&bucket, &c, Ack::Bucket).unwrap();
        assert_eq!(traces(&on), 5);
        write(&on, 6, 6);
        end(&s3, on, up);
        // The start that was on its way lost the store, or it ended first: both are fine, and nothing is lost.
        let _ = ended.recv_timeout(Duration::from_secs(30)).expect("the start with the option off hangs");
        let last = Dir::new("drain-last");
        let (off, _up) = start(&bucket, &last, Ack::Disk).unwrap();
        assert_eq!(traces(&off), 6);
        assert_eq!(records_in(&bucket), 0);
    }

    /// A start with the option off stops the writer before it as a start with the option on does.
    #[test]
    fn the_writer_before_answers_nothing_after_a_start_with_the_option_off() {
        let (_, bucket) = Faulty::bucket();
        let (a, b, c) = (Dir::new("was-on"), Dir::new("now-off"), Dir::new("on-again"));
        let (first, _up) = start(&bucket, &a, Ack::Bucket).unwrap();
        write(&first, 1, 4);
        let (off, up) = start(&bucket, &b, Ack::Disk).unwrap();
        assert_eq!(traces(&off), 4);
        assert!(first.write([magpiedb::Span::new("late", "r", "agent_run", 1)]).is_err(), "a writer that was replaced answered a write");
        write(&off, 5, 6);
        off.close().unwrap();
        up.finish().unwrap();
        let (on, _up) = start(&bucket, &c, Ack::Bucket).unwrap();
        assert_eq!(traces(&on), 6);
    }

    /// A records object goes when EVERY kept manifest holds its records, not when the newest one does. A copy made
    /// from an older manifest that the cleanup still keeps has every write: the cleanup may not go by the newest one.
    #[test]
    fn the_cleanup_keeps_the_records_that_an_older_kept_manifest_lacks() {
        let (_, bucket) = Faulty::bucket();
        let (a, b) = (Dir::new("kept"), Dir::new("kept-copy"));
        let o = WriterOptions { upload_interval: Duration::from_millis(1), gc_interval: Duration::ZERO, gc_grace: Duration::from_secs(3600), ..opts(Ack::Bucket) };
        let (store, up) = prepare(&bucket, &a.0, o).unwrap().open(Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
        let upload = |from: i64, to: i64| {
            write(&store, from, to);
            store.commit().unwrap();
            up.wait_uploaded(Duration::from_secs(60)).unwrap()
        };
        let older = upload(1, 3);
        upload(4, 6);
        // Two more uploads, each with a cleanup after it: the second one starts after the first cleanup has ended.
        for n in [7, 8] {
            let runs = up.status().gc_runs.load(Relaxed);
            upload(n, n);
            let end = std::time::Instant::now() + Duration::from_secs(60);
            while up.status().gc_runs.load(Relaxed) == runs {
                assert!(std::time::Instant::now() < end, "no cleanup ran");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let m = bucket.manifest(older.manifest).unwrap();
        assert_eq!(m.wal_seq, 3);
        crate::restore(&bucket, &b.0, &m).unwrap();
        assert_eq!(traces(&Store::open(&b.0, Options::default()).unwrap()), 8);
    }

    /// A bucket that answers at once, and writers that never pause: one log object for each linger and no more.
    #[test]
    fn one_log_object_for_each_linger_and_no_more() {
        let (_, bucket) = Faulty::bucket();
        let a = Dir::new("linger");
        let o = WriterOptions { linger: Duration::from_millis(100), ..opts(Ack::Bucket) };
        let (store, _up) = prepare(&bucket, &a.0, o).unwrap().open(Options { durability: magpiedb::Durability::Os, ..Default::default() }).unwrap();
        let (before, t) = (records_in(&bucket), std::time::Instant::now());
        std::thread::scope(|scope| {
            for k in 0..8 {
                let store = &store;
                scope.spawn(move || {
                    let mut i = 0;
                    while t.elapsed() < Duration::from_secs(1) {
                        i += 1;
                        store.write([magpiedb::Span::new(format!("k{k}-{i}"), "r", "agent_run", i)]).unwrap();
                    }
                });
            }
        });
        let (took, objects) = (t.elapsed().as_secs_f64(), records_in(&bucket) - before);
        assert!(objects >= 3, "{objects} log objects: the test tests nothing");
        assert!(objects as f64 <= took / 0.1 + 2.0, "{objects} log objects in {took} s, with 100 ms between the starts of two");
    }
}
