//! Share only identical chunks seen in distinct traces. Recipes and compressed
//! chunks live in an immutable group, never in a mutable span's ownership.
use super::pages::{get, put, Pages};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use tantivy::SegmentReader;
const GROUP: usize = 64 << 20;
const DOC: usize = 1 << 20;
const PAYLOAD: usize = 128 << 10;

fn chunks<'a>(mut bytes: &'a [u8], mut f: impl FnMut(&'a [u8])) {
    // Shift out older bytes to find the same boundary after an insertion.
    while !bytes.is_empty() {
        let mut n = bytes.len().min(4096);
        let mut h = 0u64;
        for (i, b) in bytes[..n].iter().enumerate().skip(192) {
            let x = (*b as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15);
            h = (h << 1).wrapping_add(x ^ (x >> 27));
            if i >= 255 && h & 1023 == 0 {
                n = i + 1;
                break;
            }
        }
        f(&bytes[..n]);
        bytes = &bytes[n..];
    }
}
fn literal(b: &[u8], out: &mut Vec<u8>) {
    if !b.is_empty() {
        put((b.len() as u64) << 1, out);
        out.extend_from_slice(b)
    }
}
fn restore(mut r: &[u8], mut payload: impl FnMut(usize, &mut Vec<u8>)) -> Vec<u8> {
    let mut raw = vec![];
    while !r.is_empty() {
        let op = get(&mut r) as usize;
        let id = op >> 1;
        if op & 1 == 1 {
            payload(id, &mut raw)
        } else {
            raw.extend_from_slice(&r[..id]);
            r = &r[id..]
        }
    }
    raw
}
struct Group {
    recipes: Pages,
    payload: Pages,
    refs: usize,
    saved_raw: usize,
}
fn pack(rows: &[(u64, Vec<u8>)]) -> Group {
    // HashMap verifies byte equality even on collisions.
    let mut map = HashMap::new();
    for (trace, row) in rows {
        chunks(row, |b| {
            if b.len() >= 256 {
                let x = map.entry(b).or_insert((*trace, false, None));
                if x.0 != *trace {
                    x.1 = true;
                }
            }
        })
    }
    let mut refs = 0;
    let mut saved_raw = 0;
    let mut shared = vec![];
    let recipes = rows
        .iter()
        .map(|(_, row)| {
            let mut start = 0;
            let mut at = 0;
            let mut out = vec![];
            chunks(row, |b| {
                if let Some((_, true, id)) = map.get_mut(b) {
                    literal(&row[start..at], &mut out);
                    refs += 1;
                    if id.is_some() {
                        saved_raw += b.len()
                    }
                    let i = id.get_or_insert_with(|| {
                        shared.push(b);
                        shared.len() - 1
                    });
                    put((*i as u64) << 1 | 1, &mut out);
                    start = at + b.len();
                }
                at += b.len();
            });
            literal(&row[start..], &mut out);
            out
        })
        .collect::<Vec<_>>();
    Group {
        recipes: Pages::pack(recipes.iter().map(Vec::as_slice), DOC),
        payload: Pages::pack(shared, PAYLOAD),
        refs,
        saved_raw,
    }
}
enum Layout<'a> {
    Plain(&'a Pages),
    Shared(&'a Group),
}
impl<'a> Layout<'a> {
    fn pick(plain: &'a Pages, shared: &'a Group) -> Self {
        if shared.recipes.size() + shared.payload.size() < plain.size() {
            Self::Shared(shared)
        } else {
            Self::Plain(plain)
        }
    }
    fn size(&self) -> usize {
        match self {
            Self::Plain(p) => p.size(),
            Self::Shared(g) => g.recipes.size() + g.payload.size(),
        }
    }
    fn read(&self, doc: usize) -> Vec<u8> {
        match self {
            Self::Plain(p) => p.read(doc),
            Self::Shared(g) => restore(&g.recipes.read(doc), |id, out| {
                out.extend(g.payload.read(id))
            }),
        }
    }
}

pub fn measure(seg: &SegmentReader) -> Value {
    let store = seg.get_store_reader(1).unwrap();
    let cold_store = seg.get_store_reader(0).unwrap();
    let mut report = super::Trials::new(3);
    let traces = seg.fast_fields().str("trace_id").unwrap().unwrap();
    let mut start = 0;
    let (mut recipe, mut payload, mut refs, mut saved, mut groups) = (0, 0, 0, 0, 0);
    let mut blocks = vec![];
    let mut control = 0usize;
    let mut chosen = 0usize;
    let mut reads = vec![];
    while start < seg.max_doc() {
        let mut size = 0;
        let mut rows = vec![];
        while start < seg.max_doc() && size < GROUP {
            let bytes = store.get_document_bytes(start).unwrap().as_slice().to_vec();
            let trace = traces.term_ords(start).next().unwrap();
            rows.push((trace, bytes));
            size += rows.last().unwrap().1.len();
            start += 1;
        }
        let g = pack(&rows);
        // Control for recompression and the change to page boundaries.
        let plain = Pages::pack(rows.iter().map(|r| r.1.as_slice()), DOC);
        let checked = plain.decode();
        assert!(checked.len() == rows.len() && rows.iter().zip(&checked).all(|(r, b)| r.1 == *b));
        control += plain.size();
        let selection = Layout::pick(&plain, &g);
        chosen += selection.size();
        recipe += g.recipes.size();
        payload += g.payload.size();
        groups += 1;
        refs += g.refs;
        saved += g.saved_raw;
        let recs = g.recipes.decode();
        let pool = g.payload.decode();
        assert_eq!(rows.len(), recs.len());
        if super::read_trial() {
            // OS cache warm. No decoded pages reused across document requests.
            let first = start - rows.len() as u32;
            for i in (0..rows.len()).step_by(rows.len().div_ceil(16)) {
                report.compare(&rows[i].1, |side| match side {
                    0 => cold_store
                        .get_document_bytes(first + i as u32)
                        .unwrap()
                        .as_slice()
                        .to_vec(),
                    1 => plain.read(i),
                    _ => {
                        let mut cache = HashMap::new();
                        restore(&g.recipes.read(i), |id, b| {
                            let page = g.payload.page(id);
                            let (base, rows) =
                                cache.entry(page).or_insert_with(|| g.payload.records(page));
                            b.extend_from_slice(&rows[id - *base]);
                        })
                    }
                })
            }
        }
        for (i, ((_, row), rec)) in rows.iter().zip(recs.iter()).enumerate() {
            let mut pages = HashSet::new();
            let got = restore(rec, |id, out| {
                pages.insert(g.payload.page(id));
                out.extend_from_slice(&pool[id])
            });
            assert!(got == *row, "document mismatch");
            blocks.push(1 + pages.len());
            reads.push(
                g.recipes.bytes(g.recipes.page(i))
                    + pages.iter().map(|&p| g.payload.bytes(p)).sum::<usize>(),
            );
            if i.is_multiple_of(4096) {
                assert!(selection.read(i) == *row);
                assert!(
                    restore(&g.recipes.read(i), |id, out| out.extend(g.payload.read(id))) == *row
                )
            }
        }
    }
    if super::read_trial() {
        report.emit("doc");
    }
    blocks.sort_unstable();
    reads.sort_unstable();
    let q = |x: &[usize], p: usize| {
        x.get(x.len().saturating_sub(1) * p / 100)
            .copied()
            .unwrap_or(0)
    };
    json!({"docs":blocks.len(),"groups":groups,"repacked":control+groups*24+16,"choose_per_group":chosen+groups*24+16,"bytes":recipe+payload+groups*24+16,
 "payload_bytes":payload,"refs":refs,"raw_reused":saved,"pages_p50":q(&blocks,50),"pages_p95":q(&blocks,95),
 "pages_max":blocks.last(),"cold_bytes_p95":q(&reads,95)})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skip_sharing_if_the_directory_costs_more() {
        let rows = vec![(2, b"plain".to_vec())];
        let plain = Pages::pack(rows.iter().map(|r| r.1.as_slice()), DOC);
        let shared = pack(&rows);
        let selected = Layout::pick(&plain, &shared);
        assert!(matches!(selected, Layout::Plain(_)));
        assert_eq!(selected.read(0), rows[0].1);
    }
    #[test]
    fn sharing_requires_a_second_trace() {
        let common = vec![19; 8192];
        let mut rows = vec![(0, common.clone()), (0, common.clone())];
        assert_eq!(pack(&rows).refs, 0);
        rows.push((3, common));
        let g = pack(&rows);
        assert!(g.refs >= 3);
        for (i, (_, v)) in rows.iter().enumerate() {
            assert_eq!(
                restore(&g.recipes.read(i), |id, b| b.extend(g.payload.read(id))),
                *v
            );
        }
    }
    #[test]
    fn deleted_only_marker_disappears_on_rebuild() {
        let shared = vec![7; 4096];
        let mut secret = shared.clone();
        secret.extend_from_slice(b"deleted-only");
        let before = pack(&[(3, secret), (4, shared.clone())]);
        assert!(before.refs > 0);
        let after = pack(&[(4, shared.clone())]);
        assert_eq!(after.refs, 0);
        assert!(after.payload.decode().is_empty());
        assert_eq!(restore(&after.recipes.read(0), |_, _| panic!()), shared)
    }
}
