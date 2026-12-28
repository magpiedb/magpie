//! The packs of a store (ANU-157, gate 3 of docs/pack-design.md section 13: reading documents).
//!
//! `pack/` is one pack FILE: its reader, its writer, its check. This file is what a STORE has of them:
//!
//! - `Named`: one pack as the commit payload of the span index names it (section 4).
//! - `Set`: the packs of one snapshot, each open as a file (section 7.1). A snapshot is a searcher and its `Set`, and
//!   the two change in one step (`store::Snapshot`).
//! - `Set::texts`: the two texts of a row, for `owners::Texts` (section 7.2).
//! - `Unpacked`: "and the document has no `pk_row`", for a delete of the span index (6.2, step 8).
//! - `rule`: rule I4 of 6.2, for tests and for a later check tool.
//!
//! The two columns (`pk_pack`, `pk_row`) and a payload with packs exist only in the test format (the test feature
//! `test-next-format`, D-pack-3-1). In every other build `Fields::pk` is None, no payload names a pack, and nothing
//! here reads a file. The facts for a builder: docs/agent-pack-docs.md.
//!
//! A lost or a damaged pack is an ERROR, never an empty text (section 0, rule 5).

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use tantivy::columnar::Column;
use tantivy::directory::error::OpenReadError;
use tantivy::directory::{Directory, FileHandle};
use tantivy::query::{EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::{DocId, DocSet, Score, SegmentReader, TantivyDocument, Term, TERMINATED};

use crate::pack::format::TAIL;
use crate::pack::read::{Pack, Source};
use crate::pack::util::Fault;
use crate::span::{f, Fields};
use crate::{Error, Result};

/// The search of a store with packs (gate 6b): the glue between a snapshot and `pack::search`.
mod ask;
pub(crate) use ask::{fact_key, joined, At, PackRows};
pub use ask::SEARCH_NAMES;
pub(crate) use ask::{ORDER as SEARCH_ORDER, SEARCHED, THREADS as SEARCH_THREADS};

/// The folder of the pack files, in the folder of the span index.
pub(crate) const DIR: &str = "packs";

/// One pack, as the commit payload of the span index names it (section 4). Every later commit carries the list on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    pub id: u64,
    pub generation: u32,
    /// The name of the file in `packs/`: `<id>-<generation>-<16 hex digits>.pack`. Never a path (D-pack-3-4).
    pub file: String,
    /// Bytes of the file.
    pub len: u64,
    /// The checksum of its footer, as its tail has it.
    pub crc: u32,
}

impl Named {
    /// The name has the one form of section 4, with this id and generation. A name comes from a file of the store and
    /// is joined onto a folder: nothing else passes.
    pub(crate) fn check(&self) -> Result<()> {
        let hex = self.file.strip_prefix(&format!("{}-{}-", self.id, self.generation)).and_then(|rest| rest.strip_suffix(".pack"));
        if hex.is_some_and(|h| h.len() == 16 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))) {
            return Ok(());
        }
        Err(wrong(format!("the commit names the pack {} generation {} with the file name {:?}, which is not of the form <id>-<generation>-<16 hex digits>.pack", self.id, self.generation, self.file)))
    }

    /// Where the file is, from the folder of the span index.
    pub(crate) fn path(&self) -> PathBuf {
        Path::new(DIR).join(&self.file)
    }
}

/// A new file name for a pack: never used twice (memory maps are kept by name).
#[cfg(feature = "test-next-format")]
pub(crate) fn file_name(id: u64, generation: u32) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    format!("{id}-{generation}-{:016x}.pack", h.finish())
}

fn wrong(what: String) -> Error {
    Error::Io(io::Error::new(io::ErrorKind::InvalidData, format!("the store is damaged: {what}")))
}

/// The bytes of a pack file through the folder of the engine (a map, a bucket, a test folder: section 7.1).
struct Handle(Arc<dyn FileHandle>);

impl Source for Handle {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.len() as u64)
    }
    fn read(&self, at: u64, to: &mut [u8]) -> io::Result<()> {
        let short = || io::Error::new(io::ErrorKind::UnexpectedEof, "a read after the end of a pack file");
        let from = usize::try_from(at).map_err(|_| short())?;
        let end = from.checked_add(to.len()).filter(|end| *end <= self.0.len()).ok_or_else(short)?;
        let bytes = self.0.read_bytes(from..end)?;
        // A folder can give fewer bytes than asked with no error (a cut file of a disk cache): never a part of a text.
        if bytes.len() != to.len() {
            return Err(short());
        }
        to.copy_from_slice(&bytes);
        Ok(())
    }
}

/// What the readers of the packs of a store did: `testing::pack_counts`, `COUNT_NAMES`.
pub(crate) type Counts = Arc<[AtomicU64; 4]>;
pub const COUNT_NAMES: [&str; 4] = ["packs opened (start text, directory, tables)", "frames unpacked", "rows read", "bytes of texts given"];

