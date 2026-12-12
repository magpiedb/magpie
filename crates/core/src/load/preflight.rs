//! Gate 6 step 3 (the gate 6 design 2.3): what a load reads, bounded BEFORE it is read. Tantivy 0.27.0 (pinned)
//! allocates when it opens a column, looks a string up in a column's dictionary, unpacks a block of the doc store,
//! and decodes a stored document. Each function here reads only header bytes of the pinned file formats (no
//! allocation) and gives an upper bound of what the call will allocate, or `None` for a layout it does not know: the
//! load is then refused (an optional reload: the trace writes whole texts), never opened unmetered.
//!
//! The formats and the allocations, from the source of tantivy-0.27.0, tantivy-columnar-0.27.0, tantivy-sstable-0.27.0
//! and tantivy-common-0.27.0 (`~/.cargo/registry/src/*/`), with the files named at each function. The bounds are
//! checked against a counting allocator by `tests/gate6_load.rs` (every allocation of a load against what it reserved
//! at that moment) and by the unit tests below.
//!
//! The C library of zstd allocates its context with `malloc`, outside Rust's allocator (zstd-safe 8.4 `DCtx::create`:
//! no `with-rust-allocator` feature in this build): `sizeof(ZSTD_DCtx)` is 95,984 bytes for zstd 1.6.0 with legacy
//! support (a probe of zstd-sys 2.2.0+zstd.1.6.0, the version of `Cargo.lock`). A load reserves `DCTX` for each
//! unpack that may run (one at a time); no allocator of a test sees it.

use tantivy::columnar::{ColumnType, DynamicColumnHandle};
use tantivy::{Directory, HasLen, SegmentReader};

/// The context of zstd for one unpack (C `malloc`, see above), rounded up.
pub(crate) const DCTX: usize = 128 << 10;

/// The longest string a load walks in a column's dictionary (a string of the loaded trace). A longer one (no real
/// client sends a span id or a tag of 16 KiB) refuses the load after the read that found it (D-g6l-7).
pub(crate) const MAX_TERM: usize = 16 << 10;

/// The longest string of a column: Tantivy cuts a longer key when it writes a column's dictionary
/// (`tantivy-stacker-0.27.0/src/shared_arena_hashmap.rs` 312-313: "Limit the key size to u16::MAX"). Every key of
/// every block of a dictionary has at most this many bytes, also a key of ANOTHER trace or of a dead span that sits in
/// the block a load unpacks (S2 of the review of `b3fa5b3`; `tests/gate6_load.rs`
/// `a_long_string_of_another_trace_stays_inside_the_reservation` fails when a Tantivy stops cutting).
pub(crate) const COLUMN_STRING: usize = u16::MAX as usize;

/// What one look-up of a string in a column's dictionary allocates for a moment (tantivy-columnar
/// `column/dictionary_encoded.rs` `ord_to_str`, tantivy-sstable `dictionary.rs` `ord_to_term`, `block_reader.rs`
/// `read_block`): a new buffer for the block of the dictionary that holds it (a writer closes a block after 4,000
/// bytes of keys: `delta.rs` 14, 183; so at most 4,000 bytes and one key of at most `COLUMN_STRING` bytes, of any
/// trace), the context of zstd when the block is packed, and the output strings: the first pass's (`MAX_TERM` from
/// its start; a key of up to `COLUMN_STRING` bytes grows it once before the load is refused) and the one
/// `FactColumns::fact` makes for each fact of the second pass (keys of at most `MAX_TERM`: it grows by doubling, the
/// old and the new for a moment).
pub(crate) const STR_LOOKUP: usize = DCTX + (4_096 + COLUMN_STRING + 1_024) + 4 * MAX_TERM + 1_024;

/// What one block of a packed file that the packed reader's cache keeps holds besides its bytes (`packed.rs`
/// `zstd_block`, `Cache::put` and `get`): the `Arc` of its `OwnedBytes` (40 bytes), its tick in the `BTreeMap` of the
/// cache's order (a node of 11 entries of 24 bytes is split at most once a level) and its slot in the `HashMap`.
const PACKED_ENTRY: usize = 1 << 10;

