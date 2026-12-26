//! The documents of a set of ids, for the joins of scores (query.rs `Store::resolve`, score_agg.rs).
//!
//! Tantivy's `TermSetQuery` builds an FST of all ids for one use, then runs it over the term dictionary. With 30,000 ids
//! that was more than half of a trace list with a score condition (F195). Here a segment is asked for each id, one path of
//! its dictionary, or the dictionary is read once next to the sorted ids when it has fewer terms than there are ids.
//! Both touch no page of the term file that the FST did not touch, and read the same lists in the same order.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use tantivy::columnar::{MonotonicallyMappableToU64, StrColumn};
use tantivy::postings::{BlockSegmentPostings, TermInfo};
use tantivy::query::{BitSetDocSet, ConstScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{BitSet, DocId, DocSet, Score, Searcher, SegmentReader};

use crate::span::f;
use crate::store::testing::{self, IDS_LISTS, IDS_LOOKED_UP, IDS_WALKED};
use crate::ScoreFilter;

/// The documents whose `field` (one untokenized term) is one of the ids.
#[derive(Clone, Debug)]
pub(crate) struct IdSet {
    field: Field,
    /// Sorted, no id twice.
    ids: Arc<[String]>,
    /// Only the scores that meet this. The set must then be small: each document of an id is looked at in the columns.
    score: Option<ScoreFilter>,
    /// `testing::ID_SET_WALK` of the thread that made the query.
    told: Option<bool>,
}

impl IdSet {
    pub(crate) fn new(field: Field, ids: impl IntoIterator<Item = String>) -> IdSet {
        let mut ids: Vec<String> = ids.into_iter().collect();
        ids.sort_unstable();
        ids.dedup();
        IdSet { field, ids: ids.into(), score: None, told: testing::ID_SET_WALK.get() }
    }

    /// Of the documents of the ids, the scores that meet `sc`. The same scores as `Store::score_query`, but it opens no
    /// list and no range of the whole segment: its cost follows the documents of the ids, not the scores of the store.
    pub(crate) fn scores(self, sc: &ScoreFilter) -> IdSet {
        IdSet { score: Some(sc.clone()), ..self }
    }

    /// Every document of the ids in one segment, deleted ones too, in the order of the ids.
    fn each(&self, seg: &SegmentReader, mut found: impl FnMut(&String, DocId)) -> tantivy::Result<()> {
        let inv = seg.inverted_index(self.field)?;
        let dict = inv.terms();
        let mut check: Option<Check> = None;
        let mut list: Option<BlockSegmentPostings> = None;
        let mut lists = 0;
        let mut read = |id: &String, info: &TermInfo| -> tantivy::Result<()> {
            lists += 1;
            let list = match &mut list {
                Some(l) => {
                    inv.read_block_postings_again(info, IndexRecordOption::Basic, l)?;
                    l
                }
                None => list.insert(inv.read_block_postings_from_terminfo(info, IndexRecordOption::Basic)?),
            };
            if let (Some(sc), None) = (&self.score, &check) {
                check = Some(Check::open(seg, sc)?);
            }
            while !list.docs().is_empty() {
                list.docs().iter().filter(|d| check.as_ref().is_none_or(|c| c.meets(**d))).for_each(|d| found(id, *d));
                list.advance();
            }
            Ok(())
        };
        if self.told.unwrap_or(dict.num_terms().saturating_mul(WALK) < self.ids.len()) {
            testing::id_work(IDS_WALKED, dict.num_terms());
            let (mut terms, mut left) = (dict.stream()?, &self.ids[..]);
            while terms.advance() {
                left = from(left, terms.key());
                match left.first() {
                    None => break,
                    Some(id) if id.as_bytes() == terms.key() => read(id, terms.value())?,
                    Some(_) => {}
                }
            }
        } else {
            testing::id_work(IDS_LOOKED_UP, self.ids.len());
            for id in self.ids.iter() {
                if let Some(info) = dict.get(id)? {
                    read(id, &info)?;
                }
            }
        }
        testing::id_work(IDS_LISTS, lists);
        Ok(())
    }

    /// The ids that have a document.
    pub(crate) fn found(&self, s: &Searcher) -> tantivy::Result<HashSet<String>> {
        let mut ids = HashSet::new();
        for seg in s.segment_readers() {
            self.each(seg, |id, doc| {
                if !seg.is_deleted(doc) && !ids.contains(id) {
                    ids.insert(id.clone());
                }
            })?;
        }
        Ok(ids)
    }
}

/// The part of the sorted `ids` that is not below `key`. Near the front it takes few steps, whatever the length.
fn from<'a>(ids: &'a [String], key: &[u8]) -> &'a [String] {
    let below = |id: &String| id.as_bytes().cmp(key) == Ordering::Less;
    let mut end = 1;
    while end <= ids.len() && below(&ids[end - 1]) {
        end *= 2;
    }
    let start = end / 2; // the ids before it are below
    let end = (end - 1).min(ids.len()).max(start);
    &ids[start + ids[start..end].partition_point(below)..]
}

