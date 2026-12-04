//! The id map (disk step I, part 1): the format (`src/idmap_format.rs`) and the builder (`src/idmap_build.rs`).
//!
//! The two files are not in the library yet (`docs/disk/i-integration.md`): this test takes them by their path.
//!
//! Three references, none of them the builder:
//! - `reference`: the bytes of a map written the plain way from the lists themselves (its SHA-256 from `ring`);
//! - Tantivy's word list of the id field (`idmap_support::compare`): every id and every list;
//! - a term query of a searcher: the alive documents of an id.

#[allow(dead_code)]
#[path = "../src/idmap_build.rs"]
mod idmap_build;
#[allow(dead_code)]
#[path = "../src/idmap_format.rs"]
mod idmap_format;
mod idmap_support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use idmap_build::{Builder, Options, Summary, FAN_IN, MIN_BUDGET, SPILL_PREFIX};
use idmap_format::{self as format, Error, IdMap, Mem, Sha256, MODE_DUPLICATE, MODE_EMPTY, MODE_UNIQUE};
use idmap_support::{compare, fields_of, lookup, map_file, map_of_segment, Ids, Rng, Scratch};
use tantivy::collector::DocSetCollector;
use tantivy::merge_policy::NoMergePolicy;
use tantivy::query::TermQuery;
use tantivy::schema::{IndexRecordOption, NumericOptions, Schema, TextFieldIndexing, TextOptions, FAST};
use tantivy::{DocAddress, Index, IndexWriter, SegmentReader, TantivyDocument, Term};

// ---------------------------------------------------------------------------------------------------------------
// The reference: a map written the plain way, from the lists
// ---------------------------------------------------------------------------------------------------------------

/// One field as its lists: `lists[ordinal]` is the documents of that id. `None`: the column is not in the segment.
#[derive(Clone)]
struct Lists {
    id: u32,
    sha: [u8; 32],
    lists: Option<Vec<Vec<u32>>>,
}

/// The parts of one field before they are put into pages: a test changes one of them and seals the file again.
#[derive(Clone)]
struct Parts {
    id: u32,
    mode: u32,
    num_terms: u64,
    entries: u64,
    sha: [u8; 32],
    widths: [u32; 3],
    /// Unique: the document of each id. Duplicate: the starts of the lists and the end of the last.
    a: Vec<u64>,
    /// Duplicate: the counts.
    b: Vec<u64>,
    /// Duplicate: the lists.
    c: Vec<u8>,
}

fn leb(mut v: u32, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn bits_of(v: u64) -> u32 {
    let mut n = 0;
    while v >> n != 0 {
        n += 1;
    }
    n
}

fn list_bytes(list: &[u32]) -> Vec<u8> {
    let mut steps = Vec::new();
    let mut starts = Vec::new();
    for (i, doc) in list.iter().enumerate() {
        if i % 128 == 0 {
            starts.push(steps.len() as u64);
        }
        leb(doc - if i == 0 { 0 } else { list[i - 1] }, &mut steps);
    }
    if list.len() <= 128 {
        return steps;
    }
    let mut out = (starts.len() as u32).to_le_bytes().to_vec();
    for (run, start) in starts.iter().enumerate() {
        let last = list[(run * 128 + 127).min(list.len() - 1)];
        let before = if run == 0 { 0 } else { list[run * 128 - 1] };
        out.extend_from_slice(&last.to_le_bytes());
        out.extend_from_slice(&before.to_le_bytes());
        out.extend_from_slice(&start.to_le_bytes());
    }
    out.extend_from_slice(&steps);
    out
}

fn parts(max_doc: u32, field: &Lists) -> Parts {
    // A field whose column is absent has the hash all 0: there is no dictionary to hash.
    let sha = if field.lists.is_some() { field.sha } else { [0; 32] };
    let mut p = Parts { id: field.id, mode: MODE_EMPTY, num_terms: 0, entries: 0, sha, widths: [0; 3], a: vec![], b: vec![], c: vec![] };
    let Some(lists) = &field.lists else { return p };
    if lists.is_empty() {
        return p;
    }
    p.num_terms = lists.len() as u64;
    p.entries = lists.iter().map(|l| l.len() as u64).sum();
    if lists.iter().all(|l| l.len() == 1) {
        p.mode = MODE_UNIQUE;
        p.widths[0] = bits_of(u64::from(max_doc - 1));
        p.a = lists.iter().map(|l| u64::from(l[0])).collect();
        return p;
    }
    p.mode = MODE_DUPLICATE;
    for list in lists {
        p.a.push(p.c.len() as u64);
        p.b.push(list.len() as u64);
        p.c.extend_from_slice(&list_bytes(list));
    }
    p.a.push(p.c.len() as u64);
    p.widths[1] = bits_of(p.c.len() as u64);
    p.widths[2] = bits_of(p.b.iter().copied().max().unwrap());
    p
}

/// Bit by bit: value `i` is the bits `i * width ..` of the bytes, the lowest bit of a byte first.
fn pack(values: &[u64], width: u32) -> Vec<u8> {
    let mut out = vec![0u8; (values.len() * width as usize).div_ceil(8)];
    for (i, v) in values.iter().enumerate() {
        for bit in 0..width as usize {
            if v >> bit & 1 == 1 {
                let at = i * width as usize + bit;
                out[at / 8] |= 1 << (at % 8);
            }
        }
    }
    out
}

fn pages(logical: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for page in logical.chunks(4096) {
        out.extend_from_slice(page);
        out.extend_from_slice(&crc32fast::hash(page).to_le_bytes());
    }
    out
}

fn ring_sha(bytes: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().try_into().unwrap()
}

/// The file of these parts, every checksum right. The streams of a field are its packed `a`, its packed `b`, its `c`.
fn seal(max_doc: u32, fields: &[Parts]) -> Vec<u8> {
    let streams: Vec<[Vec<u8>; 3]> = fields
        .iter()
        .map(|p| {
            let a_width = if p.mode == MODE_UNIQUE { p.widths[0] } else { p.widths[1] };
            [pack(&p.a, a_width), pack(&p.b, p.widths[2]), p.c.clone()]
        })
        .collect();
    let mut at = 64 + 128 * fields.len() as u64;
    let mut descriptors = Vec::new();
    let mut body = Vec::new();
    for (p, streams) in fields.iter().zip(&streams) {
        let mut d = vec![0u8; 128];
        d[0..4].copy_from_slice(&p.id.to_le_bytes());
        d[4..8].copy_from_slice(&p.mode.to_le_bytes());
        d[8..16].copy_from_slice(&p.num_terms.to_le_bytes());
        d[16..24].copy_from_slice(&p.entries.to_le_bytes());
        for (i, stream) in streams.iter().enumerate() {
            let paged = pages(stream);
            d[24 + 16 * i..32 + 16 * i].copy_from_slice(&at.to_le_bytes());
            d[32 + 16 * i..40 + 16 * i].copy_from_slice(&(stream.len() as u64).to_le_bytes());
            at += paged.len() as u64;
            body.extend_from_slice(&paged);
        }
        for (i, width) in p.widths.iter().enumerate() {
            d[72 + 4 * i..76 + 4 * i].copy_from_slice(&width.to_le_bytes());
        }
        d[88..120].copy_from_slice(&p.sha);
        descriptors.extend_from_slice(&d);
    }
    let mut file = vec![0u8; 64];
    file[0..8].copy_from_slice(b"MAGPID01");
    file[8..12].copy_from_slice(&1u32.to_le_bytes());
    file[12..16].copy_from_slice(&(fields.len() as u32).to_le_bytes());
    file[16..20].copy_from_slice(&max_doc.to_le_bytes());
    file[24..32].copy_from_slice(&64u64.to_le_bytes());
    file[32..40].copy_from_slice(&(descriptors.len() as u64).to_le_bytes());
    file[40..48].copy_from_slice(&(at + 32).to_le_bytes());
    file[52..56].copy_from_slice(&crc32fast::hash(&descriptors).to_le_bytes());
    let crc = crc32fast::hash(&file);
    file[48..52].copy_from_slice(&crc.to_le_bytes());
    file.extend_from_slice(&descriptors);
    file.extend_from_slice(&body);
    let sha = ring_sha(&file);
    file.extend_from_slice(&sha);
    file
}

fn reference(max_doc: u32, fields: &[Lists]) -> Vec<u8> {
    seal(max_doc, &fields.iter().map(|f| parts(max_doc, f)).collect::<Vec<_>>())
}

/// The checksums of the header, of the descriptors and of the file made right again after a change of the header or
/// of a descriptor of a sealed file.
fn seal_again(file: &mut [u8]) {
    let len = file.len();
    let fields = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
    let crc = crc32fast::hash(&file[64..(64 + 128 * fields).min(len - 32)]);
    file[52..56].copy_from_slice(&crc.to_le_bytes());
    file[48..52].fill(0);
    let crc = crc32fast::hash(&file[..64]);
    file[48..52].copy_from_slice(&crc.to_le_bytes());
    let sha = ring_sha(&file[..len - 32]);
    file[len - 32..].copy_from_slice(&sha);
}

/// The builder's bytes for the same lists: the pairs pushed in a random order, some of them twice.
fn built(max_doc: u32, fields: &[Lists], options: &Options, rng: &mut Rng) -> (Vec<u8>, Summary) {
    let mut builder = Builder::new(max_doc, options).unwrap();
    for field in fields {
        let Some(lists) = &field.lists else {
            builder.absent(field.id).unwrap();
            continue;
        };
        let mut pairs: Vec<(u64, u32)> = lists.iter().enumerate().flat_map(|(ord, docs)| docs.iter().map(move |doc| (ord as u64, *doc))).collect();
        for i in (1..pairs.len()).rev() {
            pairs.swap(i, rng.below(i as u64 + 1) as usize);
        }
        let expected = if rng.below(4) == 0 { rng.below(pairs.len() as u64 * 2 + 2) } else { pairs.len() as u64 };
        let mut sorter = builder.field(field.id, lists.len() as u64, field.sha, expected).unwrap();
        for (i, (ord, doc)) in pairs.iter().enumerate() {
            sorter.push(*ord, *doc).unwrap();
            if i % 7 == 0 {
                sorter.push(*ord, *doc).unwrap(); // the same id twice on one document: once in the map
            }
        }
        sorter.finish().unwrap();
    }
    let mut out = Vec::new();
    let summary = builder.write(&mut out).unwrap();
    (out, summary)
}

/// A list of about `want` documents below `max_doc`, in order, each once.
fn random_list(rng: &mut Rng, max_doc: u32, want: u64) -> Vec<u32> {
    let want = want.min(u64::from(max_doc));
    let step = (u64::from(max_doc) / want.max(1)).max(1);
    let mut docs = Vec::new();
    let mut doc = rng.below(step);
    while (docs.len() as u64) < want && doc < u64::from(max_doc) {
        docs.push(doc as u32);
        doc += 1 + if rng.below(8) == 0 { rng.below(step * 4) } else { rng.below(step) };
    }
    docs
}

fn scratch_folders(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(SPILL_PREFIX)).count()
}