/// Since store 14 the postings (`.idx`) and positions (`.pos`) files are packed in blocks of `packed::BLOCK` logical
/// bytes (16 KiB; `packed.rs`, D-s2-2, F87). What a read of `len` bytes of such a file allocates
/// (`PackedFile::read_bytes`, `zstd_block`): a read inside one block unpacks that block (a list of its length, at most
/// `BLOCK`) and the store's cache keeps it; a read over several blocks unpacks each of them (the cache keeps them
/// when the read is at most a quarter of its budget, else the thread keeps the last one of the file) and puts them
/// together in a new list of `len` bytes. A raw block is not copied. The bytes of a range of `len` touch at most
/// `len / BLOCK + 2` blocks; the copy is counted for any range (where it starts in a block is not known). The blocks
/// the cache keeps outlive the read: a load holds this room until it ends.
pub(crate) fn packed_read(len: usize) -> usize {
    len + (len.div_ceil(crate::packed::BLOCK) + 1) * (crate::packed::BLOCK + PACKED_ENTRY)
}

/// What the packed reader may allocate once in a load besides its reads (`packed.rs`): the `HashMap` of the cache
/// grows when it is full (a new table while the old one is still there; bounded here for 2,048 entries: the cache's
/// budget, `packed::CACHE_BYTES`, holds 1,024 blocks of 16 KiB, and the last block of each file is shorter), the
/// list of the last blocks a thread keeps (`LAST`, at most 64 entries of 48 bytes), and the zstd context of the
/// thread (C `malloc`, made at the first unpack of a thread: `DCTX`).
pub(crate) fn packed_load() -> usize {
    crate::load::table_bytes(2 * (crate::packed::CACHE_BYTES / crate::packed::BLOCK), 56) + 2 * 64 * 48 + DCTX
}

/// A VInt of tantivy-common (`vint.rs`): 7 bits a byte, the low ones first, the LAST byte has bit 7 set.
fn vint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for (i, &x) in b.iter().enumerate().take(10) {
        v |= ((x & 127) as u64) << (7 * i);
        if x & 128 != 0 {
            *b = &b[i + 1..];
            return Some(v);
        }
    }
    None
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// The one `Arc` of the values of a column: the codec's reader inside its monotonic mapping (tantivy-columnar
/// `column_values/u64_based/mod.rs` 124-136, `bitpacked.rs` 170-190, `monotonic_column.rs` 43-49): 96 bytes
/// (bitpacked, blockwise linear) or 112 (linear) with its header, rounded up.
const VALUES_ARC: usize = 128;

/// The `Arc`s of a column of strings (tantivy-columnar `column/serialize.rs` 130-144, tantivy-sstable `dictionary.rs`
/// 312-313, `index/v3.rs` `load`): of its bytes (48), of the FST of its index (80; none when it has one block), of the
/// `Dictionary` (136, or 144 with no niche in its index's enum).
const STR_ARCS: usize = 48 + 80 + 144;

/// The optional index of a column (tantivy-columnar `column_index/optional_index/mod.rs` `open_optional_index`,
/// `deserialize_optional_index_block_metadatas`): the last 2 bytes are the count `n` of blocks with a value, a VInt
/// at the start the rows; the `n` metas of 4 bytes before the count (a u16 block id, a u16 count - 1). A list of
/// `BlockMeta` (12 bytes) with room for `n + 1`, grown (doubling) to the highest block id and to a block for each
/// 65,536 rows, made a box (a copy when it has room to spare), then an `Arc<[BlockMeta]>` (a copy): at most
/// 12 * (cap + 2 * len) + 2 * 16 bytes at once.
fn optional(o: &[u8]) -> Option<usize> {
    let n = u16_at(o, o.len().checked_sub(2)?)? as usize;
    let mut head = o;
    let rows = vint(&mut head)? as usize;
    let metas = o.len().checked_sub(2 + 4 * n)?;
    let mut top = 0usize;
    for k in 0..n {
        top = top.max(u16_at(o, metas + 4 * k)? as usize + 1);
    }
    let len = top.max(rows.div_ceil(1 << 16));
    let cap = (n + 1).max(2 * len);
    Some(12 * (cap + 2 * len) + 32)
}

