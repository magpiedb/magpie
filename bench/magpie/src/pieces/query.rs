// The queries of the design (docs/DESIGN-PIECES.md, section 3) run for real on the pieces index, each answer
// compared with the scan of the raw texts, and the work of each query counted the same way on both indexes.
//
// Answers come from Tantivy's own queries (TermQuery, PhraseQuery, RegexQuery, TermSetQuery). The work is counted
// by a walk of the same lists with one rule for both indexes (`Eng::count`), because Tantivy does not say what it
// read:
//   - one word: every entry of its list;
//   - several words (a phrase): the shortest list is read whole; for each of its entries, one look-up in each
//     other list (shortest first) until one does not have the document; for a document that has all the words, the
//     positions of every word in it;
//   - a phrase inside a set of traces: the lists of the trace terms are read whole, then as above for each of
//     their documents;
//   - letters inside a word: every word of the word list of each segment, then the lists of the words that match.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use tantivy::collector::DocSetCollector;
use tantivy::postings::{Postings, SegmentPostings};
use tantivy::query::{BooleanQuery, Occur, PhraseQuery, Query, RegexQuery, TermQuery, TermSetQuery};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocAddress, DocSet, Searcher, Term, TERMINATED};

use super::index::{Idx, Seg, F};
use super::{Needle, Opt, Part, Spans, Truth, END, NONE, START};

#[derive(Default, Clone, Copy)]
struct Work {
    /// Tantivy queries run.
    queries: u64,
    /// Look-ups of a word in the word list of a segment.
    lookups: u64,
    /// Entries of span lists read (a list of a word of the text; with pieces: the list of pieces).
    entries: u64,
    positions: u64,
    /// Words of word lists walked (letters inside a word).
    words_walked: u64,
    /// With pieces only. Step 1: pieces found, and the two column values read for each (trace, number).
    pieces_found: u64,
    piece_columns: u64,
    /// Step 2: traces that have a piece that matches, entries of their `p_trace` lists (their pieces and their
    /// spans with a recipe), spans whose recipes were read, and recipe values (runs) read.
    traces: u64,
    trace_entries: u64,
    spans_tested: u64,
    recipe_values: u64,
}

impl Work {
    fn steps(&self) -> u64 {
        self.entries + self.positions + self.words_walked + self.piece_columns + self.trace_entries + self.recipe_values
    }
    fn add(&mut self, o: &Work) {
        for (a, b) in self.all().into_iter().zip(o.clone().all()) {
            *a += *b;
        }
    }
    fn all(&mut self) -> [&mut u64; 11] {
        [
            &mut self.queries, &mut self.lookups, &mut self.entries, &mut self.positions, &mut self.words_walked, &mut self.pieces_found, &mut self.piece_columns, &mut self.traces,
            &mut self.trace_entries, &mut self.spans_tested, &mut self.recipe_values,
        ]
    }
    fn json(&self, pieces: bool) -> Value {
        let mut v = json!({"steps": self.steps(), "tantivy_queries": self.queries, "word_list_lookups": self.lookups, "list_entries": self.entries, "positions": self.positions, "words_of_word_lists_walked": self.words_walked});
        if pieces {
            for (k, n) in [("pieces_found", self.pieces_found), ("piece_column_values", self.piece_columns), ("traces", self.traces), ("p_trace_list_entries", self.trace_entries), ("spans_tested", self.spans_tested), ("recipe_values", self.recipe_values)] {
                v[k] = json!(n);
            }
        }
        v
    }
}

/// What step 1 found in one trace, for one part of a needle.
#[derive(Default)]
struct TraceHits {
    /// Pieces that have the whole part inside.
    inside: Vec<u32>,
    /// (k, piece): the piece ends with the words before offset k.
    left: Vec<(u32, u32)>,
    /// (k, piece): the piece starts with the words from offset k on.
    right: HashSet<(u32, u32)>,
    /// (s, piece) -> its positions: the whole piece is the words from offset s on.
    middle: HashMap<(u32, u32), u32>,
}

struct Eng<'a> {
    s: &'a Searcher,
    segs: &'a [Seg],
    f: &'a F,
}

type Terms = Vec<(usize, Term)>;

