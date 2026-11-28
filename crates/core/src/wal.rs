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

use serde::{Deserialize, Serialize};

use crate::{Result, Score, Span};

/// One accepted write.
#[derive(Serialize, Deserialize)]
pub(crate) enum Op {
    Spans { replace: bool, spans: Vec<Span> },
    Scores(Vec<Score>),
    DeleteTrace(String),
}

/// Borrowed form of `Op`, to write a record without cloning the spans. Must serialize exactly like `Op`.
#[derive(Serialize)]
pub(crate) enum OpRef<'a> {
    Spans { replace: bool, spans: &'a [Span] },
    Scores(&'a [Score]),
    DeleteTrace(&'a str),
}

pub(crate) struct Wal {
    dir: PathBuf,
    file: File,
    /// (path, last record number in it) of files that are full but not yet covered by a commit.
    sealed: Vec<(PathBuf, u64)>,
    current: PathBuf,
    current_has_records: bool,
    next_seq: u64,
    sync: bool,
}

const HEADER: usize = 16;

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
                    let Ok(op) = serde_json::from_slice::<Op>(&body) else { break };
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
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(&current)?;
        let mut sealed = Vec::new();
        for p in files.into_iter().filter(|p| *p != current) {
            if replay.is_empty() {
                let _ = fs::remove_file(&p); // everything in it is in the last commit, or is damage
            } else {
                sealed.push((p, last_seq)); // kept until the replayed records are in a commit
            }
        }
        Ok((Wal { dir, file, sealed, current, current_has_records: false, next_seq, sync }, replay))
    }

    /// The bytes of a record, without its number. Done outside the log's lock: it is the slow part.
    pub fn encode(op: &OpRef<'_>) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; HEADER];
        serde_json::to_writer(&mut buf, op).map_err(std::io::Error::other)?;
        let (len, crc) = ((buf.len() - HEADER) as u32, crc32fast::hash(&buf[HEADER..]));
        buf[0..4].copy_from_slice(&len.to_le_bytes());
        buf[4..8].copy_from_slice(&crc.to_le_bytes());
        Ok(buf)
    }

    /// Gives the next record number. With a record (`encode`), appends it; with `sync`, it is on disk on return.
    /// Without a record (durability off) only the number is used, so numbers stay in order.
    pub fn append(&mut self, record: Option<Vec<u8>>) -> Result<u64> {
        let seq = self.next_seq;
        if let Some(mut buf) = record {
            buf[8..16].copy_from_slice(&seq.to_le_bytes());
            self.file.write_all(&buf)?;
            self.current_has_records = true;
            // ponytail: one flush per write call, under the log's lock. Group flush if many writers call at once.
            if self.sync {
                self.file.sync_data()?;
            }
        }
        self.next_seq += 1;
        Ok(seq)
    }

    /// Called when a commit that holds every record up to `committed_seq` is on disk: starts a new file and
    /// deletes the files that the commit covers.
    pub fn committed(&mut self, committed_seq: u64) -> Result<()> {
        if self.current_has_records {
            let next = file_for(&self.dir, self.next_seq);
            self.file = OpenOptions::new().create(true).write(true).truncate(true).open(&next)?;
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