/// The values of a column (tantivy-columnar `column_values/u64_based/mod.rs` `load_u64_based_column_values`): a
/// byte for the codec, then `ColumnStats` (`stats.rs`: VInts min, gcd, amplitude / gcd, rows). Bitpacked (0) and
/// linear (1): one `Arc` of their reader. Blockwise linear (2, `blockwise_linear.rs` `load`): the `Block`s (40 bytes)
/// of 512 rows each, read from the footer (its length: the last 4 bytes; at least 3 bytes a block), collected into a
/// list that grows from 4 by doubling (the old and the new list for a moment: 1.5 * cap), made a box (cap + blocks
/// for a moment), then an `Arc<[Block]>` (2 * blocks + 16 for a moment): at most 40 * (cap + blocks) + 16 bytes,
/// with cap the power of two at or above `blocks`. And the `Arc` of the reader (`VALUES_ARC`).
fn values(v: &[u8]) -> Option<usize> {
    let (&codec, mut rest) = v.split_first()?;
    let _min = vint(&mut rest)?;
    let _gcd = vint(&mut rest)?;
    let _amplitude = vint(&mut rest)?;
    let rows = vint(&mut rest)? as u32 as usize;
    match codec {
        0 | 1 => Some(VALUES_ARC),
        2 => {
            let footer = u32_at(v, v.len().checked_sub(4)?)? as usize;
            let blocks = rows.div_ceil(512).min(footer / 3);
            let cap = blocks.next_power_of_two().max(4);
            Some(VALUES_ARC + 40 * (cap + blocks) + 32)
        }
        _ => None,
    }
}

/// A column of numbers (u64, i64, bool), format V2 (tantivy-columnar `column/serialize.rs` `open_column_u64`): the
/// length of its index in the last 4 bytes, the index first (a byte for its kind: full, optional, many values), then
/// the values. Many values (`column_index/multivalued_index.rs`, V2): an optional index (its length in the last 4
/// bytes), then the start of each row's values (a column of values).
fn numbers(b: &[u8]) -> Option<usize> {
    let end = b.len().checked_sub(4)?;
    let ci = u32_at(b, end)? as usize;
    let (index, vals) = (b.get(..ci)?, b.get(ci..end)?);
    let index = match index.first()? {
        0 => 0,
        1 => optional(&index[1..])?,
        2 => {
            let m = &index[1..];
            let me = m.len().checked_sub(4)?;
            let ol = u32_at(m, me)? as usize;
            optional(m.get(..ol)?)? + values(m.get(ol..me)?)?
        }
        _ => return None,
    };
    Some(index + values(vals)?)
}

/// A column of strings (`column/serialize.rs` `open_column_bytes`): the length of its dictionary (an sstable) in the
/// last 4 bytes, the dictionary first, then a column of numbers (the term ordinals). The dictionary
/// (tantivy-sstable `dictionary.rs` `open`, `sstable_index_format` / `index/mod.rs`): its last 20 bytes are the
/// offset of its index, the count of terms and the version; version 3 only (`v3.rs`: an `Arc` of the FST of the
/// blocks, none when it has one block; version 2 decodes its whole index: refused). An `Arc` of the bytes, of the FST
/// and of the `Dictionary` (`STR_ARCS`).
fn strings(b: &[u8]) -> Option<usize> {
    let end = b.len().checked_sub(4)?;
    let dl = u32_at(b, end)? as usize;
    let dict = b.get(..dl)?;
    let version = u32_at(dict, dict.len().checked_sub(4)?)?;
    if version != 3 {
        return None;
    }
    Some(STR_ARCS + numbers(b.get(dl..end)?)?)
}

/// The bytes that opening the column of `handle` allocates (and holds while it is open), or `None` for a layout this
/// file does not know. The handle's bytes are a slice of the segment's file: no copy on a local folder
/// (`FileSlice::read_bytes` of a memory map). On a directory whose reads allocate (S3) this read would copy the
/// column with no reservation: a load never runs there (a load runs in a writer, and a writer's folder is local:
/// `Store::open`; `Store::open_on` has no writer). `None` also when the read fails.
pub(crate) fn column(handle: &DynamicColumnHandle) -> Option<usize> {
    let bytes = handle.file_slice().read_bytes().ok()?;
    let b = bytes.as_slice();
    match handle.column_type() {
        ColumnType::U64 | ColumnType::I64 | ColumnType::Bool => numbers(b),
        ColumnType::Str => strings(b),
        _ => None,
    }
}