impl Eng<'_> {
    fn docs(&self, q: &dyn Query, w: &mut Work) -> Vec<DocAddress> {
        w.queries += 1;
        let mut v: Vec<DocAddress> = self.s.search(q, &DocSetCollector).unwrap().into_iter().collect();
        v.sort_unstable();
        v
    }

    /// Words at their offsets, next to each other: a term query for one, a phrase query for more.
    fn phrase(terms: &Terms) -> Box<dyn Query> {
        match &terms[..] {
            [(_, t)] => Box::new(TermQuery::new(t.clone(), IndexRecordOption::Basic)),
            _ => Box::new(PhraseQuery::new_with_offset(terms.clone())),
        }
    }

    /// The counted work of `terms` as one phrase (the rule is at the top of this file). `within`: only in the
    /// documents of these traces.
    fn count(&self, terms: &Terms, within: Option<&[u64]>, w: &mut Work) {
        let field = terms[0].1.field();
        for reader in self.s.segment_readers() {
            let inv = reader.inverted_index(field).unwrap();
            let mut lists: Vec<SegmentPostings> = Vec::new();
            for (_, t) in terms {
                w.lookups += 1;
                match inv.read_postings(t, IndexRecordOption::WithFreqs).unwrap() {
                    Some(p) => lists.push(p),
                    None => break,
                }
            }
            if lists.len() < terms.len() {
                continue;
            }
            lists.sort_by_key(SegmentPostings::doc_freq);
            // One look-up of `doc` in each list until one misses; the positions of all when none does.
            fn walk(lists: &mut [SegmentPostings], doc: u32, lead_freq: u32, w: &mut Work) {
                for p in lists.iter_mut() {
                    w.entries += 1;
                    if p.doc() < doc {
                        p.seek(doc);
                    }
                    if p.doc() != doc {
                        return;
                    }
                }
                w.positions += lead_freq as u64 + lists.iter().map(|p| p.term_freq() as u64).sum::<u64>();
            }
            if let Some(traces) = within {
                let tinv = reader.inverted_index(self.f.p_trace).unwrap();
                let mut docs = Vec::new();
                for t in traces {
                    w.lookups += 1;
                    if let Some(mut p) = tinv.read_postings(&Term::from_field_u64(self.f.p_trace, *t), IndexRecordOption::Basic).unwrap() {
                        while p.doc() != TERMINATED {
                            docs.push(p.doc());
                            p.advance();
                        }
                    }
                }
                w.trace_entries += docs.len() as u64;
                docs.sort_unstable();
                docs.into_iter().for_each(|d| walk(&mut lists, d, 0, w));
            } else if lists.len() == 1 {
                w.entries += lists[0].doc_freq() as u64;
            } else {
                let (lead, rest) = lists.split_first_mut().unwrap();
                while lead.doc() != TERMINATED {
                    w.entries += 1;
                    walk(rest, lead.doc(), lead.term_freq(), w);
                    lead.advance();
                }
            }
        }
    }

    /// The documents of `field` that have a word with these letters inside, and the counted work.
    fn inside_a_word(&self, field: Field, letters: &str, w: &mut Work) -> Vec<DocAddress> {
        for reader in self.s.segment_readers() {
            let inv = reader.inverted_index(field).unwrap();
            let mut stream = inv.terms().stream().unwrap();
            while stream.advance() {
                w.words_walked += 1;
                if stream.key().windows(letters.len()).any(|x| x == letters.as_bytes()) {
                    w.entries += stream.value().doc_freq as u64;
                }
            }
        }
        self.docs(&RegexQuery::from_pattern(&format!(".*{letters}.*"), field).unwrap(), w)
    }

    /// The spans that have the part in a text that is on the span: every text today, the inline texts with pieces.
    fn on_spans(&self, part: &Part, w: &mut Work) -> Vec<u32> {
        let mut out = Vec::new();
        for field in [self.f.input, self.f.output] {
            let docs = if part.contains {
                self.inside_a_word(field, &part.words[0].1, w)
            } else {
                let terms: Terms = part.words.iter().map(|(o, x)| (*o as usize, Term::from_field_text(field, x))).collect();
                self.count(&terms, None, w);
                self.docs(&Self::phrase(&terms), w)
            };
            out.extend(docs.into_iter().map(|a| self.segs[a.segment_ord as usize].seq[a.doc_id as usize]));
        }
        assert!(out.iter().all(|s| *s != NONE), "a text query on a span field found a piece");
        out
    }

    /// Step 1: the pieces that a query finds, as (trace, number in the trace).
    fn piece_hits(&self, docs: Vec<DocAddress>, w: &mut Work) -> Vec<(u64, u32)> {
        (w.pieces_found, w.piece_columns) = (w.pieces_found + docs.len() as u64, w.piece_columns + 2 * docs.len() as u64);
        docs.into_iter()
            .map(|a| {
                let seg = &self.segs[a.segment_ord as usize];
                (seg.trace_num.first(a.doc_id).unwrap(), seg.p_ord.first(a.doc_id).expect("only a piece has p_text") as u32)
            })
            .collect()
    }

    /// The position of the end mark of a piece, minus 1: how many positions the piece has.
    fn positions_of(&self, a: DocAddress, w: &mut Work) -> u32 {
        let inv = self.s.segment_reader(a.segment_ord).inverted_index(self.f.p_text).unwrap();
        let mut p = inv.read_postings(&Term::from_field_text(self.f.p_text, END), IndexRecordOption::WithFreqsAndPositions).unwrap().unwrap();
        p.seek(a.doc_id);
        let mut at = Vec::new();
        p.positions(&mut at);
        (w.lookups, w.entries, w.positions) = (w.lookups + 1, w.entries + 1, w.positions + 1);
        at[0] - 1
    }

    /// The spans whose input or output, kept as pieces, has the part (design 3.2 to 3.5).
    fn in_pieces(&self, part: &Part, w: &mut Work) -> Vec<u32> {
        let pt = self.f.p_text;
        let t = |x: &str| Term::from_field_text(pt, x);
        let len = part.len;
        let mut by: HashMap<u64, TraceHits> = HashMap::new();

        // (I) Inside one piece.
        let inside = if part.contains {
            self.inside_a_word(pt, &part.words[0].1, w)
        } else {
            let terms: Terms = part.words.iter().map(|(o, x)| (*o as usize, t(x))).collect();
            self.count(&terms, None, w);
            self.docs(&Self::phrase(&terms), w)
        };
        for (trace, ord) in self.piece_hits(inside, w) {
            by.entry(trace).or_default().inside.push(ord);
        }

        if len > 1 {
            // left(k): the words before offset k, then the end mark. right(k): the start mark, then the others.
            let left_terms = |k: u32| -> Terms { part.words.iter().filter(|x| x.0 < k).map(|(o, x)| (*o as usize, t(x))).chain((!super::plant("left-without-end-mark")).then(|| (k as usize, t(END)))).collect() };
            let right_terms = |k: u32| -> Terms { (!super::plant("right-without-start-mark")).then(|| (0, t(START))).into_iter().chain(part.words.iter().filter(|x| x.0 >= k).map(|(o, x)| ((o - k + 1) as usize, t(x)))).collect() };
            let df: Vec<u64> = part.words.iter().map(|(_, x)| self.s.doc_freq(&t(x)).unwrap()).collect();
            // (hits, found in all pieces and not only in the traces of the other side)
            let mut left: BTreeMap<u32, (Vec<(u64, u32)>, bool)> = BTreeMap::new();
            let mut right: BTreeMap<u32, (Vec<(u64, u32)>, bool)> = BTreeMap::new();
            let all = |terms: Terms, w: &mut Work| {
                self.count(&terms, None, w);
                let docs = self.docs(&Self::phrase(&terms), w);
                self.piece_hits(docs, w)
            };
            // (II) Across one border, for each place of the border in the phrase. The side with the rarest word
            // first; the other side only in the traces of what the first found.
            for k in 1..len {
                let rarest = |side: &dyn Fn(u32) -> bool| part.words.iter().zip(&df).filter(|(x, _)| side(x.0)).map(|x| *x.1).min().unwrap_or(u64::MAX);
                let left_first = rarest(&|o| o < k) <= rarest(&|o| o >= k);
                let (first_terms, second_terms) = if left_first { (left_terms(k), right_terms(k)) } else { (right_terms(k), left_terms(k)) };
                let first = all(first_terms, w);
                let mut second = Vec::new();
                if !first.is_empty() {
                    let traces: Vec<u64> = first.iter().map(|h| h.0).collect::<BTreeSet<u64>>().into_iter().collect();
                    self.count(&second_terms, Some(&traces), w);
                    let in_traces = TermSetQuery::new(traces.iter().map(|x| Term::from_field_u64(self.f.p_trace, *x)));
                    let q = BooleanQuery::new(vec![(Occur::Must, Self::phrase(&second_terms)), (Occur::Must, Box::new(in_traces))]);
                    let docs = self.docs(&q, w);
                    second = self.piece_hits(docs, w);
                }
                let (l, r) = if left_first { ((first, true), (second, false)) } else { ((second, false), (first, true)) };
                left.insert(k, l);
                right.insert(k, r);
            }
            // (III) A piece that lies wholly inside the phrase has 8 positions or more (C2), so the phrase has 10.
            // For each offset s: the pieces that start with the 8 words from s on; then, by their number of
            // positions n, those that are exactly the words s .. s+n. Each needs left(s) and right(s+n) in full.
            if len >= 10 && !super::plant("no-middle") {
                let (mut need_left, mut need_right) = (BTreeSet::new(), BTreeSet::new());
                for s in 1..=len - 9 {
                    let words_from = |n: u32| part.words.iter().filter(move |x| x.0 >= s && x.0 < s + n).map(move |(o, x)| ((o - s + 1) as usize, t(x)));
                    let lead: Terms = [(0, t(START))].into_iter().chain(words_from(super::MIN_WORDS)).collect();
                    if lead.len() < 2 {
                        continue; // 8 dropped long words in a row: no query can lead
                    }
                    self.count(&lead, None, w);
                    let mut by_n: BTreeMap<u32, Vec<DocAddress>> = BTreeMap::new();
                    for a in self.docs(&Self::phrase(&lead), w) {
                        by_n.entry(self.positions_of(a, w)).or_default().push(a);
                    }
                    for (n, docs) in by_n {
                        if s + n > len - 1 {
                            continue; // the phrase ends inside this piece: that is right(s)
                        }
                        let whole: Terms = [(0, t(START))].into_iter().chain(words_from(n)).chain([(n as usize + 1, t(END))]).collect();
                        self.count(&whole, None, w);
                        let ok: HashSet<DocAddress> = self.docs(&Self::phrase(&whole), w).into_iter().collect();
                        let docs: Vec<DocAddress> = docs.into_iter().filter(|a| ok.contains(a)).collect();
                        if docs.is_empty() {
                            continue;
                        }
                        for (trace, ord) in self.piece_hits(docs, w) {
                            by.entry(trace).or_default().middle.insert((s, ord), n);
                        }
                        need_left.insert(s);
                        need_right.insert(s + n);
                    }
                }
                for k in need_left {
                    if !left[&k].1 {
                        left.insert(k, (all(left_terms(k), w), true));
                    }
                }
                for k in need_right {
                    if !right[&k].1 {
                        right.insert(k, (all(right_terms(k), w), true));
                    }
                }
            }
            for (k, (hits, _)) in left {
                hits.into_iter().for_each(|(trace, ord)| by.entry(trace).or_default().left.push((k, ord)));
            }
            for (k, (hits, _)) in right {
                for (trace, ord) in hits {
                    by.entry(trace).or_default().right.insert((k, ord));
                }
            }
        }

        // Step 2: the spans of those traces whose recipes hold the pieces. The documents of a trace: its term
        // `p_trace` in each segment (its pieces, and its spans with a recipe).
        by.retain(|_, th| !th.inside.is_empty() || !th.left.is_empty());
        by.values_mut().for_each(|th| th.inside.sort_unstable());
        w.traces += by.len() as u64;
        let mut out = Vec::new();
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for (reader, seg) in self.s.segment_readers().iter().zip(self.segs) {
            let inv = reader.inverted_index(self.f.p_trace).unwrap();
            for (trace, th) in &by {
                w.lookups += 1;
                let Some(mut p) = inv.read_postings(&Term::from_field_u64(self.f.p_trace, *trace), IndexRecordOption::Basic).unwrap() else { continue };
                while p.doc() != TERMINATED {
                    w.trace_entries += 1;
                    let seq = seg.seq[p.doc() as usize];
                    if seq != NONE {
                        w.spans_tested += 1;
                        let mut hit = false;
                        for col in [&seg.r_in, &seg.r_out] {
                            runs.clear();
                            runs.extend(col.values_for_doc(p.doc()).map(|v| super::run_of(v, self.f.run_bits)));
                            w.recipe_values += runs.len() as u64;
                            hit = hit || holds(&runs, th);
                        }
                        if hit {
                            out.push(seq);
                        }
                    }
                    p.advance();
                }
            }
        }
        out
    }
}