/// One pack of a snapshot: its file, open, and its reader, made at the first read (D-pack-3-6).
pub(crate) struct Open {
    pub named: Named,
    file: Arc<dyn FileHandle>,
    pack: OnceLock<Pack>,
}

impl Open {
    fn damaged(&self, what: impl std::fmt::Display) -> Error {
        wrong(format!("pack file {DIR}/{}: {what}", self.named.file))
    }

    /// A fault of the reader of gate 1: a wrong file is damage of the store, a folder that could not give its bytes
    /// stays an error of the folder.
    fn fault(&self, e: Fault) -> Error {
        match e {
            Fault::Io(e) => Error::Io(io::Error::new(e.kind(), format!("pack file {DIR}/{}: {e}", self.named.file))),
            other => self.damaged(other),
        }
    }

    /// The reader of the file. The first call compares the footer with the commit (D-pack-3-7) and reads the start
    /// text, the directory and the tables. An error is not kept: the next call reads again.
    pub(crate) fn pack(&self, counts: &Counts) -> Result<&Pack> {
        if let Some(p) = self.pack.get() {
            return Ok(p);
        }
        let src = Handle(self.file.clone());
        let mut tail = [0u8; TAIL];
        src.read(self.named.len - TAIL as u64, &mut tail).map_err(|e| self.fault(Fault::Io(e)))?;
        let crc = u32::from_le_bytes(tail[4..8].try_into().expect("4 bytes"));
        if crc != self.named.crc {
            return Err(self.damaged(format!("its footer has the checksum {crc:08x}, and the commit names a file with {:08x}", self.named.crc)));
        }
        let pack = Pack::open(Box::new(src), self.named.id, self.named.generation).map_err(|e| self.fault(e))?;
        counts[0].fetch_add(1, Relaxed);
        Ok(self.pack.get_or_init(|| pack))
    }
}

/// The frame of a pack that a reader read last (D-pack-3-12): the next row of it costs no read.
pub(crate) struct Kept {
    id: u64,
    frame: usize,
    texts: crate::pack::read::Unpacked,
}

/// The packs of one snapshot (section 7.1), by id. Each is open as a file, so a pack that leaves the folder stays
/// readable until the last reader of the snapshot is gone.
pub(crate) struct Set {
    packs: Vec<Arc<Open>>,
    pub counts: Counts,
}

impl Set {
    /// No pack: every store of a build with no packs, and a reader that has no store (the source of an upgrade).
    pub(crate) fn none() -> Arc<Set> {
        static NONE: OnceLock<Arc<Set>> = OnceLock::new();
        NONE.get_or_init(|| Arc::new(Set { packs: Vec::new(), counts: Arc::default() })).clone()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.packs.is_empty()
    }

    pub(crate) fn named(&self) -> Vec<Named> {
        self.packs.iter().map(|p| p.named.clone()).collect()
    }