/// What one look-up of a column by name allocates for a moment, before the open (tantivy
/// `fastfield/readers.rs` `resolve_field`, `dynamic_column_handle`; tantivy-columnar `columnar/reader/mod.rs`
/// `read_columns`): the name and its key a few times, the block of the dictionary of the columns (one key a column
/// of the schema: at most `dict` bytes) and its context of zstd, the ranges of its values and the list of handles.
pub(crate) fn lookup(name_len: usize, dict: usize) -> usize {
    8 * (name_len + 2) + 256 + 2 * dict + 16 * 40 + DCTX
}

/// An upper bound of the dictionary of the columns of a segment of `schema` (tantivy-columnar: one key
/// `name \0 type` and a range of two VInts for each column): the fast fields of Magpie's schema, none of them JSON.
pub(crate) fn columns_dictionary(schema: &tantivy::schema::Schema) -> Option<usize> {
    let mut n = 0usize;
    for (_, e) in schema.fields() {
        if e.is_fast() {
            if matches!(e.field_type(), tantivy::schema::FieldType::JsonObject(_)) {
                return None;
            }
            // Its key and range in the block, and its range and handle in the lists of a look-up.
            n += e.name().len() + 2 + 20 + 4 + 64;
        }
    }
    Some(n + 1_024)
}

/// The doc store of a segment (tantivy `store/footer.rs`, `store/index/skip_index.rs`, `store/index/block.rs`,
/// `store/compression_zstd_block.rs`, `compression_lz4_block.rs`): its footer (the last 28 bytes: u32 version, u64
/// offset of the skip index, u8 compressor, 15 zeros), its skip index, and the 4-byte prefix of a packed block (its
/// bytes once unpacked). Only these slices of the `.store` file are read: views of the memory map of a local folder
/// (`MmapDirectory`, the writer's `dir::IndexDir`), no copy; `held` bounds them for any other folder.
pub(crate) struct DocStore {
    file: tantivy::directory::FileSlice,
    data_len: usize,
    skip: tantivy::directory::OwnedBytes,
    /// The end offset in `skip` of each layer of the skip index, at most `MAX_LAYERS`.
    layers: [usize; MAX_LAYERS],
    n_layers: usize,
    /// 1: lz4, 4: zstd, 0: none.
    compressor: u8,
}

const MAX_LAYERS: usize = 16;

/// What `DocStore::open` may allocate before it knows the layout: the path of the file, the handle of the folder.
pub(crate) const DOC_STORE_OPEN: usize = 4 << 10;

/// What a document read of the doc store takes: the block it unpacks (its bytes, known before the read) and
/// whether zstd runs.
pub(crate) struct Block {
    /// Where the block starts in the data (the key of the reader's cache).
    pub start: usize,
    /// Its bytes once unpacked (the 4-byte prefix of a packed block; its length when not packed).
    pub unpacked: usize,
    pub zstd: bool,
}

impl DocStore {
    /// The doc store of `seg`. `None`: a layout this file does not know (version, compressor, more than 16 layers),
    /// or a read that failed.
    pub(crate) fn open(s: &tantivy::Searcher, seg: &SegmentReader) -> Option<DocStore> {
        let path = std::path::PathBuf::from(format!("{}.store", seg.segment_id().uuid_string()));
        let file = s.index().directory().open_read(&path).ok()?;
        let len = file.len();
        let foot = len.checked_sub(28)?;
        let footer = file.slice(foot..len).read_bytes().ok()?;
        let f = footer.as_slice();
        let version = u32_at(f, 0)?;
        let offset = u64::from_le_bytes(f.get(4..12)?.try_into().ok()?) as usize;
        let compressor = *f.get(12)?;
        if version != 2 || !matches!(compressor, 0 | 1 | 4) || offset > foot {
            return None;
        }
        // The skip index: a `Vec<VInt>` (a VInt count, then the end offset of each layer), then the layers.
        let all = file.slice(offset..foot).read_bytes().ok()?;
        let mut idx = all.as_slice();
        let n = vint(&mut idx)? as usize;
        if n > MAX_LAYERS {
            return None;
        }
        let mut layers = [0usize; MAX_LAYERS];
        for l in layers.iter_mut().take(n) {
            *l = vint(&mut idx)? as usize;
        }
        let skip = all.slice(all.len() - idx.len()..all.len());
        Some(DocStore { file, data_len: offset, skip, layers, n_layers: n, compressor })
    }