/// `ScoreFilter` against the columns of one segment.
struct Check {
    /// Each asked text: its column, and its number there. None: no document of the segment has it.
    texts: Option<Vec<(StrColumn, u64)>>,
    value: Option<(tantivy::columnar::Column<f64>, u64, u64)>,
    at: Option<(tantivy::columnar::Column<i64>, i64, Option<i64>)>,
}

impl Check {
    fn open(seg: &SegmentReader, sc: &ScoreFilter) -> tantivy::Result<Check> {
        let ff = seg.fast_fields();
        let mut texts = Some(vec![]);
        for (field, v) in [(f::SC_NAME, Some(&sc.name)), (f::SC_LABEL, sc.label.as_ref()), (f::SC_SOURCE, sc.source.as_ref()), (f::SC_AUTHOR, sc.author_id.as_ref()), (f::SC_EVAL, sc.eval_id.as_ref())] {
            let Some(v) = v else { continue };
            // A longer text is in the column and not in the terms (`Strings` in query.rs): a term query never finds it.
            let col = if v.len() <= MAX_TERM { ff.str(field)? } else { None };
            let ord = col.as_ref().map(|c| c.dictionary().term_ord(v.as_bytes())).transpose()?.flatten();
            match (&mut texts, col.zip(ord)) {
                (Some(t), Some(x)) => t.push(x),
                _ => {
                    texts = None;
                    break;
                }
            }
        }
        // The bounds as Tantivy's range compares them; + 0.0 turns -0.0 into 0.0, as in `score_query`.
        let bound = |v: Option<f64>, none| v.map_or(none, |v| (v + 0.0).to_u64());
        let value = (sc.min.is_some() || sc.max.is_some()).then(|| ff.f64(f::SC_VALUE)).transpose()?;
        let at = (sc.from.is_some() || sc.to.is_some()).then(|| ff.i64(f::SC_AT)).transpose()?;
        Ok(Check { texts, value: value.map(|c| (c, bound(sc.min, 0), bound(sc.max, u64::MAX))), at: at.map(|c| (c, sc.from.unwrap_or(i64::MIN), sc.to)) })
    }

    fn meets(&self, doc: DocId) -> bool {
        self.texts.as_ref().is_some_and(|t| t.iter().all(|(col, ord)| col.term_ords(doc).next() == Some(*ord)))
            && self.value.as_ref().is_none_or(|(col, min, max)| col.first(doc).is_some_and(|v| (*min..=*max).contains(&v.to_u64())))
            && self.at.as_ref().is_none_or(|(col, from, to)| col.first(doc).is_some_and(|v| v >= *from && to.is_none_or(|to| v < to)))
    }
}

/// A dictionary is read as a whole when there are more than so many ids for each of its terms: the walk to the next term
/// costs 8,000 to 9,000 instructions, a look-up 600 (no such id) to 1,300 (F195).
const WALK: usize = 16;

/// The longest term that Tantivy keeps.
const MAX_TERM: usize = 65_530;

impl Query for IdSet {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(self.clone()))
    }
}

impl Weight for IdSet {
    fn scorer(&self, seg: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        let mut docs = BitSet::with_max_value(seg.max_doc());
        self.each(seg, |_, doc| {
            docs.insert(doc);
        })?;
        Ok(Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match self.scorer(seg, 1.0)?.seek(doc) == doc {
            true => Ok(Explanation::new("id in set", 1.0)),
            false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_is_the_part_that_is_not_below() {
        for n in 0..20usize {
            let ids: Vec<String> = (0..n).map(|i| format!("{:02}", i * 2)).collect();
            for key in 0..42 {
                let key = format!("{key:02}");
                let want: Vec<&String> = ids.iter().filter(|id| **id >= key).collect();
                assert_eq!(from(&ids, key.as_bytes()).iter().collect::<Vec<_>>(), want, "{n} ids, from {key}");
            }
        }
    }
}