    /// Opens the files of the packs that a commit names, through the folder of its span index. A pack that `had` has
    /// open under the same name is taken from it. A file that is not there is `NotFound`; a file of another length
    /// than the commit says is damage. Nothing of a file is read.
    pub(crate) fn open(dir: &dyn Directory, named: &[Named], had: &Set) -> Result<Arc<Set>> {
        if named.is_empty() {
            return Ok(Set::none());
        }
        let mut packs: Vec<Arc<Open>> = Vec::with_capacity(named.len());
        for n in named {
            if packs.last().is_some_and(|last| last.named.id >= n.id) {
                return Err(wrong(format!("the commit names its packs out of order, or one twice (pack {})", n.id)));
            }
            n.check()?;
            if let Some(old) = had.packs.iter().find(|p| p.named == *n) {
                packs.push(old.clone());
                continue;
            }
            let file = dir.get_file_handle(&n.path()).map_err(|e| match e {
                OpenReadError::FileDoesNotExist(_) => Error::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("the store is damaged: pack file {DIR}/{} is not there, and the commit names it (pack {} generation {}). The texts of its spans cannot be read. Nothing was changed.", n.file, n.id, n.generation),
                )),
                other => Error::Index(other.into()),
            })?;
            let open = Open { named: n.clone(), file, pack: OnceLock::new() };
            if open.file.len() as u64 != n.len || n.len < TAIL as u64 {
                return Err(open.damaged(format!("it has {} bytes, and the commit names a file of {} bytes", open.file.len(), n.len)));
            }
            packs.push(Arc::new(open));
        }
        // The counts of a store go on from set to set.
        let counts = if had.packs.is_empty() { Arc::default() } else { had.counts.clone() };
        Ok(Arc::new(Set { packs, counts }))
    }

    pub(crate) fn get(&self, id: u64) -> Result<&Open> {
        match self.packs.binary_search_by_key(&id, |p| p.named.id) {
            Ok(i) => Ok(&self.packs[i]),
            Err(_) if self.packs.is_empty() => Err(wrong(format!("a document names pack {id}, and this reader has no pack: it reads the index with no store (the upgrade in place does not carry packs yet), or the commit names none"))),
            Err(_) => Err(wrong(format!("a document names pack {id}, and the commit of this snapshot names no such pack ({} packs)", self.packs.len()))),
        }
    }

    /// The input and the output of row `row` of pack `id`. `kept`: the frame that the caller read last.
    pub(crate) fn texts(&self, id: u64, row: u64, kept: &mut Option<Kept>) -> Result<[String; 2]> {
        let open = self.get(id)?;
        let pack = open.pack(&self.counts)?;
        let Some((row, frame)) = usize::try_from(row).ok().and_then(|r| Some((r, pack.frame_of(r)?))) else {
            return Err(open.damaged(format!("a document names its row {row}, and it has {} rows", pack.rows())));
        };
        if !kept.as_ref().is_some_and(|k| (k.id, k.frame) == (id, frame)) {
            *kept = None; // its bytes go before the next frame comes
            *kept = Some(Kept { id, frame, texts: pack.frame(frame).map_err(|e| open.fault(e))? });
            self.counts[1].fetch_add(1, Relaxed);
        }
        let texts = &kept.as_ref().expect("set above").texts;
        let mut input = Vec::new();
        let output = match (texts.input(row, &mut input), texts.output(row)) {
            (true, Some(output)) => output,
            _ => return Err(open.damaged(format!("frame {frame} does not have row {row}"))),
        };
        let utf8 = |which: &str| open.damaged(format!("the {which} of row {row} is not UTF-8"));
        let out = [String::from_utf8(input).map_err(|_| utf8("input"))?, std::str::from_utf8(output).map_err(|_| utf8("output"))?.to_string()];
        self.counts[2].fetch_add(1, Relaxed);
        self.counts[3].fetch_add((out[0].len() + out[1].len()) as u64, Relaxed);
        Ok(out)
    }
}

/// The column `pk_row` of a segment. None: the schema has no packs, or no document of the segment is packed.
pub(crate) fn row_column(fs: &Fields, seg: &SegmentReader) -> Result<Option<Column<u64>>> {
    if fs.pk.is_none() {
        return Ok(None);
    }
    let column = seg.fast_fields().u64(f::PK_ROW)?;
    Ok((column.values.num_vals() > 0).then_some(column))
}

/// The documents of a query that are not packed: "and the document has no `pk_row`" (6.2, step 8). For a delete of the
/// span index that must leave the packed documents of a trace alone. Never around a query in a build with no packs.
#[derive(Debug)]
pub(crate) struct Unpacked(pub(crate) Box<dyn Query>);

impl Clone for Unpacked {
    fn clone(&self) -> Self {
        Unpacked(self.0.box_clone())
    }
}

impl Query for Unpacked {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(UnpackedWeight(self.0.weight(scoring)?)))
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        self.0.query_terms(visitor)
    }
}

struct UnpackedWeight(Box<dyn Weight>);

impl Weight for UnpackedWeight {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let inner = self.0.scorer(seg, boost)?;
        let rows = seg.fast_fields().u64(f::PK_ROW)?;
        if rows.values.num_vals() == 0 {
            return Ok(inner);
        }
        let mut s = UnpackedScorer { inner, rows };
        s.settle();
        Ok(Box::new(s))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        self.0.explain(seg, doc)
    }
}

struct UnpackedScorer {
    inner: Box<dyn Scorer>,
    rows: Column<u64>,
}

impl UnpackedScorer {
    /// Moves on to the next document that is not packed.
    fn settle(&mut self) -> DocId {
        let mut doc = self.inner.doc();
        while doc != TERMINATED && self.rows.first(doc).is_some() {
            doc = self.inner.advance();
        }
        doc
    }
}

impl DocSet for UnpackedScorer {
    fn advance(&mut self) -> DocId {
        self.inner.advance();
        self.settle()
    }

    fn seek(&mut self, target: DocId) -> DocId {
        self.inner.seek(target);
        self.settle()
    }

    fn doc(&self) -> DocId {
        self.inner.doc()
    }

    fn size_hint(&self) -> u32 {
        self.inner.size_hint()
    }
}

impl Scorer for UnpackedScorer {
    fn score(&mut self) -> Score {
        self.inner.score()
    }
}

/// What `rule` counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    /// Live span documents of the snapshot.
    pub documents: u64,
    /// Of them, with `pk_row`.
    pub packed: u64,
    /// Packs that the commit names.
    pub packs: u64,
    /// Rows of those packs.
    pub rows: u64,
    /// Rows that no live document names (section 9).
    pub dead_rows: u64,
}