/// Does a recipe (its runs: first number, count) hold what step 1 found in its trace?
fn holds(runs: &[(u32, u32)], th: &TraceHits) -> bool {
    // A piece with the whole part inside.
    if runs.iter().any(|&(first, count)| th.inside.get(th.inside.partition_point(|o| *o < first)).is_some_and(|o| *o < first + count)) {
        return true;
    }
    // The piece after piece `ord` of run `ri`: the next of the run, or the first of the next run.
    let next = |ri: usize, ord: u32| -> Option<(usize, u32)> {
        if ord + 1 < runs[ri].0 + runs[ri].1 {
            Some((ri, ord + 1))
        } else {
            runs.get(ri + 1).filter(|_| !super::plant("no-run-border")).map(|r| (ri + 1, r.0))
        }
    };
    for &(k, a) in &th.left {
        for (ri, &(first, count)) in runs.iter().enumerate() {
            if a < first || a >= first + count {
                continue;
            }
            // a ends with the words before k. Then pieces that are wholly inside, then one that starts with the rest.
            let (mut at, mut cur) = (k, next(ri, a));
            while let Some((ri, b)) = cur {
                if th.right.contains(&(at, b)) {
                    return true;
                }
                match th.middle.get(&(at, b)) {
                    Some(n) => (at, cur) = (at + n, next(ri, b)),
                    None => break,
                }
            }
        }
    }
    false
}

