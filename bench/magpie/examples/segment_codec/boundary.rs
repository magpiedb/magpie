//! One dictionary per field of an immutable segment. No first-owner span.
//! The existing term dictionary supplies the ordinal. Words point to boundaries,
//! boundaries to sorted (doc, slot) pairs. Each slot covers 32 positions.
use super::pages::{get, put, Pages};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use tantivy::{postings::Postings, schema::IndexRecordOption, DocSet, SegmentReader, TERMINATED};

type Hit = (u32, u32, u32); // document, position, term
type List = Vec<(u32, u32)>;
fn collect(seg: &SegmentReader, field: &str, mut consume: impl FnMut(u32, &List)) -> usize {
    let inv = seg
        .inverted_index(seg.schema().get_field(field).unwrap())
        .unwrap();
    let mut terms = inv.terms().stream().unwrap();
    let mut ord = 0;
    let mut positions = vec![];
    let mut hits = vec![];
    while terms.advance() {
        let mut list = inv
            .read_postings_from_terminfo(terms.value(), IndexRecordOption::WithFreqsAndPositions)
            .unwrap();
        hits.clear();
        while list.doc() != TERMINATED {
            let d = list.doc();
            list.positions(&mut positions);
            assert_eq!(list.term_freq() as usize, positions.len());
            hits.extend(positions.iter().map(|p| (d, *p)));
            list.advance();
        }
        consume(ord, &hits);
        ord += 1;
    }
    ord as usize
}
struct Index {
    words: Pages,
    uses: Pages,
    seams: usize,
    distinct: usize,
}
fn build(mut hits: Vec<Hit>, terms: usize) -> Index {
    hits.sort_unstable();
    let mut dictionary = HashMap::<Vec<(u32, u8)>, u32>::new();
    let mut words = vec![Vec::new(); terms];
    let mut last = vec![0; terms];
    let mut uses = Vec::<Vec<u8>>::new();
    let mut previous = Vec::<u32>::new();
    let mut seams = 0;
    let mut key = Vec::new();
    for group in hits.chunk_by(|a, b| a.0 == b.0 && a.1 / 32 == b.1 / 32) {
        seams += 1;
        key.clear();
        key.extend(group.iter().map(|&(_, pos, term)| (term, (pos % 32) as u8)));
        let id = if let Some(id) = dictionary.get(&key) {
            *id
        } else {
            let id = u32::try_from(uses.len()).unwrap();
            for &(term, offset) in &key {
                let t = term as usize;
                put(
                    ((id - last[t]) as u64) << 5 | u64::from(offset),
                    &mut words[t],
                );
                last[t] = id;
            }
            dictionary.insert(key.clone(), id);
            uses.push(vec![]);
            previous.push(0);
            id
        };
        let (doc, pos, _) = group[0];
        let r = &mut uses[id as usize];
        put((doc - previous[id as usize]) as u64, r);
        put((pos / 32) as u64, r);
        previous[id as usize] = doc;
    }
    drop(hits);
    drop(dictionary);
    Index {
        words: Pages::pack(words.iter().map(Vec::as_slice), 16384),
        uses: Pages::pack(uses.iter().map(Vec::as_slice), 16384),
        seams,
        distinct: uses.len(),
    }
}