/// Rule I4 (docs/pack-design.md 6.2): a document with `pk_row` has `pk_pack` too, and none of the fields of text and
/// of pieces: no stored value, no value of a column, no entry of a word list. Its pack is in the payload, its row is
/// in the pack, and no other live document names that row. It reads every word list of the text fields: for tests
/// and a check tool, never for a query.
pub(crate) fn rule(fs: &Fields, s: &tantivy::Searcher, packs: &Set) -> Result<Rule> {
    let mut out = Rule { packs: packs.packs.len() as u64, ..Rule::default() };
    let Some([pk_pack, pk_row]) = fs.pk else {
        if !packs.is_empty() {
            return Err(wrong("the commit names packs, and the schema has no column for them".to_string()));
        }
        out.documents = s.num_docs();
        return Ok(out);
    };
    let schema = s.schema();
    let (name_pack, name_row) = (schema.get_field_name(pk_pack), schema.get_field_name(pk_row));
    let mut named: HashSet<(u64, u64)> = HashSet::new();
    let stored_fields: Vec<(tantivy::schema::Field, &str)> = [fs.input, fs.output, fs.r_end[0], fs.r_end[1], fs.pv[0], fs.pv[1]].into_iter().map(|field| (field, schema.get_field_name(field))).collect();
    let columns: Vec<&str> = f::PIECE_COLUMNS.to_vec();
    let listed: Vec<(tantivy::schema::Field, &str)> = [fs.input, fs.output, fs.w[0], fs.w[1], fs.x[0], fs.x[1], fs.r_piece].into_iter().map(|field| (field, schema.get_field_name(field))).collect();
    for seg in s.segment_readers() {
        let ff = seg.fast_fields();
        let (packs_of, rows_of) = (ff.u64(name_pack)?, ff.u64(name_row)?);
        let stored = seg.get_store_reader(1)?;
        let mut packed_here: HashSet<DocId> = HashSet::new();
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            out.documents += 1;
            let at = (packs_of.values_for_doc(doc).collect::<Vec<u64>>(), rows_of.values_for_doc(doc).collect::<Vec<u64>>());
            let (pack, row) = match (at.0.as_slice(), at.1.as_slice()) {
                ([], []) => continue,
                ([pack], [row]) => (*pack, *row),
                _ => return Err(wrong(format!("I4: document {doc} of segment {} has {} values of {name_pack} and {} of {name_row}: a document has one of each, or none", seg.segment_id().short_uuid_string(), at.0.len(), at.1.len()))),
            };
            out.packed += 1;
            packed_here.insert(doc);
            let what = format!("I4: document {doc} of segment {} (pack {pack}, row {row})", seg.segment_id().short_uuid_string());
            let d: TantivyDocument = stored.get(doc)?;
            for (field, name) in &stored_fields {
                if d.get_first(*field).is_some() {
                    return Err(wrong(format!("{what} is packed and has a stored value of {name}")));
                }
            }
            for name in &columns {
                if ff.u64(name)?.values_for_doc(doc).next().is_some() {
                    return Err(wrong(format!("{what} is packed and has a value in the column {name}")));
                }
            }
            let open = packs.get(pack)?;
            let rows = open.pack(&packs.counts)?.rows() as u64;
            if row >= rows {
                return Err(wrong(format!("{what}: the pack has {rows} rows")));
            }
            if !named.insert((pack, row)) {
                return Err(wrong(format!("{what}: another live document names the same row")));
            }
            // The facts of a packed span stay as they were: a span with a text says so.
            let has = [ff.bool(f::HAS_INPUT)?.first(doc), ff.bool(f::HAS_OUTPUT)?.first(doc)];
            if has.contains(&None) {
                return Err(wrong(format!("{what} has no value of has_input or has_output")));
            }
        }
        if packed_here.is_empty() {
            continue;
        }
        // No entry of a word list of a text field or of a field of pieces names a packed document.
        for (field, name) in &listed {
            let inv = seg.inverted_index(*field)?;
            let mut terms = inv.terms().stream()?;
            while terms.advance() {
                let mut list = inv.read_postings_from_terminfo(terms.value(), tantivy::schema::IndexRecordOption::Basic)?;
                let mut doc = list.doc();
                while doc != TERMINATED {
                    if packed_here.contains(&doc) {
                        return Err(wrong(format!("I4: document {doc} of segment {} is packed and is in a word list of {name}", seg.segment_id().short_uuid_string())));
                    }
                    doc = list.advance();
                }
            }
        }
    }
    for open in &packs.packs {
        out.rows += open.pack(&packs.counts)?.rows() as u64;
    }
    out.dead_rows = out.rows - named.len() as u64;
    Ok(out)
}