fn sorted(mut v: Vec<u32>) -> Vec<u32> {
    v.sort_unstable();
    v.dedup();
    v
}

/// The spans that have every part: each part in the input or in the output (D39).
fn both(sets: Vec<Vec<u32>>) -> Vec<u32> {
    let mut it = sets.into_iter();
    let first = it.next().unwrap();
    it.fold(first, |acc, s| {
        let s: HashSet<u32> = s.into_iter().collect();
        acc.into_iter().filter(|x| s.contains(x)).collect()
    })
}

fn ratio(a: u64, b: u64) -> Value {
    if b == 0 {
        Value::Null
    } else {
        let r = a as f64 / b as f64;
        json!(if r >= 10.0 { (r * 10.0).round() / 10.0 } else { (r * 1000.0).round() / 1000.0 })
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run(opt: &Opt, f: &F, pieces: &Idx, psegs: &[Seg], today: &Idx, tsegs: &[Seg], needles: &[Needle], truth: &Truth, spans: &Spans) -> Value {
    let p = Eng { s: &pieces.searcher, segs: psegs, f };
    let t = Eng { s: &today.searcher, segs: tsegs, f };
    let n_spans = spans.span_id.len() as f64;
    let mut rows = Vec::new();
    let mut differences = Vec::new();
    let (mut wrong_p, mut wrong_t) = (0u64, 0u64);
    // kind -> (needles, work today, work with pieces, the ratios of steps of each needle)
    let mut kinds: BTreeMap<&str, (u64, Work, Work, Vec<f64>)> = BTreeMap::new();
    let mut answers: Vec<Vec<u32>> = Vec::new();
    for (i, needle) in needles.iter().enumerate() {
        let (mut wt, mut wp) = (Work::default(), Work::default());
        let got_t = both(needle.parts.iter().map(|part| sorted(t.on_spans(part, &mut wt))).collect());
        let got_p = both(
            needle
                .parts
                .iter()
                .map(|part| {
                    let mut v = p.on_spans(part, &mut wp);
                    v.extend(p.in_pieces(part, &mut wp));
                    sorted(v)
                })
                .collect(),
        );
        let want = &truth.spans[i];
        let (cross, matches) = (truth.span_cross[i], truth.match_cross[i]);
        let share = want.len() as f64 / n_spans;
        let kind = match needle.kind {
            "word" if want.is_empty() => "word: not in the data",
            "word" if share < 0.001 => "word: rare (under 0.1% of spans)",
            "word" if share < 0.5 => "word: common (0.1% to 50%)",
            "word" => "word: in most spans (50% or more)",
            "words" => "two words",
            "contains" => "letters inside a word",
            _ if want.is_empty() => "phrase: not in the data",
            _ if cross[1] + cross[2] > 0 => "phrase: found only over a border in some span",
            _ if matches[1] + matches[2] > 0 => "phrase: some matches over a border",
            _ => "phrase: every match inside a piece or inline",
        };
        let diff = |got: &[u32], which: &str| -> Option<Value> {
            if got == &want[..] {
                return None;
            }
            let (g, w): (HashSet<u32>, HashSet<u32>) = (got.iter().copied().collect(), want.iter().copied().collect());
            let ids = |a: &HashSet<u32>, b: &HashSet<u32>| -> Vec<&str> { sorted(a.difference(b).copied().collect()).into_iter().take(20).map(|s| spans.span_id[s as usize].as_str()).collect() };
            Some(json!({"index": which, "needle": needle.text, "kind": needle.kind, "why": needle.why, "want": want.len(), "got": got.len(),
                "spans_not_found": g.symmetric_difference(&w).filter(|x| w.contains(x)).count(), "spans_too_many": g.difference(&w).count(),
                "first_spans_not_found": ids(&w, &g), "first_spans_too_many": ids(&g, &w)}))
        };
        if let Some(d) = diff(&got_p, "pieces") {
            wrong_p += 1;
            differences.push(d);
        }
        if let Some(d) = diff(&got_t, "today") {
            wrong_t += 1;
            differences.push(d);
        }
        let e = kinds.entry(kind).or_default();
        e.0 += 1;
        e.1.add(&wt);
        e.2.add(&wp);
        if wt.steps() > 0 {
            e.3.push(wp.steps() as f64 / wt.steps() as f64);
        }
        let mut row = json!({
            "needle": needle.text, "kind": needle.kind, "why": needle.why, "group": kind,
            "parts": needle.parts.iter().map(|x| json!({"words": x.words.len(), "positions": x.len})).collect::<Vec<_>>(),
            "spans": want.len(), "share_of_spans": (share * 1e5).round() / 1e5,
            "answer_with_pieces_is_right": got_p == *want, "answer_today_is_right": got_t == *want,
            "work_today": wt.json(false), "work_with_pieces": wp.json(true), "steps_ratio": ratio(wp.steps(), wt.steps()),
        });
        if needle.one_phrase() {
            row["spans_by_fewest_borders_a_match_crosses"] = json!({"0": cross[0], "1": cross[1], "2_or_more": cross[2]});
            row["matches_by_borders_crossed"] = json!({"0": matches[0], "1": matches[1], "2_or_more": matches[2]});
        }
        rows.push(row);
        answers.push(got_p);
        if (i + 1) % 50 == 0 {
            eprintln!("  {} needles", i + 1);
        }
    }

    // The benchmark's checks, with the numbers of truth.json (not for full-history: its inputs are other texts).
    let mut bench = serde_json::Map::new();
    let dir = Path::new(&opt.file).parent().unwrap();
    let read = |name: &str| fs::read(dir.join(name)).ok().map(|b| serde_json::from_slice::<Value>(&b).unwrap());
    let newest = |seqs: &[u32]| -> Vec<&str> {
        let mut v: Vec<u32> = seqs.to_vec();
        v.sort_by(|a, b| spans.started_at[*b as usize].cmp(&spans.started_at[*a as usize]).then(spans.span_id[*a as usize].cmp(&spans.span_id[*b as usize])));
        v.into_iter().take(50).map(|s| spans.span_id[s as usize].as_str()).collect()
    };
    let strs = |v: &Value| -> Vec<String> { v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect() };
    if !opt.full {
        let find = |why: &str| needles.iter().position(|n| n.why == why);
        if let Some(tr) = read("truth.json") {
            for (q, count_key, list_key) in [("Q1", "q1_rare_spans", None), ("Q2", "q2_common_spans", Some("q2_newest50")), ("Q3", "q3_phrase_spans", None)] {
                let Some(i) = find(q) else { continue };
                let count_ok = tr[count_key].as_u64() == Some(answers[i].len() as u64);
                let list_ok = list_key.is_none_or(|k| strs(&tr[k]) == newest(&answers[i]));
                bench.insert(q.into(), json!({"ok": count_ok && list_ok, "needle": needles[i].text, "want_spans": tr[count_key], "spans_with_pieces": answers[i].len(), "spans_of_the_scan": truth.spans[i].len(), "newest_50_equal": list_key.map(|_| list_ok)}));
            }
        }
        if let (Some(tr), Some(i)) = (read("truth-extra.json"), find("Q12")) {
            let (count_ok, list_ok) = (tr["q12_spans"].as_u64() == Some(answers[i].len() as u64), strs(&tr["q12_newest50"]) == newest(&answers[i]));
            bench.insert("Q12".into(), json!({"ok": count_ok && list_ok, "needle": needles[i].text, "want_spans": tr["q12_spans"], "spans_with_pieces": answers[i].len(), "spans_of_the_scan": truth.spans[i].len(), "newest_50_equal": list_ok}));
        }
    }

    let by_kind: serde_json::Map<String, Value> = kinds
        .into_iter()
        .map(|(kind, (n, wt, wp, mut each))| {
            each.sort_by(|a, b| a.total_cmp(b));
            let median = each.get(each.len() / 2).map(|r| (r * 1000.0).round() / 1000.0);
            (kind.to_string(), json!({"needles": n, "steps_ratio": ratio(wp.steps(), wt.steps()), "median_steps_ratio_of_a_needle": median, "list_entries_ratio": ratio(wp.entries, wt.entries), "positions_ratio": ratio(wp.positions, wt.positions),
                "today": wt.json(false), "with_pieces": wp.json(true)}))
        })
        .collect();
    let one_phrase: Vec<usize> = (0..needles.len()).filter(|i| needles[*i].one_phrase()).collect();
    let total = |f: &dyn Fn(usize) -> u64| one_phrase.iter().map(|i| f(*i)).sum::<u64>();
    json!({
        "what": "Each needle run on both indexes with Tantivy's queries; with pieces by the two steps of the design (pieces first, then the spans whose recipes hold them; a phrase over a border with the marks). The truth of each needle is a scan of every raw text with the store's analyzer (bench/magpie/src/pieces.rs, `Truth`). An answer is right when its set of spans is the set of the scan. `steps` = list entries + positions + words of word lists walked + piece column values + p_trace list entries + recipe values. Step 2 uses one look-up of the term p_trace per trace and segment; the first version of the design (a pass over the trace_num column) would read one value per document of the index per query instead of the p_trace entries.",
        "documents_in_the_pieces_index": pieces.searcher.num_docs(),
        "answers": {
            "needles": needles.len(), "needles_with_a_wrong_answer_with_pieces": wrong_p, "needles_with_a_wrong_answer_today": wrong_t,
            "spans_in_all_answers": truth.spans.iter().map(|s| s.len() as u64).sum::<u64>(),
            "phrases": {
                "needles": one_phrase.len(),
                "needles_with_a_match_over_a_border": one_phrase.iter().filter(|i| truth.match_cross[**i][1] + truth.match_cross[**i][2] > 0).count(),
                "needles_with_a_match_over_two_borders_or_more": one_phrase.iter().filter(|i| truth.match_cross[**i][2] > 0).count(),
                "spans_found_inside_a_piece_or_inline": total(&|i| truth.span_cross[i][0]),
                "spans_found_only_over_one_border": total(&|i| truth.span_cross[i][1]),
                "spans_found_only_over_two_borders_or_more": total(&|i| truth.span_cross[i][2]),
                "matches_over_one_border": total(&|i| truth.match_cross[i][1]),
                "matches_over_two_borders_or_more": total(&|i| truth.match_cross[i][2]),
            },
            "differences": differences,
        },
        "benchmark": bench,
        "work_by_kind": by_kind,
        "needles": rows,
    })
}