    /// What the slices it holds would take on a folder that copies them (none on a memory map).
    pub(crate) fn held(&self) -> usize {
        self.skip.len() + 28 + 64
    }

    /// The layers of the skip index (what `StoreReader::open` allocates grows with them).
    pub(crate) fn layers(&self) -> usize {
        self.n_layers
    }

    /// The block that holds `doc` (`SkipIndex::seek`, `CheckpointBlock::deserialize`, read here with no list): each
    /// layer is walked from where the checkpoint of the layer above starts, to the first checkpoint whose documents
    /// end after `doc`. The last layer gives the block's bytes in the data. `None`: not found, or a layout this file
    /// does not know.
    pub(crate) fn block(&self, doc: u32) -> Option<Block> {
        let skip = self.skip.as_slice();
        let mut at = 0usize;
        let mut found = None;
        let mut start_layer = 0usize;
        for l in 0..self.n_layers {
            let end = self.layers[l];
            let layer = skip.get(start_layer..end)?;
            let mut b = layer.get(at..)?;
            found = None;
            'blocks: while !b.is_empty() {
                let len = vint(&mut b)?;
                if len == 0 {
                    continue;
                }
                let mut d = vint(&mut b)? as u32;
                let mut byte = vint(&mut b)? as usize;
                for _ in 0..len {
                    let docs = vint(&mut b)? as u32;
                    let bytes = vint(&mut b)? as usize;
                    if d.checked_add(docs)? > doc {
                        found = Some((byte, byte.checked_add(bytes)?));
                        break 'blocks;
                    }
                    d += docs;
                    byte += bytes;
                }
            }
            let (s, _) = found?;
            at = s;
            start_layer = end;
        }
        let (start, end) = found?;
        if end > self.data_len || start >= end {
            return None;
        }
        let unpacked = match self.compressor {
            0 => end - start,
            _ => u32_at(self.file.slice(start..start + 4).read_bytes().ok()?.as_slice(), 0)? as usize,
        };
        Some(Block { start, unpacked, zstd: self.compressor == 4 })
    }
}

/// What `StoreReader::open` with a cache of one block allocates (tantivy `store/reader.rs` `open`,
/// `store/index/skip_index.rs` `SkipIndex::open`): the offsets of the layers (`Vec<VInt>`, then `Vec<u64>`), the list
/// of layers (32 bytes each, from 4 by doubling), the `Arc` of the skip index, and the cache (an LRU of one block:
/// its table and two nodes).
pub(crate) fn store_reader(layers: usize) -> usize {
    let cap = layers.next_power_of_two().max(4);
    2 * 8 * cap + 2 * 32 * cap + 4 * 1_024
}

/// What one read of a document allocates besides its block (tantivy `store/reader.rs` `get_document_bytes`): the
/// checkpoints of a block of the skip index for each layer (`CheckpointBlock`: room for 16 of 24 bytes; a block
/// holds 8), the `OwnedBytes` of the unpacked block and the node of the cache.
pub(crate) fn doc_read(layers: usize) -> usize {
    layers.max(1) * 2 * 16 * 24 + 40 + 64 + 512
}

/// The values of one stored document (tantivy `schema/document/de.rs`, `BinaryDocumentDeserializer`, doc store V2):
/// a VInt count, then for each value a field (u32, little endian), a type code and its bytes. Walked here with no
/// allocation; `f` gets each TEXT value of a top-level field (field, bytes). A nested value (an array, an object) is
/// skipped, its text values too. `None`: a type this file does not know, or bytes that end early.
pub(crate) fn walk_doc<'a>(doc: &'a [u8], mut f: impl FnMut(u32, &'a [u8])) -> Option<()> {
    let mut b = doc;
    let n = vint(&mut b)?;
    for _ in 0..n {
        let field = u32_at(b, 0)?;
        b = &b[4..];
        if let Some(text) = value(&mut b, 0)? {
            f(field, text);
        }
    }
    // A document is its values and nothing after them: bytes left over are a layout this walk does not know.
    b.is_empty().then_some(())
}

/// The depth of arrays and objects a walk follows (a span has at most 64 levels of JSON: D107).
const MAX_DEPTH: usize = 128;

