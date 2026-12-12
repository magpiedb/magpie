//! The sort of an import: records in any order in, records in key order out, in a fixed amount of memory.
//!
//! An external merge sort. Records are kept in memory until they hold `budget` bytes. Then they are sorted and
//! written to a temporary file (a "run"). At the end the runs are merged: the reader of each run gives its records
//! in order, and a heap picks the smallest. Memory is one run while the input is read, and one read buffer and
//! one record per run while the runs are merged. The temporary files hold every record once.
//!
//! Why runs and not one file per time bucket: buckets need the time range and the amount of data per hour before
//! the data is read, and a file with most of its spans in one hour needs buckets that are split again. Runs need
//! neither, and the result is one ordered stream that the caller can cut at any point.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

/// The order of the import. Fields compare in this order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Key {
    /// The start time of the span (the time of a score), in whole `SLOT_MS`: the time order of the import.
    pub slot: i64,
    /// Inside one slot the records of one trace follow each other.
    pub trace: String,
    /// The start time (ms).
    pub at: i64,
    /// The place in the input: of two records with the same key before it, the later one in the input is later.
    pub seq: u64,
}

pub(super) struct Rec {
    pub key: Key,
    pub score: bool,
    /// One span or one score as JSON, in the shape that the store takes.
    pub line: String,
}

/// What a record holds in memory besides its trace id and its line (the struct and two allocations, roughly).
const REC_BYTES: usize = 96;
/// At most this many runs are open at one time. More runs are first merged into fewer (each record of those is
/// written once more). macOS allows 256 open files per process by default.
pub(super) const FAN_IN: usize = 64;

/// Bytes in the temporary folder: now, and the most at one moment.
#[derive(Default)]
pub(super) struct Disk {
    pub now: u64,
    pub peak: u64,
}

pub(super) struct Sorter {
    dir: PathBuf,
    budget: usize,
    held: usize,
    recs: Vec<Rec>,
    /// (file, bytes) of the runs written so far.
    runs: Vec<(PathBuf, u64)>,
    files: u32,
    pub disk: Disk,
    /// Runs written from memory (not the runs made by merging runs).
    runs_written: u32,
}

impl Sorter {
    /// `dir`: an empty folder for the runs. `budget`: the bytes of records kept in memory.
    pub fn new(dir: &Path, budget: usize) -> Sorter {
        Sorter { dir: dir.to_path_buf(), budget, held: 0, recs: Vec::new(), runs: Vec::new(), files: 0, disk: Disk::default(), runs_written: 0 }
    }

    pub fn push(&mut self, rec: Rec) -> io::Result<()> {
        self.held += rec.line.capacity() + rec.key.trace.capacity() + REC_BYTES;
        self.recs.push(rec);
        if self.held >= self.budget {
            self.spill()?;
        }
        Ok(())
    }

    fn new_file(&mut self) -> PathBuf {
        self.files += 1;
        self.dir.join(format!("run-{:06}", self.files))
    }

    /// Sorts the records in memory and writes them as one run.
    fn spill(&mut self) -> io::Result<()> {
        if self.recs.is_empty() {
            return Ok(());
        }
        self.recs.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        let path = self.new_file();
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&path)?);
        let mut bytes = 0;
        for r in self.recs.drain(..) {
            bytes += write_rec(&mut w, &r)?;
        }
        w.into_inner().map_err(|e| e.into_error())?;
        self.recs = Vec::new(); // gives the memory back: the merge needs it
        magpiedb::internals::give_back(); // and to the system: the threads that parse made these records (F-G-1)
        self.held = 0;
        self.runs_written += 1;
        self.add_run(path, bytes);
        Ok(())
    }

    fn add_run(&mut self, path: PathBuf, bytes: u64) {
        self.disk.now += bytes;
        self.disk.peak = self.disk.peak.max(self.disk.now);
        self.runs.push((path, bytes));
    }

    /// Writes what is in memory, and returns every record in key order. `buffer`: the bytes all run readers
    /// together may use for their read buffers.
    pub fn finish(mut self, buffer: usize) -> io::Result<(Merge, Disk, u32)> {
        self.spill()?;
        let runs_written = self.runs_written;
        // Too many runs for one merge: merge the oldest ones into one run, until `FAN_IN` are left.
        while self.runs.len() > FAN_IN {
            let n = FAN_IN.min(self.runs.len() - FAN_IN + 1);
            let group: Vec<(PathBuf, u64)> = self.runs.drain(..n).collect();
            let path = self.new_file();
            let mut w = BufWriter::with_capacity(1 << 20, File::create(&path)?);
            let mut bytes = 0;
            let mut merge = Merge::open(group, buffer)?;
            while let Some(r) = merge.next_rec()? {
                bytes += write_rec(&mut w, &r)?;
                // The merge deletes a run when it has read all of it.
                self.disk.peak = self.disk.peak.max(self.disk.now - merge.freed + bytes);
            }
            w.into_inner().map_err(|e| e.into_error())?;
            self.disk.now -= merge.freed;
            self.add_run(path, bytes);
        }
        let merge = Merge::open(std::mem::take(&mut self.runs), buffer)?;
        Ok((merge, self.disk, runs_written))
    }
}

/// The length of a trace id as a run file holds it (4 bytes).
fn id_len(bytes: usize) -> io::Result<u32> {
    u32::try_from(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("a trace id of {bytes} bytes is too long to import (at most {} bytes)", u32::MAX)))
}