fn expand(mut row: &[u8], mut locations: impl FnMut(usize, &mut dyn FnMut(&[u8]))) -> List {
    let mut id = 0usize;
    let mut hits = vec![];
    while !row.is_empty() {
        let delta = get(&mut row);
        id += (delta >> 5) as usize;
        let offset = (delta & 31) as u32;
        locations(id, &mut |mut bytes| {
            let mut doc = 0;
            while !bytes.is_empty() {
                doc += get(&mut bytes) as u32;
                let slot = get(&mut bytes) as u32;
                hits.push((doc, slot * 32 + offset))
            }
        });
    }
    hits.sort_unstable();
    hits
}
// A word that spans many location pages can use its own ordered postings.
// Keep the same dictionary for every other term, charging even unused entries.
fn direct(list: &List) -> Vec<u8> {
    let mut out = vec![1];
    let (mut d, mut p) = (0, 0);
    for &(doc, pos) in list {
        put((doc - d) as u64, &mut out);
        if doc != d {
            p = 0;
        }
        put((pos - p) as u64, &mut out);
        d = doc;
        p = pos;
    }
    out
}
fn undirect(mut b: &[u8]) -> List {
    let (mut d, mut p) = (0, 0);
    let mut out = vec![];
    while !b.is_empty() {
        let delta = get(&mut b) as u32;
        if delta > 0 {
            p = 0
        }
        d += delta;
        p += get(&mut b) as u32;
        out.push((d, p));
    }
    out
}
pub fn measure(seg: &SegmentReader, field: &str) -> Value {
    let mut hits = vec![];
    let terms = collect(seg, field, |ord, list| {
        hits.extend(list.iter().map(|&(d, p)| (d, p, ord)))
    });
    let total = hits.len();
    let ix = build(hits, terms);
    // Verify every term, including every position, against a fresh traversal.
    let words = ix.words.decode();
    let uses = ix.uses.decode();
    let mut max_pages = 0;
    let mut samples = vec![];
    let mut n = 0;
    let mut hybrid = vec![];
    let mut direct_terms = 0usize;
    let mut worst = 0;
    let mut pages_hybrid = vec![];
    assert_eq!(
        collect(seg, field, |ord, list| {
            let t = ord as usize;
            let mut pages = HashSet::new();
            let got = expand(&words[t], |id, visit| {
                pages.insert(ix.uses.page(id));
                visit(&uses[id])
            });
            assert!(got == *list, "expanded posting differs");
            n += got.len();
            if pages.len() >= 8 {
                direct_terms += 1;
                hybrid.push(direct(list));
                pages_hybrid.push(1);
            } else {
                let mut indirect = vec![0];
                indirect.extend_from_slice(&words[t]);
                hybrid.push(indirect);
                pages_hybrid.push(pages.len() + 1);
            }
            // Cold fan-out with an in-memory directory and no cache across terms.
            samples.push(1 + pages.len());
            max_pages = max_pages.max(1 + pages.len());
            if t.is_multiple_of(4096) {
                let row = ix.words.read(t);
                assert!(row == words[t]);
            }
        }),
        terms
    );
    assert_eq!(n, total);
    let encoded = Pages::pack(hybrid.iter().map(Vec::as_slice), 16384);
    let decoded = encoded.decode();
    assert_eq!(decoded.len(), terms);
    // No original word postings are used by the hybrid decoder.
    for (i, row) in decoded.iter().enumerate() {
        let check = match row[0] {
            0 => expand(&row[1..], |id, f| f(&uses[id])),
            1 => undirect(&row[1..]),
            _ => unreachable!(),
        };
        assert!(check == expand(&words[i], |id, f| f(&uses[id])));
        worst = worst.max(encoded.bytes(encoded.page(i)));
    }
    if super::read_trial() && terms > 0 {
        let inv = seg
            .inverted_index(seg.schema().get_field(field).unwrap())
            .unwrap();
        let mut stream = inv.terms().stream().unwrap();
        let mut candidates = vec![];
        // Keep a deterministic spread plus the most frequent words.
        while stream.advance() {
            candidates.push(stream.value().clone());
        }
        let mut frequent = (0..terms).collect::<Vec<_>>();
        frequent.sort_unstable_by_key(|&i| (std::cmp::Reverse(candidates[i].doc_freq), i));
        frequent.truncate(16);
        for (kind, selection) in [
            ("common", frequent),
            ("spread", (0..terms).step_by(terms.div_ceil(64)).collect()),
        ] {
            let mut report = super::Trials::new(3);
            for i in selection {
                let want = expand(&words[i], |id, f| f(&uses[id]));
                report.compare(&want, |side| match side {
                    0 => {
                        let mut p = inv
                            .read_postings_from_terminfo(
                                &candidates[i],
                                IndexRecordOption::WithFreqsAndPositions,
                            )
                            .unwrap();
                        let mut out = Vec::new();
                        let mut pos = vec![];
                        while p.doc() != TERMINATED {
                            p.positions(&mut pos);
                            out.extend(pos.iter().map(|v| (p.doc(), *v)));
                            p.advance();
                        }
                        out
                    }
                    1 => expand(&words[i], |id, f| f(&uses[id])),
                    _ => {
                        if decoded[i][0] == 1 {
                            undirect(&decoded[i][1..])
                        } else {
                            expand(&decoded[i][1..], |id, f| f(&uses[id]))
                        }
                    }
                });
            }
            report.emit(kind);
        }
    }
    samples.sort_unstable();
    let quantile = |pct: usize| {
        samples
            .get(samples.len().saturating_sub(1) * pct / 100)
            .copied()
            .unwrap_or(0)
    };
    json!({"terms":terms,"positions":n,"seams":ix.seams,"distinct":ix.distinct,"word_bytes":ix.words.size(),"use_bytes":ix.uses.size(),"cold_pages_p50":quantile(50),"cold_pages_p95":quantile(95),"cold_pages_max":max_pages,"hybrid_word_bytes":encoded.size(),"hybrid_max_word_page_bytes":worst,"hybrid_direct_terms":direct_terms,"hybrid_max_pages":pages_hybrid.iter().max().copied().unwrap_or(0)})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_roundtrip() {
        let hits = vec![
            (0, 0),
            (0, 3),
            (0, 3),
            (12, 0),
            (12, u32::MAX),
            (u32::MAX, 2),
        ];
        assert_eq!(undirect(&direct(&hits)[1..]), hits);
    }
    #[test]
    fn same_boundary_with_holes_and_repeated_words() {
        let mut hits = vec![];
        for (d, s) in [(0, 0), (0, 4), (11, 2)] {
            for (at, t) in [(8, 0), (12, 1), (13, 0), (13, 2)] {
                hits.push((d, 32 * s + at, t));
            }
        }
        hits.push((1, 8, 0));
        let ix = build(hits.clone(), 4);
        assert_eq!((ix.seams, ix.distinct), (4, 2));
        for t in 0..4 {
            let mut want = hits
                .iter()
                .filter(|h| h.2 == t)
                .map(|h| (h.0, h.1))
                .collect::<List>();
            want.sort_unstable();
            assert_eq!(
                expand(&ix.words.read(t as usize), |id, f| f(&ix.uses.read(id))),
                want
            )
        }
    }
    #[test]
    fn rebuilding_without_the_first_owner() {
        let ix = build(vec![(1, 12, 0), (8, 44, 0)], 1);
        let after = build(vec![(8, 44, 0)], 1);
        assert_eq!(ix.distinct, 1);
        assert_eq!(
            expand(&after.words.read(0), |id, f| f(&after.uses.read(id))),
            [(8, 44)]
        );
    }
}