/// One value (its type code and bytes) at `b`; Some(Some(text)) for a TEXT value.
fn value<'a>(b: &mut &'a [u8], depth: usize) -> Option<Option<&'a [u8]>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let (&code, rest) = b.split_first()?;
    *b = rest;
    let skip = |b: &mut &'a [u8], n: usize| -> Option<&'a [u8]> {
        let (x, r) = (b.get(..n)?, b.get(n..)?);
        *b = r;
        Some(x)
    };
    match code {
        // TEXT, a facet: a VInt length and the bytes.
        0 | 3 => {
            let len = vint(b)? as usize;
            let x = skip(b, len)?;
            Some((code == 0).then_some(x))
        }
        // u64, i64, a date (nanoseconds as i64 in V2), f64.
        1 | 2 | 5 | 6 => skip(b, 8).map(|_| None),
        // Bytes: a VInt length and the bytes.
        4 => {
            let len = vint(b)? as usize;
            skip(b, len).map(|_| None)
        }
        // bool
        9 => skip(b, 1).map(|_| None),
        // an IP address (u128)
        10 => skip(b, 16).map(|_| None),
        // null
        11 => Some(None),
        // an array: a VInt count and the values; an object: a VInt count of keys and values (a key is a TEXT value).
        12 | 13 => {
            let n = vint(b)?;
            for _ in 0..n {
                value(b, depth + 1)?;
            }
            Some(None)
        }
        // 7: a pre-tokenized text, 8: the old JSON object: not in a store of this build.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::load::counting;
    use crate::{Durability, Options, Span, Store};
    use tantivy::schema::Value as _;

    fn store(tag: &str, opts: Options, spans: Vec<Span>) -> crate::Result<(Store, std::path::PathBuf)> {
        let dir = std::env::temp_dir().join(format!("magpie-preflight-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = Store::open(&dir, Options { commit_interval: None, durability: Durability::None, ..opts })?;
        for c in spans.chunks(5_000) {
            st.write(c.to_vec())?;
        }
        st.commit()?;
        st.close()?;
        Ok((Store::open(&dir, Options { read_only: true, ..Default::default() })?, dir))
    }

    /// Spans with every kind of stored value: texts of many sizes (pieces on: own pieces and gaps), tags, and
    /// attributes and events with nested objects, arrays, numbers, booleans, nulls and texts.
    fn varied(n: usize) -> Vec<Span> {
        let shared: String = (0..300).map(|i| format!("sharedw{i} ")).collect();
        (0..n)
            .map(|i| {
                let mut s = Span::new(format!("t{}", i % 7), format!("s{i:05}"), "model_generation", (i as i64 % 5) * 3_600_000 + i as i64);
                s.input = format!("{shared}{}", (0..(i * 37) % 900).map(|k| format!("m{i}w{k} ")).collect::<String>());
                s.output = if i % 3 == 0 { String::new() } else { format!("answer {i} {}", "é".repeat(i % 50)) };
                s.tags = (0..i % 4).map(|k| format!("tag-{k}-{}", i % 11)).collect();
                s.attributes = Some(serde_json::json!({"n": i, "f": i as f64 / 3.0, "b": i % 2 == 0, "z": null, "s": format!("v{i}"), "a": [1, "two", {"three": [3.0, false, null]}], "o": {"deep": {"er": [i, -1i64]}}}));
                s.events = (i % 5 == 0).then(|| serde_json::json!([{"name": "e", "at": i, "attributes": {"k": "v"}}]));
                (s.ended_at, s.input_tokens) = ((i % 4 != 0).then_some(s.started_at + 10), i as u64 * 7);
                s
            })
            .collect()
    }

    /// The walk of a stored document gives each top-level text value of each field in the order Tantivy gives
    /// them, and refuses the bytes of a document cut short or with bytes after it.
    #[test]
    fn a_walk_gives_the_text_values_tantivy_gives() -> crate::Result<()> {
        let (st, dir) = store("walk", Options { pieces: true, ..Default::default() }, varied(400))?;
        let s = st.searcher();
        let mut docs = 0;
        for (ord, seg) in s.segment_readers().iter().enumerate() {
            let reader = seg.get_store_reader(0)?;
            for doc in 0..seg.max_doc() {
                let bytes = reader.get_document_bytes(doc)?;
                let mut walked: Vec<(u32, Vec<u8>)> = Vec::new();
                assert!(walk_doc(bytes.as_slice(), |f, v| walked.push((f, v.to_vec()))).is_some(), "document {doc} of segment {ord}");
                let d: tantivy::TantivyDocument = s.doc(tantivy::DocAddress::new(ord as u32, doc))?;
                let want: Vec<(u32, Vec<u8>)> = d.field_values().filter_map(|(f, v)| v.as_str().map(|t| (f.field_id(), t.as_bytes().to_vec()))).collect();
                assert_eq!(walked, want, "document {doc} of segment {ord}");
                let b = bytes.as_slice();
                assert!(walk_doc(&b[..b.len() - 1], |_, _| {}).is_none(), "a document cut short");
                let mut more = b.to_vec();
                more.push(0);
                assert!(walk_doc(&more, |_, _| {}).is_none(), "a byte after the document");
                docs += 1;
            }
        }
        assert!(docs >= 400, "{docs} documents walked");
        drop(st);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// Opening each column of a load allocates no more than its preflight bound (the counting allocator of the unit
    /// tests, this thread): columns that are full, optional and of many values, bitpacked and blockwise (starts that
    /// jump every 512 spans: a line for each block), and of strings. And the bound is not loose by more than a few
    /// hundred bytes a column. Then a segment of 400,000 spans: an optional index of several blocks of 65,536 rows
    /// (on a small segment it allocates under 50 bytes, less than the slack of the other parts of a bound).
    #[test]
    fn a_column_allocates_no_more_than_its_bound() -> crate::Result<()> {
        let mut spans = varied(3_000);
        for (i, s) in spans.iter_mut().enumerate().skip(400) {
            s.started_at = (i as i64 / 512) * 1_000_000_007 + (i as i64 % 512) * 1_000 + (i as i64 * 7 % 3);
            s.input_tokens = (i as u64 / 512) * 1_000_000_009 + (i as u64 % 512) * 17;
            s.ended_at = s.ended_at.map(|_| s.started_at + 10);
        }
        let (st, dir) = store("columns", Options { pieces: true, ..Default::default() }, spans)?;
        let (checked, blockwise, _) = check_columns(&st)?;
        eprintln!("{checked} columns checked, {blockwise} blockwise");
        assert!(blockwise >= 2 && checked >= 28, "{checked} columns, {blockwise} blockwise: the test does not cover them");
        drop(st);
        std::fs::remove_dir_all(dir)?;
        let many: Vec<Span> = (0..400_000)
            .map(|i| {
                let mut s = Span::new(format!("t{}", i / 8), format!("s{i:06}"), "tool_call", i as i64);
                s.ended_at = (i % 4 != 0).then_some(i as i64 + 5);
                s
            })
            .collect();
        // One segment: no bulk load (bulk.rs), which makes one per group.
        let (st, dir) = store("columns-many", Options { writer_heap_bytes: 1 << 30, load_memory_bytes: Some(0), ..Default::default() }, many)?;
        let (checked, _, blocks) = check_columns(&st)?;
        eprintln!("400,000 spans: {checked} columns checked, an optional index of {blocks} blocks");
        assert!(blocks >= 4, "the longest optional index has {blocks} blocks: the test does not cover a long one");
        drop(st);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// `a_column_allocates_no_more_than_its_bound` for each column of a load in each segment of `st`: (columns
    /// checked, blockwise ones, the most blocks of an optional index of a column of numbers).
    fn check_columns(st: &Store) -> crate::Result<(usize, usize, usize)> {
        let s = st.searcher();
        let (mut blockwise, mut checked, mut blocks) = (0, 0, 0);
        let dict = columns_dictionary(s.schema()).expect("no JSON column");
        for seg in s.segment_readers() {
            let ff = seg.fast_fields();
            for (name, ty) in crate::load::fact_columns() {
                let Some(h) = ff.dynamic_column_handle(name, ty)? else { continue };
                let bound = column(&h).expect("a layout the preflight knows");
                let bytes = h.file_slice().read_bytes()?.as_slice().to_vec();
                if ty != ColumnType::Str {
                    blockwise += usize::from(codec_of(&bytes) == Some(2));
                    blocks = blocks.max(optional_blocks(&bytes).unwrap_or(0));
                }
                let from = counting::mark();
                let open = h.open()?;
                let (held, peak) = counting::since(from);
                drop(open);
                assert!(peak as usize <= bound, "{name}: opening it allocated {peak} bytes at its peak, over its bound {bound}");
                assert!(bound <= peak as usize + 1_024 + bound / 8, "{name}: a bound of {bound} for {peak} bytes");
                assert!(held <= peak);
                // The look-up of the column by name, before the open.
                let from = counting::mark();
                drop(ff.dynamic_column_handle(name, ty)?);
                let (_, look) = counting::since(from);
                assert!(look as usize <= lookup(name.len(), dict) - DCTX, "{name}: its look-up allocated {look}");
                checked += 1;
            }
        }
        Ok((checked, blockwise, blocks))
    }

    /// The blocks of 65,536 rows of the optional index of a column of numbers (none for another kind of index).
    fn optional_blocks(b: &[u8]) -> Option<usize> {
        let end = b.len().checked_sub(4)?;
        let ci = u32_at(b, end)? as usize;
        let index = b.get(..ci)?;
        if *index.first()? != 1 {
            return None;
        }
        let mut o = &index[1..];
        Some((vint(&mut o)? as usize).div_ceil(1 << 16))
    }

    /// The codec of the values of a column of numbers (`numbers`), for the test above.
    fn codec_of(b: &[u8]) -> Option<u8> {
        let end = b.len().checked_sub(4)?;
        let ci = u32_at(b, end)? as usize;
        b.get(ci).copied()
    }

    /// The block that the preflight finds for each document is the one Tantivy unpacks: a cold reader with a cache
    /// of one block allocates that block's bytes (and less than `doc_read` more) to read the document. Small blocks
    /// (16 KiB) and documents of many sizes: hundreds of blocks, three layers of the skip index. And
    /// `StoreReader::open` allocates no more than `store_reader`.
    #[test]
    fn the_block_of_a_document_is_the_one_tantivy_unpacks() -> crate::Result<()> {
        for (tag, compression) in [("zstd", crate::Compression::Zstd(3)), ("lz4", crate::Compression::Lz4)] {
            let (st, dir) = store(&format!("blocks-{tag}"), Options { pieces: true, docstore_block_bytes: 16 << 10, compression, ..Default::default() }, varied(1_500))?;
            let s = st.searcher();
            let (mut docs, mut layers) = (0, 0);
            for seg in s.segment_readers() {
                let layout = DocStore::open(&s, seg).expect("a layout the preflight knows");
                layers = layers.max(layout.layers());
                for doc in 0..seg.max_doc() {
                    let block = layout.block(doc).expect("found");
                    let from = counting::mark();
                    let reader = seg.get_store_reader(1)?;
                    let (_, opened) = counting::since(from);
                    assert!(opened as usize <= store_reader(layout.layers()), "opening a reader allocated {opened}");
                    let from = counting::mark();
                    let bytes = reader.get_document_bytes(doc)?;
                    let (_, peak) = counting::since(from);
                    assert!(bytes.len() <= block.unpacked, "document {doc}: {} bytes in a block of {}", bytes.len(), block.unpacked);
                    let over = peak as usize - block.unpacked.min(peak as usize);
                    assert!(peak as usize >= block.unpacked && over <= doc_read(layout.layers()), "document {doc}: a read allocated {peak} for a block of {} (and {} more allowed)", block.unpacked, doc_read(layout.layers()));
                    docs += 1;
                }
            }
            eprintln!("{tag}: {docs} documents, {layers} layers");
            assert!(layers >= 3 && docs >= 1_500, "{tag}: {docs} documents in {layers} layers: the test does not cover them");
            drop(st);
            std::fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    /// tantivy-common `vint.rs` `serialize_into`: 7 bits a byte, low first, the stop bit on the last byte.
    fn write_vint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v % 128) as u8;
            v /= 128;
            if v == 0 {
                out.push(b | 128);
                return;
            }
            out.push(b);
        }
    }

    #[test]
    fn vints_read_as_tantivy_writes_them() {
        for v in [0u64, 1, 127, 128, 300, 16_383, 16_384, u32::MAX as u64, u64::MAX >> 1] {
            let mut buf = Vec::new();
            write_vint(v, &mut buf);
            buf.push(0xAA);
            let mut b = buf.as_slice();
            assert_eq!(vint(&mut b), Some(v), "{v}");
            assert_eq!(b, &[0xAA], "{v}: the bytes after it");
        }
        assert_eq!(vint(&mut &[1u8, 2][..]), None, "no stop bit");
    }
}