/// One record in a run: slot, at, seq (8 bytes each, little endian), 1 byte (1: a score), the length of the trace
/// id (4 bytes) and the id, the length of the line (8 bytes) and the line.
fn write_rec(w: &mut impl Write, r: &Rec) -> io::Result<u64> {
    w.write_all(&r.key.slot.to_le_bytes())?;
    w.write_all(&r.key.at.to_le_bytes())?;
    w.write_all(&r.key.seq.to_le_bytes())?;
    w.write_all(&[r.score as u8])?;
    w.write_all(&id_len(r.key.trace.len())?.to_le_bytes())?;
    w.write_all(r.key.trace.as_bytes())?;
    w.write_all(&(r.line.len() as u64).to_le_bytes())?;
    w.write_all(r.line.as_bytes())?;
    Ok(37 + r.key.trace.len() as u64 + r.line.len() as u64)
}

fn read_rec(r: &mut impl BufRead) -> io::Result<Option<Rec>> {
    if r.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut head = [0u8; 29];
    r.read_exact(&mut head)?;
    let num = |i: usize| i64::from_le_bytes(head[i..i + 8].try_into().expect("8 bytes"));
    let text = |r: &mut dyn Read, len: usize| -> io::Result<String> {
        let mut b = vec![0u8; len];
        r.read_exact(&mut b)?;
        String::from_utf8(b).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("a run file of the import is damaged: {e}")))
    };
    let trace = text(r, u32::from_le_bytes(head[25..29].try_into().expect("4 bytes")) as usize)?;
    let mut len = [0u8; 8];
    r.read_exact(&mut len)?;
    let line = text(r, u64::from_le_bytes(len) as usize)?;
    Ok(Some(Rec { key: Key { slot: num(0), trace, at: num(8), seq: num(16) as u64 }, score: head[24] == 1, line }))
}

struct Run {
    r: BufReader<File>,
    path: PathBuf,
    bytes: u64,
}

/// The records of some runs in key order. A run's file is deleted when all of it is read.
pub(super) struct Merge {
    runs: Vec<Option<Run>>,
    /// The key of the next record of each run that has one.
    heap: BinaryHeap<Reverse<(Key, usize)>>,
    /// The rest of that record.
    next: Vec<Option<(bool, String)>>,
    /// Bytes of the run files deleted so far.
    pub freed: u64,
}

impl Merge {
    fn open(files: Vec<(PathBuf, u64)>, buffer: usize) -> io::Result<Merge> {
        let each = (buffer / files.len().max(1)).clamp(64 << 10, 1 << 20);
        let mut m = Merge { runs: Vec::new(), heap: BinaryHeap::new(), next: Vec::new(), freed: 0 };
        for (path, bytes) in files {
            m.runs.push(Some(Run { r: BufReader::with_capacity(each, File::open(&path)?), path, bytes }));
            m.next.push(None);
            m.advance(m.runs.len() - 1)?;
        }
        Ok(m)
    }

    /// Reads the next record of run `i`, or deletes the run's file at its end.
    fn advance(&mut self, i: usize) -> io::Result<()> {
        let run = self.runs[i].as_mut().expect("a run is advanced only while it is open");
        match read_rec(&mut run.r)? {
            Some(rec) => {
                self.next[i] = Some((rec.score, rec.line));
                self.heap.push(Reverse((rec.key, i)));
            }
            None => {
                let run = self.runs[i].take().expect("checked above");
                drop(run.r);
                fs::remove_file(&run.path)?;
                self.freed += run.bytes;
            }
        }
        Ok(())
    }

    pub fn next_rec(&mut self) -> io::Result<Option<Rec>> {
        let Some(Reverse((key, i))) = self.heap.pop() else { return Ok(None) };
        let (score, line) = self.next[i].take().expect("a key in the heap has its record");
        self.advance(i)?;
        Ok(Some(Rec { key, score, line }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 5,000 records in a made-up order, with a budget so small that there are more runs than one merge takes:
    /// every record comes back once, in key order, and no file is left.
    /// A trace id too long for the 4 bytes of its length is refused. Before, the length wrapped, and the reader of
    /// the run file then took the rest of the id for the next fields.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_trace_id_too_long_for_its_length_field_is_refused() {
        assert_eq!(id_len(u32::MAX as usize).unwrap(), u32::MAX);
        let e = id_len(u32::MAX as usize + 1).expect_err("must be refused");
        assert!(e.kind() == io::ErrorKind::InvalidInput && e.to_string().contains("trace id"), "{e}");
    }

    #[test]
    fn many_runs_come_back_in_order() {
        let dir = std::env::temp_dir().join(format!("magpie-import-sort-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut s = Sorter::new(&dir, 4 << 10);
        let mut x = 0x9E3779B97F4A7C15u64;
        let mut want = Vec::new();
        for seq in 0..5000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let at = (x % 100_000) as i64 - 500;
            let key = Key { slot: at.div_euclid(1000), trace: format!("t{}", x % 7), at, seq };
            want.push(key.clone());
            s.push(Rec { key, score: seq % 9 == 0, line: format!("line {seq} \u{2028} é") }).unwrap();
        }
        assert!(s.runs.len() > 2 * FAN_IN, "{} runs: the test must need more than one merge", s.runs.len());
        let in_runs = s.disk.now;
        let (mut m, disk, runs) = s.finish(1 << 20).unwrap();
        assert!(runs as usize > 2 * FAN_IN);
        assert!(disk.peak > in_runs && disk.peak < 2 * in_runs, "{} of {in_runs}", disk.peak);
        want.sort();
        let mut got = Vec::new();
        while let Some(r) = m.next_rec().unwrap() {
            assert_eq!(r.line, format!("line {} \u{2028} é", r.key.seq));
            assert_eq!(r.score, r.key.seq % 9 == 0);
            got.push(r.key);
        }
        assert_eq!(got, want);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "every run file is deleted when it is read");
        fs::remove_dir_all(&dir).unwrap();
    }
}
