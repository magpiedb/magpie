//! The write log: what was accepted but is not yet in a commit.
//!
//! A write is appended here before `write` returns. Each record has a number that only goes up. A commit stores the
//! number of the last record it holds. On open, records with a higher number are applied again. A record is never
//! applied twice: the commit and its number are one atomic step.
//!
//! Files: `wal/<number of first record>.log`. Record: `len u32 | crc32 u32 | seq u64 | JSON`. A new file starts at
//! each commit, and files that a commit covers are deleted.

use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use serde::{Deserialize, Serialize};

use crate::{DeleteTraces, Result, Score, Span};

/// One accepted write.
#[derive(Serialize, Deserialize)]
pub(crate) enum Op {
    Spans { replace: bool, spans: Vec<Span> },
    Scores(Vec<Score>),
    DeleteTrace(String),
    /// `Store::drop_before`: every span that started before this time (ms, a whole hour) goes.
    DropBefore(i64),
    /// `Store::delete_traces`: every trace that this matches when the record's turn comes goes whole.
    Delete(DeleteTraces),
}

/// Borrowed form of `Op`, to write a record without cloning the spans. Must serialize exactly like `Op`.
#[derive(Serialize)]
pub(crate) enum OpRef<'a> {
    Spans { replace: bool, spans: &'a [Span] },
    Scores(&'a [Score]),
    DeleteTrace(&'a str),
    DropBefore(i64),
    Delete(&'a DeleteTraces),
}

/// One disk flush for all callers that arrive together.
///
/// A caller appends its record under the log's lock (fast), then comes here. The first one flushes the file,
/// without the log's lock, so others keep appending. Callers that arrive during a flush wait; the next flush
/// covers all of them at once. With one flush per call, 8 callers were no faster than 1 (FINDINGS F17).
#[derive(Default)]
pub(crate) struct Flusher {
    state: Mutex<FlushState>,
    done: Condvar,
}

#[derive(Default)]
struct FlushState {
    /// Every record up to this number is on disk.
    synced_seq: u64,
    flushing: bool,
}

impl Flusher {
    fn mark(&self, seq: u64) {
        let mut st = self.state.lock().unwrap();
        st.synced_seq = st.synced_seq.max(seq);
    }

    /// Returns when record `seq` is on disk.
    pub fn wait_synced(&self, seq: u64, wal: &Mutex<Wal>) -> Result<()> {
        let mut st = self.state.lock().unwrap();
        loop {
            if st.synced_seq >= seq {
                return Ok(());
            }
            if st.flushing {
                st = self.done.wait(st).unwrap();
                continue;
            }
            st.flushing = true;
            drop(st);
            // What is written so far, and the file it is in. A record in an older file is already on disk:
            // a file is flushed before the log moves on to the next one (`committed`).
            let (file, written) = {
                let w = wal.lock().unwrap();
                (w.file.clone(), w.next_seq - 1)
            };
            let res = file.sync_data();
            st = self.state.lock().unwrap();
            st.flushing = false;
            if res.is_ok() {
                st.synced_seq = st.synced_seq.max(written);
            }
            self.done.notify_all();
            res?;
        }
    }
}

pub(crate) struct Wal {
    dir: PathBuf,
    file: Arc<File>,
    pub(crate) flusher: Arc<Flusher>,
    /// (path, last record number in it) of files that are full but not yet covered by a commit.
    sealed: Vec<(PathBuf, u64)>,
    current: PathBuf,
    current_has_records: bool,
    next_seq: u64,
    sync: bool,
}

const HEADER: usize = 16;

/// The length of a record's JSON, as the header holds it. A batch that does not fit is refused before it is
/// appended: as a `u32` the length would wrap, and replay would take the record for damage.
fn record_len(json_bytes: usize) -> Result<u32> {
    u32::try_from(json_bytes).map_err(|_| {
        crate::Error::InvalidSpan(format!("a batch of {json_bytes} bytes of JSON is too large for one record of the write log (at most {} bytes): write it in parts", u32::MAX))
    })
}

fn file_for(dir: &Path, first_seq: u64) -> PathBuf {
    dir.join(format!("{first_seq:020}.log"))
}

impl Wal {
    /// Opens the log. Returns it with the records that the last commit (`committed_seq`) does not hold, in order.
    pub fn open(store_dir: &Path, committed_seq: u64, sync: bool) -> Result<(Wal, Vec<(u64, Op)>)> {
        let dir = store_dir.join("wal");
        fs::create_dir_all(&dir)?;
        let mut files: Vec<PathBuf> =
            fs::read_dir(&dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
        files.sort();
        let mut replay = Vec::new();
        let mut last_seq = committed_seq;
        'files: for path in &files {
            let mut left = fs::metadata(path)?.len();
            let mut r = BufReader::with_capacity(1 << 20, File::open(path)?);
            loop {
                let mut head = [0u8; HEADER];
                if r.read_exact(&mut head).is_err() {
                    break; // end of file, or a header cut by a crash
                }
                left = left.saturating_sub(HEADER as u64);
                let len = u32::from_le_bytes(head[0..4].try_into().unwrap()) as u64;
                let crc = u32::from_le_bytes(head[4..8].try_into().unwrap());
                let seq = u64::from_le_bytes(head[8..16].try_into().unwrap());
                // A record cut or damaged by a crash ends THIS file: it was the last thing written to it.
                // (A length larger than the rest of the file is damage too; never allocate for it.)
                // Later files are still read: after such a crash the store wrote on in a new file, and
                // the check below makes sure their records continue exactly where the good ones stopped.
                if len > left {
                    break;
                }
                let mut body = vec![0u8; len as usize];
                if r.read_exact(&mut body).is_err() || crc32fast::hash(&body) != crc {
                    break;
                }
                left -= len;
                if seq > committed_seq {
                    if seq != last_seq + 1 {
                        break 'files; // a gap: never apply records out of order
                    }
                    // The checksum is good, so this is not crash damage: the record's format is not this code's
                    // (a field of `Span` or `Score` renamed or removed). Skipping it would drop it and every
                    // accepted write after it, so refuse to open instead.
                    let op = serde_json::from_slice::<Op>(&body).map_err(|e| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("write log {}: record {seq} is whole but cannot be read ({e}); the store does not open, so that no accepted write is lost", path.display()),
                        )
                    })?;
                    replay.push((seq, op));
                    last_seq = seq;
                }
            }
        }
        // Start a new file for new records. An old file can have this very name (an empty file left by the
        // last run): it holds nothing we need, and it must not also be in the list of files to delete later,
        // or a commit would delete the file that new records are going into.
        let next_seq = last_seq + 1;
        let current = file_for(&dir, next_seq);
        crate::store::testing::hold(3);
        let file = Arc::new(OpenOptions::new().create(true).write(true).truncate(true).open(&current)?);
        let flusher = Arc::new(Flusher::default());
        flusher.mark(last_seq); // everything read back from the files is on disk
        let mut sealed = Vec::new();
        for p in files.into_iter().filter(|p| *p != current) {
            if replay.is_empty() {
                let _ = fs::remove_file(&p); // everything in it is in the last commit, or is damage
            } else {
                sealed.push((p, last_seq)); // kept until the replayed records are in a commit
            }
        }
        Ok((Wal { dir, file, flusher, sealed, current, current_has_records: false, next_seq, sync }, replay))
    }

    /// The bytes of a record, without its number. Done outside the log's lock: it is the slow part.
    pub fn encode(op: &OpRef<'_>) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; HEADER];
        serde_json::to_writer(&mut buf, op).map_err(std::io::Error::other)?;
        let (len, crc) = (record_len(buf.len() - HEADER)?, crc32fast::hash(&buf[HEADER..]));
        buf[0..4].copy_from_slice(&len.to_le_bytes());
        buf[4..8].copy_from_slice(&crc.to_le_bytes());
        Ok(buf)
    }

    /// Gives the next record number. With a record (`encode`), appends it to the file. It is NOT on disk yet:
    /// with `Durability::Disk` the caller then waits in `Flusher::wait_synced`, outside this lock.
    /// Without a record (durability off) only the number is used, so numbers stay in order.
    pub fn append(&mut self, record: Option<Vec<u8>>) -> Result<u64> {
        let seq = self.next_seq;
        if let Some(mut buf) = record {
            buf[8..16].copy_from_slice(&seq.to_le_bytes());
            (&*self.file).write_all(&buf)?;
            self.current_has_records = true;
        }
        self.next_seq += 1;
        Ok(seq)
    }

    /// Record numbers up to `seq` are in a commit: the next record gets a higher one.
    pub fn used_up_to(&mut self, seq: u64) {
        self.next_seq = self.next_seq.max(seq + 1);
    }

    /// Does a caller have to wait for a disk flush after `append`?
    pub fn sync(&self) -> bool {
        self.sync
    }

    /// Called when a commit that holds every record up to `committed_seq` is on disk: starts a new file and
    /// deletes the files that the commit covers.
    pub fn committed(&mut self, committed_seq: u64) -> Result<()> {
        if self.current_has_records {
            // Flush the file before leaving it: `Flusher` only flushes the current file.
            if self.sync {
                self.file.sync_data()?;
                self.flusher.mark(self.next_seq - 1);
            }
            let next = file_for(&self.dir, self.next_seq);
            self.file = Arc::new(OpenOptions::new().create(true).write(true).truncate(true).open(&next)?);
            let old = std::mem::replace(&mut self.current, next);
            self.sealed.push((old, self.next_seq - 1));
            self.current_has_records = false;
        }
        self.sealed.retain(|(path, last)| {
            if *last <= committed_seq {
                let _ = fs::remove_file(path);
                false
            } else {
                true
            }
        });
        Ok(())
    }

    pub fn bytes(&self) -> u64 {
        fs::read_dir(&self.dir).map_or(0, |d| d.filter_map(|e| e.ok()?.metadata().ok()).map(|m| m.len()).sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;

    /// Spans and scores refuse unknown JSON fields; the log must still read back what it wrote, every field and every
    /// bit of every number (`float_roundtrip`).
    #[test]
    fn record_reads_back_exactly() {
        let mut s = Span::new("t", "s", "k", 1_700_000_000_123);
        s.parent_span_id = Some("p".into());
        s.name = "n".into();
        s.model = Some("m".into());
        s.user_id = Some("u".into());
        s.session_id = Some("c".into());
        s.service = Some("svc".into());
        s.environment = Some("prod".into());
        s.tags = vec!["a".into(), "b".into()];
        s.ended_at = Some(1_700_000_000_456);
        s.input_tokens = u64::MAX / 2;
        s.output_tokens = 7;
        s.cost = Some(0.1 + 0.2);
        s.status = Status::Error;
        s.error = Some("boom".into());
        s.input = "in \u{2028} put".into();
        s.output = "out".into();
        s.attributes = Some(serde_json::json!({"x": {"y": 1.0000000000000002}, "z": [true, null]}));
        s.events = Some(serde_json::json!([{"name": "e"}]));
        let mut sc = Score::new("t", "q", 0.30000000000000004, 9);
        (sc.span_id, sc.label, sc.source, sc.comment) = (Some("s".into()), Some("l".into()), Some("src".into()), Some("c".into()));
        let spans = vec![s, Span::new("t", "s2", "k", 0)];
        let buf = Wal::encode(&OpRef::Spans { replace: true, spans: &spans }).unwrap();
        let Op::Spans { replace: true, spans: back } = serde_json::from_slice(&buf[HEADER..]).unwrap() else { panic!("not spans") };
        assert_eq!(back, spans);
        let buf = Wal::encode(&OpRef::Scores(std::slice::from_ref(&sc))).unwrap();
        let Op::Scores(back) = serde_json::from_slice(&buf[HEADER..]).unwrap() else { panic!("not scores") };
        assert_eq!(back, vec![sc]);
        let buf = Wal::encode(&OpRef::DropBefore(-7_200_000)).unwrap();
        assert!(matches!(serde_json::from_slice(&buf[HEADER..]).unwrap(), Op::DropBefore(-7_200_000)));
        // A delete by filter: the whole tree comes back (a filter writes `null` for what is not set, and reads it).
        let tree: DeleteTraces = serde_json::from_str(r#"{"filter": {"or": [{"userId": "u"}, {"anySpan": [{"text": {"words": "x y"}, "attributes": {"a.b": 1.5}}]}], "not": {"costNanos": {"min": 7}}}}"#).unwrap();
        for d in [tree, DeleteTraces::UserId("ü".into()), DeleteTraces::SessionId("s".into()), DeleteTraces::TraceIds(vec!["a".into(), "b".into()])] {
            let buf = Wal::encode(&OpRef::Delete(&d)).unwrap();
            let Op::Delete(back) = serde_json::from_slice(&buf[HEADER..]).unwrap() else { panic!("not a delete") };
            assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&d).unwrap());
        }

        let e = serde_json::from_str::<Span>(r#"{"traceId": "t", "spanId": "s", "kind": "k", "startedAt": 1, "inputToken": 5}"#).unwrap_err();
        assert!(e.to_string().contains("unknown field `inputToken`"), "{e}");
        let e = serde_json::from_str::<Score>(r#"{"traceId": "t", "name": "q", "value": 1, "at": 1, "comments": ""}"#).unwrap_err();
        assert!(e.to_string().contains("unknown field `comments`"), "{e}");
        // null = not set, also for fields that are not optional
        let s: Span = serde_json::from_str(r#"{"traceId": "t", "spanId": "s", "kind": "k", "startedAt": 1, "name": null, "tags": null, "inputTokens": null, "status": null, "input": null}"#).unwrap();
        assert_eq!(s, Span::new("t", "s", "k", 1));
    }

    /// A batch whose JSON does not fit the `u32` length of a record is refused before it is appended. Before, the
    /// length wrapped (4 GiB of JSON got the length 0): replay then read the record as damage and dropped it and
    /// every accepted write after it, without a word.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_record_too_long_for_its_length_field_is_refused() {
        assert_eq!(record_len(0).unwrap(), 0);
        assert_eq!(record_len(u32::MAX as usize).unwrap(), u32::MAX);
        for n in [u32::MAX as usize + 1, u32::MAX as usize + 17, usize::MAX] {
            let e = record_len(n).err().unwrap_or_else(|| panic!("{n} bytes must be refused")).to_string();
            assert!(e.contains("too large") && e.contains(&n.to_string()), "{e}");
        }
    }

    /// A whole record (good checksum) that does not parse is not crash damage. Open must fail and name it; before,
    /// replay stopped there without a word, and that record and every later one were lost.
    #[test]
    fn a_whole_record_that_cannot_be_read_stops_open() {
        let dir = std::env::temp_dir().join(format!("magpie-wal-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let spans = vec![Span::new("t", "s", "k", 1)];
        {
            let (mut wal, replay) = Wal::open(&dir, 0, false).unwrap();
            assert!(replay.is_empty());
            wal.append(Some(Wal::encode(&OpRef::Spans { replace: false, spans: &spans }).unwrap())).unwrap();
            let body = br#"{"Spans":{"replace":false,"spans":[{"traceId":"t","spanId":"s2","kind":"k","startedAt":1,"oldField":1}]}}"#;
            let mut bad = vec![0u8; HEADER];
            bad[0..4].copy_from_slice(&(body.len() as u32).to_le_bytes());
            bad[4..8].copy_from_slice(&crc32fast::hash(body).to_le_bytes());
            bad.extend_from_slice(body);
            wal.append(Some(bad)).unwrap();
            wal.append(Some(Wal::encode(&OpRef::Spans { replace: false, spans: &spans }).unwrap())).unwrap();
        }
        let e = Wal::open(&dir, 0, false).err().expect("open must fail").to_string();
        assert!(e.contains("record 2") && e.contains("oldField"), "{e}");
        // Records the last commit holds are not read again, so they cannot stop open.
        assert_eq!(Wal::open(&dir, 3, false).unwrap().1.len(), 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
