//! Shared by the tests of the id map (`idmap.rs`, `idmap_memory.rs`, `idmap_real.rs`): random numbers, a folder of
//! its own for each test, a map made from the column file of a segment, the comparison of a map with Tantivy's own
//! word list, and a `SegmentPlugin` that writes the map next to each segment (the "shadow mode" of the design).
//!
//! The comparison is the reference: it reads the word list (`SegmentReader::inverted_index`) and never the map
//! builder's own pairs.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tantivy::columnar::StrColumn;
use tantivy::directory::TerminatingWrite;
use tantivy::index::SegmentComponent;
use tantivy::plugin::{PluginMergeContext, PluginWriter, PluginWriterContext, SegmentPlugin};
use tantivy::schema::document::ErasedDocument;
use tantivy::schema::{IndexRecordOption, Schema};
use tantivy::{DocId, DocSet, Segment, SegmentReader, TantivyError, TERMINATED};

use crate::idmap_build::{build_from_fast, Options, Summary};
use crate::idmap_format::{IdMap, Mem, Sha256, MODE_EMPTY};

/// SplitMix64: small, and the same numbers on every machine.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number below `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// A folder of this test only, with a random name, removed when the value goes away.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(tag: &str) -> Scratch {
        let mut random = [0u8; 8];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").unwrap(), &mut random).unwrap();
        let dir = std::env::temp_dir().join(format!("magpie-idmap-{tag}-{:016x}", u64::from_le_bytes(random)));
        std::fs::create_dir(&dir).unwrap();
        Scratch(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn options(&self, budget: usize) -> Options {
        Options { budget, spill_dir: self.0.clone() }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The id fields of an index: the number that the map file gives each one, and the name of its column.
pub fn fields_of(schema: &Schema, names: &[&str]) -> Vec<(u32, String)> {
    let mut fields: Vec<(u32, String)> = names.iter().map(|n| (schema.get_field(n).unwrap().field_id(), n.to_string())).collect();
    fields.sort();
    fields
}

/// The map of one segment, made from its finished column file.
pub fn map_of_segment(reader: &SegmentReader, fields: &[(u32, String)], options: &Options) -> (Vec<u8>, Summary) {
    let fast = reader.open_read(SegmentComponent::FastFields).unwrap();
    let fields: Vec<(u32, &str)> = fields.iter().map(|(id, name)| (*id, name.as_str())).collect();
    let mut out = Vec::new();
    let summary = build_from_fast(fast, reader.max_doc(), &fields, options, &mut out).unwrap();
    assert_eq!(out.len() as u64, summary.file_length, "the builder wrote the bytes it planned");
    (out, summary)
}

/// What one comparison of a field of a segment counted.
#[derive(Clone, Debug, Default)]
pub struct Equal {
    pub mode: u32,
    pub keys: u64,
    pub pairs: u64,
    pub longest: u32,
    pub long_lists: u64,
    /// SHA-256 over the keys and the lists as the WORD LIST gives them: (key length, key, count, documents) of each.
    pub digest: [u8; 32],
}

/// Every id and every list of a field of a segment: the map (through the dictionary of the column) against the word
/// list of the field. Deleted documents are in both. An error names the first difference.
pub fn compare<T: AsRef<[u8]>>(reader: &SegmentReader, field_name: &str, field_id: u32, map: &IdMap<Mem<T>>) -> Result<Equal, String> {
    let e = |what: String| format!("{field_name}: {what}");
    let field = reader.schema().get_field(field_name).map_err(|x| e(x.to_string()))?;
    let inverted = reader.inverted_index(field).map_err(|x| e(x.to_string()))?;
    let terms = inverted.terms();
    let mapped = map.field(field_id).map_err(|x| e(x.to_string()))?;
    let column: Option<StrColumn> = reader.fast_fields().str(field_name).map_err(|x| e(x.to_string()))?;
    let mut out = Equal { mode: mapped.descriptor().mode, ..Default::default() };
    let mut digest = Sha256::new();
    let Some(column) = column else {
        if terms.num_terms() != 0 || out.mode != MODE_EMPTY {
            return Err(e(format!("no column, {} terms in the word list, map mode {}", terms.num_terms(), out.mode)));
        }
        out.digest = digest.finish();
        return Ok(out);
    };
    let dictionary = column.dictionary();
    // The hash in the map is the SHA-256 (here: of `ring`) of the bytes of this column's dictionary: the bytes
    // that open as a dictionary with the same ids.
    let handles = reader.fast_fields().dynamic_column_handles(field_name).map_err(|x| e(x.to_string()))?;
    let handle = handles.iter().find(|h| h.column_type() == tantivy::columnar::ColumnType::Str).ok_or_else(|| e("no handle of the string column".into()))?;
    let bytes = crate::idmap_build::dictionary_bytes(handle).map_err(|x| e(x.to_string()))?;
    if ring::digest::digest(&ring::digest::SHA256, bytes.as_slice()).as_ref() != mapped.descriptor().dict_sha {
        return Err(e("the hash in the map is not the SHA-256 of the dictionary of the column".into()));
    }
    let again: tantivy::columnar::Dictionary = tantivy::columnar::Dictionary::from_bytes(bytes).map_err(|x| e(x.to_string()))?;
    let (mut a, mut b) = (again.stream().map_err(|x| e(x.to_string()))?, dictionary.stream().map_err(|x| e(x.to_string()))?);
    loop {
        match (a.advance(), b.advance()) {
            (false, false) => break,
            (true, true) if a.key() == b.key() => {}
            _ => return Err(e("the hashed bytes are not the dictionary of the column".into())),
        }
    }
    if dictionary.num_terms() != terms.num_terms() || mapped.num_terms() != terms.num_terms() as u64 {
        return Err(e(format!("the word list has {} ids, the column {}, the map {}", terms.num_terms(), dictionary.num_terms(), mapped.num_terms())));
    }
    let mut native = terms.stream().map_err(|x| e(x.to_string()))?;
    let mut of_column = dictionary.stream().map_err(|x| e(x.to_string()))?;
    let mut ord = 0u64;
    while native.advance() {
        if !of_column.advance() || of_column.key() != native.key() || of_column.term_ord() != ord || native.term_ord() != ord {
            return Err(e(format!("id {ord}: the word list and the column do not have the same id at this place")));
        }
        let key = native.key();
        // The look-up of the product: the exact bytes of the id -> the ordinal.
        if dictionary.term_ord(key).map_err(|x| e(x.to_string()))? != Some(ord) {
            return Err(e(format!("id {ord}: the dictionary of the column does not find it by its bytes")));
        }
        let info = native.value();
        let count = mapped.count(ord).map_err(|x| e(x.to_string()))?;
        if count != info.doc_freq {
            return Err(e(format!("id {ord}: the word list has {} documents, the map counts {count}", info.doc_freq)));
        }
        digest.update(&(key.len() as u64).to_le_bytes());
        digest.update(key);
        digest.update(&count.to_le_bytes());
        let mut postings = inverted.read_postings_from_terminfo(info, IndexRecordOption::Basic).map_err(|x| e(x.to_string()))?;
        let mut list = mapped.list(ord).map_err(|x| e(x.to_string()))?;
        let mut doc = postings.doc();
        let mut n = 0u32;
        while doc != TERMINATED {
            let got = list.next().map_err(|x| e(x.to_string()))?;
            if got != Some(doc) {
                return Err(e(format!("id {ord}: document {n} of its list is {doc} in the word list and {got:?} in the map")));
            }
            digest.update(&doc.to_le_bytes());
            n += 1;
            doc = postings.advance();
        }
        let after = list.next().map_err(|x| e(x.to_string()))?;
        if after.is_some() || n != count {
            return Err(e(format!("id {ord}: the word list has {n} documents, the map goes on with {after:?} (count {count})")));
        }
        out.pairs += u64::from(n);
        out.longest = out.longest.max(n);
        out.long_lists += u64::from(n > 128);
        ord += 1;
    }
    if of_column.advance() || ord != terms.num_terms() as u64 {
        return Err(e(format!("the column has ids after the {ord} of the word list")));
    }
    out.keys = ord;
    out.digest = digest.finish();
    Ok(out)
}

/// The alive documents of an id in one segment, through the map: the exact bytes -> the ordinal -> the list -> the
/// alive bits of this reader. `None`: the segment has no column of the field. This is the look-up that the store
/// will do; the tests compare it with a term query of a searcher.
pub fn lookup<T: AsRef<[u8]>>(reader: &SegmentReader, field_name: &str, field_id: u32, map: &IdMap<Mem<T>>, key: &[u8]) -> Vec<DocId> {
    let Some(column) = reader.fast_fields().str(field_name).unwrap() else { return Vec::new() };
    let Some(ord) = column.dictionary().term_ord(key).unwrap() else { return Vec::new() };
    let alive = reader.alive_bitset();
    let mut live = map.field(field_id).unwrap().live(ord, |doc| alive.is_none_or(|bits| bits.is_alive(doc))).unwrap();
    let mut docs = Vec::new();
    while let Some(doc) = live.next().unwrap() {
        docs.push(doc);
    }
    docs
}

/// The file extension of the map.
pub const EXT: &str = "ids";

/// The plugin of the design, for tests: it writes `<segment>.ids` for every new segment and for every merged one,
/// from the finished column file of that segment. The word lists of the id fields stay, so each map can be compared.
pub struct Ids {
    pub fields: Vec<(u32, String)>,
    pub options: Options,
    /// Maps written for new segments, and for merged ones.
    pub written: Arc<AtomicUsize>,
    pub merged: Arc<AtomicUsize>,
}

fn internal(e: impl std::fmt::Display) -> TantivyError {
    TantivyError::InternalError(e.to_string())
}

fn write_map(segment: &Segment, max_doc: u32, fields: &[(u32, String)], options: &Options) -> tantivy::Result<()> {
    // The columns of this segment are written and closed: the built-in parts come before a plugin.
    let fast = segment.open_read(SegmentComponent::FastFields).map_err(internal)?;
    let fields: Vec<(u32, &str)> = fields.iter().map(|(id, name)| (*id, name.as_str())).collect();
    let mut out = segment.open_write(SegmentComponent::Custom(EXT.to_string())).map_err(internal)?;
    build_from_fast(fast, max_doc, &fields, options, &mut out).map_err(internal)?;
    out.terminate()?;
    Ok(())
}

impl SegmentPlugin for Ids {
    fn extensions(&self) -> &[&str] {
        &[EXT]
    }

    fn create_writer(&self, _ctx: &PluginWriterContext) -> tantivy::Result<Box<dyn PluginWriter>> {
        Ok(Box::new(IdsWriter { max_doc: 0, fields: self.fields.clone(), options: self.options.clone(), written: self.written.clone() }))
    }

    fn merge(&self, ctx: PluginMergeContext) -> tantivy::Result<()> {
        // The documents of the new segment: the alive ones of the old segments. `build_from_fast` compares the number
        // with the rows of the new column file.
        let max_doc = ctx.readers.iter().map(|reader| reader.num_docs()).sum();
        write_map(ctx.target_segment, max_doc, &self.fields, &self.options)?;
        self.merged.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

struct IdsWriter {
    max_doc: u32,
    fields: Vec<(u32, String)>,
    options: Options,
    written: Arc<AtomicUsize>,
}

impl PluginWriter for IdsWriter {
    /// Only the count of the documents: no id is kept here.
    fn add_document(&mut self, doc_id: DocId, _doc: &dyn ErasedDocument, _schema: &Schema) -> tantivy::Result<()> {
        self.max_doc = self.max_doc.max(doc_id + 1);
        Ok(())
    }

    fn serialize(self: Box<Self>, segment: &Segment, _doc_id_map: Option<&tantivy::indexer::doc_id_mapping::DocIdMapping>) -> tantivy::Result<()> {
        write_map(segment, self.max_doc, &self.fields, &self.options)?;
        self.written.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn mem_usage(&self) -> usize {
        std::mem::size_of::<Self>()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// The map that the plugin wrote for a segment.
pub fn map_file(reader: &SegmentReader) -> IdMap<Mem<Vec<u8>>> {
    let bytes = reader.open_read(SegmentComponent::Custom(EXT.to_string())).unwrap().read_bytes().unwrap();
    IdMap::open(Mem(bytes.as_slice().to_vec())).unwrap()
}