/// Every count and every list of a map, read through the cursor.
fn read_all<T: AsRef<[u8]>>(map: &IdMap<Mem<T>>, field_id: u32) -> format::Result<Vec<Vec<u32>>> {
    let field = map.field(field_id)?;
    let mut lists = Vec::new();
    for ord in 0..field.num_terms() {
        let count = field.count(ord)?;
        let mut list = field.list(ord)?;
        let mut docs = Vec::new();
        while let Some(doc) = list.next()? {
            docs.push(doc);
        }
        if docs.len() != count as usize {
            return Err(Error::Damaged(format!("ordinal {ord}: {} documents, count {count}", docs.len())));
        }
        lists.push(docs);
    }
    Ok(lists)
}

// ---------------------------------------------------------------------------------------------------------------
// The format
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn sha256_is_the_one_of_ring() {
    let mut rng = Rng(1);
    assert_eq!(idmap_support::hex(&Sha256::of(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    for len in (0..300).chain([1000, 4095, 4096, 4097, 100_000]) {
        let data = rng.bytes(len);
        assert_eq!(Sha256::of(&data), ring_sha(&data), "{len} bytes");
        // The same bytes in pieces of random lengths.
        let mut sha = Sha256::new();
        let mut at = 0;
        while at < data.len() {
            let take = (1 + rng.below(130) as usize).min(data.len() - at);
            sha.update(&data[at..at + take]);
            at += take;
        }
        assert_eq!(sha.finish(), ring_sha(&data), "{len} bytes in pieces");
    }
}

#[test]
fn numbers_of_the_format() {
    for (v, want) in [(0u64, 0), (1, 1), (2, 2), (3, 2), (4, 3), (255, 8), (256, 9), (u64::MAX, 64)] {
        assert_eq!(format::bits(v), want, "bits of {v}");
    }
    // ceil(log2(max_doc)): a segment of one document needs no bit.
    for (max_doc, want) in [(1u32, 0), (2, 1), (3, 2), (4, 2), (5, 3), (256, 8), (257, 9), (u32::MAX, 32)] {
        assert_eq!(format::doc_width(max_doc), want, "max_doc {max_doc}");
    }
    assert_eq!(format::packed_len(0, 9), Some(0));
    assert_eq!(format::packed_len(3, 3), Some(2));
    assert_eq!(format::packed_len(8, 3), Some(3));
    assert_eq!(format::packed_len(u64::MAX, 2), None);
    for (logical, want) in [(0u64, 0u64), (1, 5), (4096, 4100), (4097, 4105), (8192, 8200)] {
        assert_eq!(format::physical_len(logical), Some(want), "a stream of {logical} bytes");
    }
    for v in [0u32, 1, 127, 128, 16_383, 16_384, 2_097_151, 2_097_152, 268_435_455, 268_435_456, u32::MAX] {
        let mut mine = [0u8; 5];
        let n = format::put_varint(v, &mut mine);
        let mut want = Vec::new();
        leb(v, &mut want);
        assert_eq!(&mine[..n], want.as_slice(), "the LEB128 form of {v}");
        assert_eq!(format::varint_len(v), want.len() as u64, "the length of {v}");
    }
    assert_eq!(format::list_len(128, 300), 300);
    assert_eq!(format::list_len(129, 300), 4 + 2 * 16 + 300);
}

/// Where the bytes of the builder are not the bytes of the reference, for the message of a failed test.
fn difference(got: &[u8], want: &[u8], fields: &[Lists]) -> String {
    let at = got.iter().zip(want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
    let mut out = format!("the builder's {} bytes are not the reference's {}: the first other byte is {at}", got.len(), want.len());
    let (Ok(mine), Ok(theirs)) = (IdMap::open(Mem(got)), IdMap::open(Mem(want))) else {
        return out + "; one of the two does not open";
    };
    for (i, (a, b)) in mine.descriptors().zip(theirs.descriptors()).enumerate() {
        if a != b {
            out += &format!("; descriptor {i}: the builder has {a:?}, the reference {b:?}");
        }
    }
    for field in fields {
        let lists = field.lists.clone().unwrap_or_default();
        match read_all(&mine, field.id) {
            Ok(read) if read == lists => {}
            Ok(read) => {
                let ord = read.iter().zip(&lists).position(|(a, b)| a != b).unwrap_or(read.len().min(lists.len()));
                out += &format!("; field {}: {} lists read, {} written, the first other one is of ordinal {ord}: {:?} for {:?}", field.id, read.len(), lists.len(), read.get(ord), lists.get(ord));
            }
            Err(e) => out += &format!("; field {}: {e}", field.id),
        }
    }
    out
}

/// The fields of a random segment: one of each mode, in an order of ids that a test chooses.
fn random_fields(rng: &mut Rng, max_doc: u32) -> Vec<Lists> {
    let mut fields = Vec::new();
    for id in [1u32, 3, 4, 9] {
        let sha = rng.bytes(32).try_into().unwrap();
        let lists = match rng.below(5) {
            0 => None,
            // One document for each id.
            1 => Some((0..1 + rng.below(u64::from(max_doc).min(700))).map(|_| vec![rng.below(u64::from(max_doc)) as u32]).collect()),
            // Lists: ids with no document, with one, with a few, at the edges of a run of 128, and long ones.
            _ => {
                let ids = 1 + rng.below(60);
                let mut lists: Vec<Vec<u32>> = (0..ids)
                    .map(|_| {
                        let want = match rng.below(12) {
                            0 => 0,
                            1..=5 => 1,
                            6..=8 => 2 + rng.below(20),
                            9 => [127, 128, 129, 255, 256, 257, 384, 385][rng.below(8) as usize],
                            _ => 130 + rng.below(3000),
                        };
                        random_list(rng, max_doc, want)
                    })
                    .collect();
                if lists.iter().all(|l| l.len() == 1) {
                    lists[0] = random_list(rng, max_doc, 2); // else it is the other mode
                    if lists[0].len() == 1 {
                        lists[0].clear();
                    }
                }
                Some(lists)
            }
        };
        fields.push(Lists { id, sha, lists });
    }
    fields
}

#[test]
fn the_builder_writes_the_bytes_of_the_reference() {
    let scratch = Scratch::new("reference");
    let mut rng = Rng(7);
    let mut modes = BTreeMap::new();
    let (mut long_lists, mut with_scratch) = (0, 0);
    for round in 0..120 {
        let max_doc = match round % 6 {
            0 => 1,
            1 => 2 + rng.below(6) as u32,
            2 => 255 + rng.below(3) as u32,
            3 => 5_000 + rng.below(100_000) as u32,
            4 => 1 << 20,
            _ => u32::MAX,
        };
        let fields = random_fields(&mut rng, max_doc);
        let want = reference(max_doc, &fields);
        // In memory, and with a budget so small that the pairs go through scratch files.
        for budget in [8 << 20, MIN_BUDGET] {
            let (got, summary) = built(max_doc, &fields, &scratch.options(budget), &mut rng);
            assert!(got == want, "round {round}, max_doc {max_doc}, budget {budget}: {}", difference(&got, &want, &fields));
            assert_eq!((summary.file_length, summary.sha.as_slice()), (want.len() as u64, &want[want.len() - 32..]));
            with_scratch += usize::from(summary.spill_files > 0);
            assert_eq!(scratch_folders(scratch.path()), 0, "round {round}: a scratch folder is left");
        }
        // The reader gives the lists back, and the whole check agrees with the lists.
        let map = IdMap::open(Mem(&want)).unwrap();
        let checked = map.verify().unwrap();
        assert_eq!(checked.sha.as_slice(), &want[want.len() - 32..]);
        map.expect(max_doc, &[1, 3, 4, 9]).unwrap();
        assert!(map.expect(max_doc.wrapping_add(1), &[1, 3, 4, 9]).is_err() && map.expect(max_doc, &[1, 3, 4]).is_err());
        for (field, checked) in fields.iter().zip(&checked.fields) {
            let lists = field.lists.clone().unwrap_or_default();
            assert_eq!(read_all(&map, field.id).unwrap(), lists, "round {round}, field {}", field.id);
            let d = map.field(field.id).unwrap().descriptor();
            assert_eq!((d.dict_sha, d.num_terms), (if field.lists.is_some() { field.sha } else { [0; 32] }, lists.len() as u64));
            assert_eq!(checked.entries, lists.iter().map(|l| l.len() as u64).sum::<u64>());
            assert_eq!(u64::from(checked.max_count), lists.iter().map(|l| l.len() as u64).max().unwrap_or(0));
            *modes.entry(d.mode).or_insert(0) += 1;
            long_lists += checked.long_lists;
        }
        assert!(map.field(2).is_err(), "a field that the file does not have is an error, never an empty map");
    }
    // The generator made every shape often (a shape that is not made proves nothing).
    assert!(modes[&MODE_EMPTY] >= 20 && modes[&MODE_UNIQUE] >= 20 && modes[&MODE_DUPLICATE] >= 60, "{modes:?}");
    assert!(long_lists >= 200 && with_scratch >= 20, "{long_lists} long lists, {with_scratch} builds with scratch files");
}

#[test]
fn a_seek_reads_rows_of_the_table_and_one_run() {
    let mut rng = Rng(11);
    let max_doc = 3_000_000;
    let mut lists: Vec<Vec<u32>> = [0, 1, 2, 127, 128, 129, 255, 256, 257, 1000, 1024, 1025, 20_000].iter().map(|n| random_list(&mut rng, max_doc, *n)).collect();
    lists.push((0..700).collect()); // every document of a range: steps of 1, and the first document is 0
    lists.push(vec![max_doc - 1]);
    let file = reference(max_doc, &[Lists { id: 5, sha: [0; 32], lists: Some(lists.clone()) }]);
    let map = IdMap::open(Mem(&file)).unwrap();
    let field = map.field(5).unwrap();
    for (ord, docs) in lists.iter().enumerate() {
        let ord = ord as u64;
        let runs = docs.len().div_ceil(128).max(1);
        let most_rows = (usize::BITS - runs.leading_zeros()) as u64 + 3;
        // Targets: every document at an edge of a run and its neighbours, the ends, and random ones.
        let mut targets: BTreeSet<u32> = [0, 1, max_doc - 1, max_doc, u32::MAX].into();
        for i in (0..docs.len()).filter(|i| i % 128 <= 1 || i % 128 >= 126 || *i + 2 >= docs.len()) {
            targets.extend([docs[i].saturating_sub(1), docs[i], docs[i] + 1]);
        }
        targets.extend((0..200).map(|_| rng.below(u64::from(max_doc)) as u32));
        // One seek of a new cursor: the first document that is the target or more; at most one run is read.
        for target in &targets {
            let mut list = field.list(ord).unwrap();
            let want = docs.iter().copied().find(|doc| doc >= target);
            assert_eq!(list.seek(*target).unwrap(), want, "list {ord} ({} documents), seek {target}", docs.len());
            let (decoded, rows) = list.work();
            assert!(decoded <= 128 && rows <= most_rows, "list {ord}, seek {target}: {decoded} documents read, {rows} rows of the table");
            // The cursor goes on right after the document it gave.
            let next = want.and_then(|want| docs.iter().copied().find(|doc| *doc > want));
            assert_eq!(list.next().unwrap(), next, "list {ord}, the document after a seek of {target}");
        }
        // Seeks one after the other, each run is read at most once.
        let mut list = field.list(ord).unwrap();
        let mut at = 0;
        for target in &targets {
            let want = docs[at..].iter().position(|doc| doc >= target).map(|i| at + i);
            assert_eq!(list.seek(*target).unwrap(), want.map(|i| docs[i]), "list {ord}, seeks in order, {target}");
            at = want.map_or(docs.len(), |i| i + 1);
        }
        assert!(list.work().0 <= docs.len() as u64 + 128, "list {ord}: {} documents read for {} seeks in order", list.work().0, targets.len());
        // A random walk of seeks and steps against the list itself. A target below the cursor gives the next document.
        for _ in 0..20 {
            let mut list = field.list(ord).unwrap();
            let mut at = 0;
            for _ in 0..40 {
                if rng.below(3) == 0 {
                    assert_eq!(list.next().unwrap(), docs.get(at).copied(), "list {ord}, next at {at}");
                    at = (at + 1).min(docs.len());
                } else {
                    let near = docs.get(at.min(docs.len().saturating_sub(1))).copied().unwrap_or(0);
                    let target = match rng.below(4) {
                        0 => rng.below(u64::from(max_doc)) as u32,
                        1 => near.saturating_sub(rng.below(50) as u32),
                        _ => near + rng.below(100_000) as u32,
                    };
                    let want = docs[at..].iter().position(|doc| *doc >= target).map(|i| at + i);
                    assert_eq!(list.seek(target).unwrap(), want.map(|i| docs[i]), "list {ord}, at {at}, seek {target}");
                    at = want.map_or(docs.len(), |i| i + 1);
                }
            }
        }
        // The alive documents only: every third document is deleted.
        let alive = |doc: u32| doc % 3 != 0;
        let mut live = field.live(ord, alive).unwrap();
        assert_eq!(live.physical_count() as usize, docs.len());
        let want: Vec<u32> = docs.iter().copied().filter(|doc| alive(*doc)).collect();
        let mut got = Vec::new();
        while let Some(doc) = live.next().unwrap() {
            got.push(doc);
        }
        assert_eq!(got, want, "list {ord}: the alive documents");
        for target in targets.iter().take(60) {
            let mut live = field.live(ord, alive).unwrap();
            assert_eq!(live.seek(*target).unwrap(), want.iter().copied().find(|doc| doc >= target), "list {ord}: alive seek {target}");
        }
    }
    assert!(field.list(lists.len() as u64).is_err() && field.count(lists.len() as u64).is_err(), "an ordinal that the map does not have is an error");
}

#[test]
fn scratch_files_are_bounded_and_removed() {
    let scratch = Scratch::new("scratch");
    let mut rng = Rng(3);
    let max_doc = 2_000_000u32;
    // Over a million pairs with a budget that holds under 4,000: more than 16 x 16 buffers, so 16 runs become one
    // run, and 16 of those become one run again, before the last merge.
    let lists: Vec<Vec<u32>> = (0..15_300).map(|i| random_list(&mut rng, max_doc, if i % 51 == 0 { 3_000 } else { 20 })).collect();
    let pairs: u64 = lists.iter().map(|l| l.len() as u64).sum();
    assert!(pairs > 1_050_000, "{pairs} pairs");
    let fields = [Lists { id: 2, sha: [7; 32], lists: Some(lists) }];
    let want = reference(max_doc, &fields);
    let (got, summary) = built(max_doc, &fields, &scratch.options(MIN_BUDGET), &mut rng);
    assert!(got == want, "the bytes with scratch files are not the reference's");
    let buffers = pairs / 3_968;
    assert!(summary.spill_files > buffers + buffers / FAN_IN as u64, "{} scratch files for about {buffers} buffers: runs were merged", summary.spill_files);
    // On disk at one time: the runs that wait and the one a merge writes. Never more than three copies of the pairs.
    assert!(summary.spill_peak_bytes >= pairs * 8 && summary.spill_peak_bytes <= pairs * 8 * 3, "{} bytes of scratch files for {pairs} pairs", summary.spill_peak_bytes);
    assert_eq!(scratch_folders(scratch.path()), 0, "the scratch folder is gone after the build");

    // A builder that stops with an error, or that is dropped in the middle, leaves no folder either.
    let mut builder = Builder::new(10, &scratch.options(MIN_BUDGET)).unwrap();
    let mut sorter = builder.field(1, 5, [0; 32], 100_000).unwrap();
    for i in 0..30_000u32 {
        sorter.push(u64::from(i % 5), i % 10).unwrap();
    }
    assert_eq!(scratch_folders(scratch.path()), 1, "30,000 pairs do not fit: a scratch folder is there");
    assert!(matches!(sorter.push(5, 0), Err(Error::Damaged(_))), "an ordinal that the dictionary does not have");
    assert!(matches!(sorter.push(0, 10), Err(Error::Damaged(_))), "a document that the segment does not have");
    drop(sorter);
    drop(builder);
    assert_eq!(scratch_folders(scratch.path()), 0, "the scratch folder is gone after a builder that did not finish");

    // What a stopped process left: `sweep` removes folders with the scratch name, and nothing else.
    let left = scratch.path().join(format!("{SPILL_PREFIX}123-00ff"));
    std::fs::create_dir(&left).unwrap();
    std::fs::write(left.join("0.run"), b"left").unwrap();
    std::fs::write(scratch.path().join("meta.json"), b"{}").unwrap();
    std::fs::create_dir(scratch.path().join("traces")).unwrap();
    std::fs::write(scratch.path().join(format!("{SPILL_PREFIX}a-file")), b"a file, not a folder").unwrap();
    assert_eq!(idmap_build::sweep(scratch.path()).unwrap(), 1);
    let mut names: Vec<String> = std::fs::read_dir(scratch.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, [format!("{SPILL_PREFIX}a-file"), "meta.json".to_string(), "traces".to_string()]);
    assert_eq!(idmap_build::sweep(&scratch.path().join("not-there")).unwrap(), 0);
}

#[test]
fn the_builder_refuses_what_it_cannot_do() {
    let scratch = Scratch::new("refuse");
    assert!(matches!(Builder::new(5, &scratch.options(MIN_BUDGET - 1)), Err(Error::Limit(_))), "a budget below the least");
    let mut builder = Builder::new(5, &scratch.options(MIN_BUDGET)).unwrap();
    builder.absent(3).unwrap();
    assert!(matches!(builder.absent(3), Err(Error::Limit(_))), "a field id twice");
    assert!(matches!(builder.field(2, 1, [0; 32], 1).map(|_| ()), Err(Error::Limit(_))), "a field id that goes back");
    assert!(matches!(builder.field(4, (1 << 32) + 1, [0; 32], 1).map(|_| ()), Err(Error::Limit(_))), "more ids than 2^32");
    // A column with no id is an empty map.
    builder.field(4, 0, [9; 32], 0).unwrap().finish().unwrap();
    let mut out = Vec::new();
    let summary = builder.write(&mut out).unwrap();
    assert_eq!(summary.fields.iter().map(|d| d.mode).collect::<Vec<_>>(), [MODE_EMPTY, MODE_EMPTY]);
    assert_eq!(out.len(), 64 + 2 * 128 + 32);
    IdMap::open(Mem(&out)).unwrap().verify().unwrap();
    // No field at all: a header and a trailer.
    let mut out = Vec::new();
    Builder::new(0, &scratch.options(MIN_BUDGET)).unwrap().write(&mut out).unwrap();
    assert_eq!(out, reference(0, &[]));
    IdMap::open(Mem(&out)).unwrap().verify().unwrap();
}

// ---------------------------------------------------------------------------------------------------------------
// A damaged map is refused
// ---------------------------------------------------------------------------------------------------------------

/// Small maps with every kind of part: one document for each id; lists with a long one; a column that is absent.
fn small_maps() -> Vec<(u32, Vec<Lists>)> {
    let mut rng = Rng(5);
    let unique: Vec<Vec<u32>> = (0..40).map(|i| vec![(i * 7 + 3) % 40]).collect();
    let mut lists = vec![vec![0], vec![], vec![4, 9, 300], random_list(&mut rng, 5_000, 300), vec![4_999], random_list(&mut rng, 5_000, 129)];
    lists.extend((0..30).map(|_| random_list(&mut rng, 5_000, 3)));
    vec![
        (40, vec![Lists { id: 0, sha: [1; 32], lists: Some(unique) }]),
        (5_000, vec![Lists { id: 2, sha: [2; 32], lists: Some(lists) }, Lists { id: 6, sha: [0; 32], lists: None }]),
        (1, vec![Lists { id: 1, sha: [3; 32], lists: Some(vec![vec![0]]) }, Lists { id: 2, sha: [4; 32], lists: Some(vec![vec![0], vec![], vec![0]]) }]),
    ]
}

#[test]
fn a_changed_bit_is_refused_and_never_a_wrong_answer() {
    let (mut by_open, mut by_read, mut variants) = (0u64, 0u64, 0u64);
    for (max_doc, fields) in small_maps() {
        let file = reference(max_doc, &fields);
        IdMap::open(Mem(&file)).unwrap().verify().unwrap();
        for at in 0..file.len() {
            for bit in 0..8 {
                let mut changed = file.clone();
                changed[at] ^= 1 << bit;
                variants += 1;
                // The whole check refuses every one.
                assert!(IdMap::open(Mem(&changed)).and_then(|map| map.verify()).is_err(), "byte {at} bit {bit} of {}: the whole check passed", file.len());
                // The reads of a query: an error, or the right answer. A changed bit before the trailer is seen by
                // the open or by a read of the page it is in.
                let Ok(map) = IdMap::open(Mem(&changed)) else {
                    by_open += 1;
                    continue;
                };
                let mut seen = false;
                for field in &fields {
                    match read_all(&map, field.id) {
                        Ok(lists) => assert_eq!(lists, field.lists.clone().unwrap_or_default(), "byte {at} bit {bit}: a wrong answer from field {}", field.id),
                        Err(_) => seen = true,
                    }
                }
                by_read += u64::from(seen);
                assert!(seen || at >= file.len() - 32, "byte {at} bit {bit} of {}: no read saw the change", file.len());
            }
        }
    }
    assert!(by_open > 4_000 && by_read > 4_000, "{variants} changed files: {by_open} refused by the open, {by_read} by a read");
}

#[test]
fn a_cut_or_longer_file_is_refused() {
    for (max_doc, fields) in small_maps() {
        let file = reference(max_doc, &fields);
        for len in 0..file.len() {
            assert!(IdMap::open(Mem(&file[..len])).is_err(), "the first {len} of {} bytes opened", file.len());
        }
        for more in [1usize, 4, 32, 4100] {
            let mut longer = file.clone();
            longer.extend(std::iter::repeat_n(0u8, more));
            assert!(IdMap::open(Mem(&longer)).is_err(), "{more} bytes after the file opened");
        }
        let mut twice = file.clone();
        twice.extend_from_slice(&file);
        assert!(IdMap::open(Mem(&twice)).is_err());
    }
}

#[test]
fn another_version_or_flag_is_unknown() {
    let (max_doc, fields) = small_maps().remove(1);
    let file = reference(max_doc, &fields);
    let unknown = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut changed = file.clone();
        change(&mut changed);
        seal_again(&mut changed);
        matches!(IdMap::open(Mem(&changed)), Err(Error::Unknown(_)))
    };
    assert!(unknown(&|f| f[8] = 2), "version 2");
    assert!(unknown(&|f| f[20] = 1), "a flag of the header");
    assert!(unknown(&|f| f[63] = 1), "a reserved byte of the header");
    assert!(unknown(&|f| f[64 + 4] = 3), "mode 3 of a field");
    assert!(unknown(&|f| f[64 + 84] = 1), "a flag of a field");
    assert!(unknown(&|f| f[64 + 127] = 1), "a reserved byte of a field");
    // The mark of the file is not a version: other bytes there are not an id map.
    let mut other = file.clone();
    other[7] = b'2';
    seal_again(&mut other);
    assert!(matches!(IdMap::open(Mem(&other)), Err(Error::Damaged(_))));
}

/// Wrong content with every checksum right: a fault of a builder, not of a disk. The whole check must refuse each
/// one. The second value says if the reads of a query must see it too (a fault in the form of a list), or cannot.
#[test]
fn wrong_content_with_right_checksums_is_refused() {
    let mut rng = Rng(9);
    let max_doc = 5_000u32;
    let long = random_list(&mut rng, max_doc, 300);
    let lists = vec![vec![7], vec![4, 9, 300], vec![], long.clone(), vec![max_doc - 1], vec![1, 2]];
    let good = parts(max_doc, &Lists { id: 2, sha: [2; 32], lists: Some(lists.clone()) });
    let start = |ord: usize| good.a[ord] as usize;
    let long_steps = start(3) + 4 + 3 * 16;
    type Change<'a> = Box<dyn Fn(&mut Parts) + 'a>;
    let cases: Vec<(&str, bool, Change<'_>)> = vec![
        ("a document twice (a step of 0)", true, Box::new(move |p| p.c[start(1) + 1] = 0)),
        ("a document after the last of the segment", true, Box::new(move |p| p.c[start(4)] += 1)),
        ("a number cut at the end of a list", true, Box::new(move |p| p.c[start(1) + 3] |= 0x80)),
        ("a count one too high", true, Box::new(|p| p.b[1] += 1)),
        ("a count one too low", true, Box::new(|p| p.b[1] -= 1)),
        ("a count of 0 for a list with bytes", true, Box::new(|p| p.b[0] = 0)),
        ("a list start moved by one byte", true, Box::new(|p| p.a[2] -= 1)),
        ("a list start before the one before it", true, Box::new(|p| p.a[1] = 0)),
        ("a byte after the last list", false, Box::new(|p| p.c.push(0))),
        ("a table with a run too many", true, Box::new(move |p| p.c[start(3)] += 1)),
        ("a table whose first run names another last document", true, Box::new(move |p| p.c[start(3) + 4] ^= 1)),
        ("a table whose second run goes on after another document", true, Box::new(move |p| p.c[start(3) + 4 + 16 + 4] ^= 1)),
        ("a table whose second run starts at another byte", true, Box::new(move |p| p.c[start(3) + 4 + 16 + 8] ^= 1)),
        ("a table whose first run does not start at byte 0", true, Box::new(move |p| p.c[start(3) + 4 + 8] = 1)),
        ("a step of a long list changed", true, Box::new(move |p| p.c[long_steps + 200] ^= 1)),
        ("more pairs in the descriptor than in the lists", false, Box::new(|p| p.entries += 1)),
        ("counts one bit wider than they need", false, Box::new(|p| p.widths[2] += 1)),
        ("a number with a byte too many", true, Box::new(move |p| {
            // The list of id 0 was [7]: now the two bytes 0x87 0x00, the same number in a form with one byte more.
            p.c.splice(0..1, [0x87, 0x00]);
            for from in &mut p.a[1..] {
                *from += 1;
            }
        })),
    ];
    for (what, by_read, change) in cases {
        let mut p = good.clone();
        change(&mut p);
        // The width of the list starts follows the length of the lists, so that only the planted fault is wrong.
        p.widths[1] = bits_of(p.c.len() as u64);
        let file = seal(max_doc, &[p]);
        let map = IdMap::open(Mem(&file)).unwrap_or_else(|e| panic!("{what}: the open refused it ({e}), the case tests nothing"));
        assert!(matches!(map.verify(), Err(Error::Damaged(_))), "{what}: the whole check passed");
        assert_eq!(read_all(&map, 2).is_err(), by_read, "{what}: the reads of a query");
    }

    // A map of lists where every id has one document: the other mode is its form.
    let mut p = parts(max_doc, &Lists { id: 2, sha: [2; 32], lists: Some(vec![vec![1, 2], vec![3]]) });
    (p.c, p.a, p.b, p.entries) = (vec![1, 3], vec![0, 1, 2], vec![1, 1], 2);
    p.widths = [0, 2, 1];
    let file = seal(max_doc, &[p]);
    let map = IdMap::open(Mem(&file)).unwrap();
    assert_eq!(read_all(&map, 2).unwrap(), [[1], [3]]);
    assert!(matches!(map.verify(), Err(Error::Damaged(_))), "lists of one document each passed the whole check");

    // One document for each id: a document after the last of the segment; bits after the last value.
    let unique = parts(5, &Lists { id: 1, sha: [1; 32], lists: Some(vec![vec![4], vec![0], vec![2]]) });
    assert_eq!((unique.mode, unique.widths[0]), (MODE_UNIQUE, 3));
    let mut p = unique.clone();
    p.a[1] = 5;
    let file = seal(5, &[p]);
    let map = IdMap::open(Mem(&file)).unwrap();
    assert!(map.verify().is_err() && map.field(1).unwrap().list(1).is_err(), "document 5 of a segment of 5");
    assert_eq!(map.field(1).unwrap().list(0).unwrap().next().unwrap(), Some(4), "the other ids still read");
    let mut file = seal(5, &[unique]);
    let last = 64 + 128 + 1; // 3 values of 3 bits: 9 bits, the second byte has 1 used bit
    file[last] |= 0x80;
    let crc = crc32fast::hash(&file[64 + 128..64 + 128 + 2]);
    file[64 + 128 + 2..64 + 128 + 6].copy_from_slice(&crc.to_le_bytes());
    seal_again(&mut file);
    let map = IdMap::open(Mem(&file)).unwrap();
    assert_eq!(read_all(&map, 1).unwrap(), [[4], [0], [2]]);
    assert!(matches!(map.verify(), Err(Error::Damaged(_))), "a bit after the last value passed the whole check");

    // The header and the descriptors: refused by the open, before any stream is read.
    let file = seal(max_doc, &[good.clone(), parts(max_doc, &Lists { id: 6, sha: [0; 32], lists: None })]);
    IdMap::open(Mem(&file)).unwrap().verify().unwrap();
    let refused = |what: &str, change: &dyn Fn(&mut Vec<u8>)| {
        let mut changed = file.clone();
        change(&mut changed);
        seal_again(&mut changed);
        assert!(matches!(IdMap::open(Mem(&changed)), Err(Error::Damaged(_))), "{what}: the open took it");
    };
    let d = 64; // the first descriptor
    refused("a stream that is not right after the part before it", &|f| f[d + 24] += 4);
    refused("the two fields in the wrong order of ids", &|f| f[d] = 7);
    refused("the same field id twice", &|f| f[d] = 6);
    refused("a width of the list starts that is not the least", &|f| f[d + 76] += 1);
    refused("a width of documents in a map of lists", &|f| f[d + 72] = 1);
    refused("a stream of counts one byte longer", &|f| f[d + 48] += 1);
    refused("no id and lists", &|f| f[d + 8..d + 16].fill(0));
    refused("more pairs than ids times documents", &|f| f[d + 16 + 7] = 1);
    refused("17 fields", &|f| f[12] = 17);
    refused("one field more than the descriptors hold", &|f| f[12] = 3);
    refused("descriptors that are not after the header", &|f| f[24] = 65);
    refused("a file length of one byte more", &|f| f[40] = f[40].wrapping_add(1));
    refused("an empty map with an id", &|f| f[d + 128 + 8] = 1);
    // `max_doc` is not checked against the lists by the open; the whole check and the reads see a document after it.
    let mut fewer = file.clone();
    fewer[16..20].copy_from_slice(&4_999u32.to_le_bytes());
    seal_again(&mut fewer);
    let map = IdMap::open(Mem(&fewer)).unwrap();
    assert!(map.verify().is_err() && read_all(&map, 2).is_err(), "document 4,999 of a segment of 4,999");
}

// ---------------------------------------------------------------------------------------------------------------
// Against Tantivy's word lists: new segments, deletes, merges
// ---------------------------------------------------------------------------------------------------------------

/// The id fields as the store has them (`span.rs`, `exact`): one term with no position, a column, the stored value.
fn id_schema() -> Schema {
    let raw = TextFieldIndexing::default().set_tokenizer("raw").set_fieldnorms(false).set_index_option(IndexRecordOption::Basic);
    let exact = TextOptions::default().set_indexing_options(raw).set_fast("raw").set_stored();
    let mut b = Schema::builder();
    b.add_u64_field("doc_type", NumericOptions::default().set_indexed() | FAST);
    b.add_text_field("trace_id", exact.clone());
    b.add_u64_field("n", FAST);
    b.add_text_field("span_id", exact);
    b.build()
}

struct Shadow {
    index: Index,
    writer: IndexWriter,
    fields: Vec<(u32, String)>,
    written: Arc<AtomicUsize>,
    merged: Arc<AtomicUsize>,
    /// Every (trace id, span id) that was written, with how often; for the absent ids of a look-up.
    ids: BTreeSet<String>,
    scratch: Scratch,
}

impl Shadow {
    fn new(budget: usize) -> Shadow {
        let scratch = Scratch::new("shadow");
        let schema = id_schema();
        let fields = fields_of(&schema, &["trace_id", "span_id"]);
        let (written, merged) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let plugin = Ids { fields: fields.clone(), options: scratch.options(budget), written: written.clone(), merged: merged.clone() };
        let index = Index::builder().schema(schema).register_plugin(Arc::new(plugin)).create_in_ram().unwrap();
        let writer: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        Shadow { index, writer, fields, written, merged, ids: BTreeSet::new(), scratch }
    }

    fn add(&mut self, doc_type: u64, trace: Option<&str>, span: Option<&str>) {
        let schema = self.index.schema();
        let mut doc = TantivyDocument::default();
        doc.add_u64(schema.get_field("doc_type").unwrap(), doc_type);
        doc.add_u64(schema.get_field("n").unwrap(), self.ids.len() as u64);
        for (name, value) in [("trace_id", trace), ("span_id", span)] {
            if let Some(value) = value {
                doc.add_text(schema.get_field(name).unwrap(), value);
                self.ids.insert(value.to_string());
            }
        }
        self.writer.add_document(doc).unwrap();
    }

    fn delete(&mut self, field: &str, value: &str) {
        self.writer.delete_term(Term::from_field_text(self.index.schema().get_field(field).unwrap(), value));
    }

    /// Commits, and checks every segment: the map that the plugin wrote is whole, is the map of the segment's column
    /// file byte for byte, equals the word list of each id field (deleted documents too), and every look-up of an
    /// alive document gives what a term query of a searcher gives. Gives (segments, ids compared, pairs compared).
    fn commit_and_check(&mut self, what: &str) -> (usize, u64, u64) {
        self.writer.commit().unwrap();
        let searcher = self.index.reader().unwrap().searcher();
        let (mut keys, mut pairs) = (0, 0);
        let mut maps = Vec::new();
        for reader in searcher.segment_readers() {
            let map = map_file(reader);
            map.verify().unwrap_or_else(|e| panic!("{what}: {e}"));
            let ids: Vec<u32> = self.fields.iter().map(|(id, _)| *id).collect();
            map.expect(reader.max_doc(), &ids).unwrap();
            let (again, _) = map_of_segment(reader, &self.fields, &self.scratch.options(MIN_BUDGET));
            let on_disk = reader.open_read(tantivy::index::SegmentComponent::Custom("ids".into())).unwrap().read_bytes().unwrap();
            assert!(again.as_slice() == on_disk.as_slice(), "{what}: the map of the plugin is not the map of the column file");
            for (id, name) in &self.fields {
                let equal = compare(reader, name, *id, &map).unwrap_or_else(|e| panic!("{what}: segment {}: {e}", reader.segment_id().short_uuid_string()));
                keys += equal.keys;
                pairs += equal.pairs;
            }
            maps.push(map);
        }
        // Each map is the map of its own column file, and of no other segment's.
        let names: Vec<(u32, &str)> = self.fields.iter().map(|(id, name)| (*id, name.as_str())).collect();
        let fast = |reader: &SegmentReader| reader.open_read(tantivy::index::SegmentComponent::FastFields).unwrap();
        for (i, (reader, map)) in searcher.segment_readers().iter().zip(&maps).enumerate() {
            idmap_build::check_columns(fast(reader), &names, map).unwrap_or_else(|e| panic!("{what}: {e}"));
            for (j, other) in searcher.segment_readers().iter().enumerate() {
                let both_empty = [map, &maps[j]].iter().all(|m| m.descriptors().all(|d| d.mode == MODE_EMPTY));
                if i != j && !(both_empty && reader.max_doc() == other.max_doc()) {
                    assert!(idmap_build::check_columns(fast(other), &names, map).is_err(), "{what}: the map of segment {i} passed as the map of segment {j}");
                }
            }
        }
        // The alive documents of every id that was ever written, and of ids that never were.
        let absent = ["", "no such id", "t-0000\u{0}", "T-0000", "t-000", "t-00000", "\u{10ffff}"];
        for (id, name) in &self.fields {
            let field = self.index.schema().get_field(name).unwrap();
            for key in self.ids.iter().map(String::as_str).chain(absent) {
                let query = TermQuery::new(Term::from_field_text(field, key), IndexRecordOption::Basic);
                let want: BTreeSet<DocAddress> = searcher.search(&query, &DocSetCollector).unwrap().into_iter().collect();
                let mut got = BTreeSet::new();
                for (segment, (reader, map)) in searcher.segment_readers().iter().zip(&maps).enumerate() {
                    got.extend(lookup(reader, name, *id, map, key.as_bytes()).into_iter().map(|doc| DocAddress::new(segment as u32, doc)));
                }
                assert_eq!(got, want, "{what}: the alive documents of {name} = {key:?}");
            }
        }
        (searcher.segment_readers().len(), keys, pairs)
    }

    fn merge_all(&mut self) {
        let segments = self.index.searchable_segment_ids().unwrap();
        self.writer.merge(&segments).wait().unwrap();
    }
}

fn readers(index: &Index) -> Vec<SegmentReader> {
    index.reader().unwrap().searcher().segment_readers().to_vec()
}

/// Ids of many forms: hex of several lengths, random printable bytes, Unicode of every plane, ids that are a start
/// of another id, ids that differ in case or in one last byte.
fn odd_ids(rng: &mut Rng, n: usize) -> Vec<String> {
    let scripts: [&[char]; 6] = [
        &['\u{e9}', '\u{df}', '\u{f1}', '\u{130}', '\u{131}'],
        &['\u{4e2d}', '\u{6587}', '\u{3042}', '\u{30ab}', '\u{d55c}'],
        &['\u{5d0}', '\u{627}', '\u{e01}', '\u{e49}', '\u{94d}'],
        &['\u{1f600}', '\u{1f9d1}', '\u{200d}', '\u{1f680}', '\u{10000}', '\u{10ffff}'],
        &['\u{301}', '\u{308}', 'e', 'a', '\u{2028}', '\u{feff}'],
        &['\u{0}', '\u{1}', '\t', '\n', ' ', '"', '\\', '\u{7f}'],
    ];
    let mut ids = BTreeSet::new();
    while ids.len() < n {
        let id = match rng.below(6) {
            0 => {
                let len = [4, 8, 16, 32][rng.below(4) as usize];
                idmap_support::hex(&rng.bytes(len))
            }
            1 => {
                let len = 1 + rng.below(40) as usize;
                rng.bytes(len).iter().map(|b| (b' ' + b % 95) as char).collect()
            }
            2 => {
                let script = scripts[rng.below(6) as usize];
                (0..1 + rng.below(12)).map(|_| script[rng.below(script.len() as u64) as usize]).collect()
            }
            // A start of an id that is there, or that id and more.
            3 if !ids.is_empty() => {
                let other: &String = ids.iter().nth(rng.below(ids.len() as u64) as usize).unwrap();
                let cut = other.char_indices().map(|(i, _)| i).nth(rng.below(other.chars().count() as u64) as usize).unwrap_or(0);
                if rng.below(2) == 0 && cut > 0 { other[..cut].to_string() } else { format!("{other}{}", rng.below(10)) }
            }
            4 => format!("{}{}", ["Trace", "trace", "TRACE"][rng.below(3) as usize], rng.below(30)),
            _ => "x".repeat(1 + rng.below(3_000) as usize),
        };
        if !id.is_empty() {
            ids.insert(id);
        }
    }
    ids.into_iter().collect()
}

fn shadow_run(budget: usize) {
    let mut rng = Rng(21);
    let mut s = Shadow::new(budget);

    // 1. Plain traces: every span id once in the segment (one document for each id), trace ids in lists.
    for i in 0..600 {
        s.add(0, Some(&format!("t-{:04}", i / 7)), Some(&format!("s-{i:05}")));
    }
    assert_eq!(s.commit_and_check("plain traces").0, 1);
    let first = map_file(&readers(&s.index)[0]);
    assert_eq!(first.descriptors().map(|d| d.mode).collect::<Vec<_>>(), [MODE_DUPLICATE, MODE_UNIQUE], "trace ids in lists, span ids one each");

    // 2. Ids of every form, each trace with 1 to 5 spans.
    let ids = odd_ids(&mut rng, 900);
    for (i, span) in ids.iter().enumerate() {
        s.add(0, Some(&ids[i - i % (1 + i % 5)]), Some(span));
    }
    s.commit_and_check("ids of every form");

    // 3. Copies and collisions: the same span id in two traces, the same (trace, span) twice in one segment and again
    // in the next one, a trace id that is also a span id.
    for round in 0..2 {
        for i in 0..40 {
            s.add(0, Some(&format!("copy-t{}", i % 4)), Some(&format!("copy-s{}", i % 10)));
            s.add(0, Some(&format!("copy-t{}", i % 3)), Some("same-span"));
            s.add(0, Some("copy-s1"), Some(&format!("copy-t{round}")));
        }
        s.commit_and_check("copies");
    }

    // 4. Documents with one id or none: a summary and a score have a trace id and no span id; a session row has neither.
    for i in 0..50 {
        s.add(1, Some(&format!("t-{i:04}")), None);
        s.add(2, Some(&format!("t-{:04}", i % 5)), None);
        s.add(5, None, None);
    }
    s.commit_and_check("documents with one id or none");
    for _ in 0..3 {
        s.add(5, None, None);
    }
    s.commit_and_check("a segment with no id at all");
    let no_ids = readers(&s.index).into_iter().find(|reader| reader.max_doc() == 3).expect("the segment of three rows");
    assert_eq!(map_file(&no_ids).descriptors().map(|d| d.mode).collect::<Vec<_>>(), [MODE_EMPTY, MODE_EMPTY], "no column: an empty map for each field");

    // 5. A long trace: 1,000 spans in one segment, between spans of other traces, so its list has a table and steps
    // of several sizes.
    for i in 0..3_000 {
        s.add(0, Some(if i % 3 == 0 { "long-trace" } else { "t-0001" }), Some(&format!("long-{i}")));
    }
    s.commit_and_check("a long trace");

    // 6. Deletes without a merge: the map of a segment does not change, the alive bits do.
    let written = s.written.load(Ordering::Relaxed);
    s.delete("trace_id", "t-0003");
    s.delete("trace_id", "long-trace");
    s.delete("span_id", "s-00100");
    s.delete("span_id", "same-span");
    s.delete("trace_id", &ids[5]);
    let (segments, keys, pairs) = s.commit_and_check("deletes, no merge");
    assert_eq!(s.written.load(Ordering::Relaxed), written, "a delete writes no map");
    assert!(readers(&s.index).iter().filter(|r| r.has_deletes()).count() >= 4, "the deletes are in segments that still hold the documents");
    assert!(segments >= 7 && keys > 4_000 && pairs > 8_000, "{segments} segments, {keys} ids, {pairs} pairs compared");

    // 7. A merge of all segments, with the deleted documents: the map of the new segment is made from the new column.
    s.merge_all();
    let (segments, keys, after) = s.commit_and_check("the merge of all segments");
    assert_eq!((segments, s.merged.load(Ordering::Relaxed)), (1, 1));
    assert!(after < pairs && keys > 4_000, "the merged segment has no deleted document: {after} pairs, {pairs} before");
    assert!(!readers(&s.index)[0].has_deletes());

    // 8. On after the merge: delete then add of the same id in one commit, add then delete, and a second merge.
    s.delete("trace_id", "t-0010");
    s.add(0, Some("t-0010"), Some("again-1"));
    s.add(0, Some("t-0011"), Some("again-2"));
    s.delete("span_id", "again-2");
    s.add(0, Some("t-0011"), Some("again-2"));
    s.commit_and_check("delete and add in one commit");
    s.merge_all();
    let (segments, ..) = s.commit_and_check("the second merge");
    assert_eq!((segments, s.merged.load(Ordering::Relaxed)), (1, 2));
    // Every segment that was ever written or merged got one map.
    assert_eq!(s.written.load(Ordering::Relaxed), 8);
}

#[test]
fn maps_of_new_and_merged_segments_equal_the_word_lists() {
    shadow_run(8 << 20);
}

/// The same with the least budget: the builder inside Tantivy's segment writer and merger goes through scratch files.
#[test]
fn maps_built_with_scratch_files_inside_tantivy_equal_the_word_lists() {
    shadow_run(MIN_BUDGET);
}

/// Facts of Tantivy 0.27.0 that the plan of the integration stands on (`docs/disk/i-integration.md`).
#[test]
fn the_plugins_of_an_index_are_fixed_when_it_is_made() {
    let plugin = |scratch: &Scratch| {
        Arc::new(Ids { fields: fields_of(&id_schema(), &["trace_id", "span_id"]), options: scratch.options(MIN_BUDGET), written: Default::default(), merged: Default::default() })
    };
    let scratch = Scratch::new("plugins");
    // An index made WITHOUT the plugin: a writer with the plugin registered later is refused.
    let plain = scratch.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    drop(Index::builder().schema(id_schema()).create_in_dir(&plain).unwrap());
    let mut index = Index::open_in_dir(&plain).unwrap();
    index.register_plugin(plugin(&scratch));
    let refused = index.writer_with_num_threads::<TantivyDocument>(1, 20_000_000).map(|_| ()).unwrap_err();
    assert!(matches!(refused, tantivy::TantivyError::UnexpectedPlugin(_)), "{refused}");

    // An index made WITH the plugin: its `meta.json` names the extension; an open does not bring the plugin back.
    let with = scratch.path().join("with");
    std::fs::create_dir(&with).unwrap();
    {
        let index = Index::builder().schema(id_schema()).register_plugin(plugin(&scratch)).create_in_dir(&with).unwrap();
        let mut writer: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
        let mut doc = TantivyDocument::default();
        doc.add_text(index.schema().get_field("trace_id").unwrap(), "t");
        writer.add_document(doc).unwrap();
        writer.commit().unwrap();
        writer.wait_merging_threads().unwrap();
    }
    let meta = std::fs::read_to_string(with.join("meta.json")).unwrap();
    assert!(meta.contains("\"persisted_custom_extensions\"") && meta.contains("\"ids\""), "{meta}");
    let ids: Vec<_> = std::fs::read_dir(&with).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".ids")).collect();
    assert_eq!(ids.len(), 1, "one map file for the one segment");
    let mut index = Index::open_in_dir(&with).unwrap();
    assert!(index.custom_plugins().is_empty());
    let refused = index.writer_with_num_threads::<TantivyDocument>(1, 20_000_000).map(|_| ()).unwrap_err();
    assert!(matches!(refused, tantivy::TantivyError::MissingPlugin(_)), "{refused}");
    // A reader needs no plugin: it reads the map file as a file of the segment.
    let reader = &readers(&index)[0];
    map_file(reader).verify().unwrap();
    // With the plugin registered again the writer opens, and the map file is in the list of the segment's files.
    index.register_plugin(plugin(&scratch));
    let writer: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
    // The list that the store takes the files of a commit from (`store.rs` `live_files`): the map file is in it.
    let files = index.load_metas().unwrap().list_segment_files();
    assert_eq!(files.iter().filter(|f| f.extension().is_some_and(|e| e == "ids")).count(), 1, "{files:?}");
    writer.wait_merging_threads().unwrap();
}

/// Where the word list and the column of an id field do NOT hold the same ids, in Tantivy 0.27.0: the limits of
/// "the map finds what the word list found". Each one is a decision of the cutover (`docs/disk/i-readers.md`).
#[test]
fn where_the_column_and_the_word_list_differ() {
    let index = Index::create_in_ram(id_schema());
    let mut writer: IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
    let field = index.schema().get_field("trace_id").unwrap();
    let long = "y".repeat(tantivy::tokenizer::MAX_TOKEN_LEN + 1);
    let longest = "z".repeat(tantivy::tokenizer::MAX_TOKEN_LEN);
    for id in ["", "plain", long.as_str(), longest.as_str()] {
        let mut doc = TantivyDocument::default();
        doc.add_text(field, id);
        writer.add_document(doc).unwrap();
    }
    writer.commit().unwrap();
    let reader = &readers(&index)[0];
    let terms = reader.inverted_index(field).unwrap().terms().num_terms();
    let column = reader.fast_fields().str("trace_id").unwrap().unwrap();
    let in_terms = |id: &str| reader.inverted_index(field).unwrap().terms().term_ord(id.as_bytes()).unwrap().is_some();
    let in_column = |id: &str| column.dictionary().term_ord(id.as_bytes()).unwrap().is_some();
    // An id of the most bytes that a term can have (65,530) is in both.
    assert!(in_terms(&longest) && in_column(&longest) && in_terms("plain") && in_column("plain"));
    // An id of one byte more is dropped from the word list (Tantivy logs a warning) and is in the column.
    assert!(!in_terms(&long) && in_column(&long), "an id of {} bytes", long.len());
    // The empty id.
    assert_eq!((in_terms(""), in_column("")), (true, true), "the empty id: (word list, column)");
    assert_eq!((terms, column.num_terms()), (3, 4));
}
