//! The second condition of a question: a filter on the facts of a span, and one on the trace. It gives a set of
//! documents, as in the engine, and from it a set of rows of each pack. No answer here comes from a pack file.
use crate::search::{Packed, Snap};
use crate::util::*;
use magpiedb::{Filter, Text, TraceFilter};
use std::cell::RefCell;
use std::collections::HashMap;
use tantivy::schema::IndexRecordOption::Basic;
use tantivy::{DocSet, TERMINATED, Term};

/// The texts of a filter that all must hold in one span, and the rest of it: facts alone.
pub fn split(f: &Filter) -> Res<(Vec<Text>, Filter)> {
    let (mut texts, mut rest) = (vec![], f.clone());
    texts.extend(rest.text.take());
    for c in std::mem::take(&mut rest.and) {
        let (t, r) = split(&c)?;
        texts.extend(t);
        if r != Filter::default() { rest.and.push(r) }
    }
    if rest.or.iter().flatten().chain(rest.not.as_deref()).any(has_text) { return bad("a text under `or` or `not` is not in this prototype") }
    Ok((texts, rest))
}
fn has_text(f: &Filter) -> bool { f.text.is_some() || f.and.iter().chain(f.or.iter().flatten()).chain(f.not.as_deref()).any(has_text) }

/// The documents of each segment that have a term.
type Docs = Vec<Bits>;
pub struct Cache(RefCell<HashMap<Term, std::rc::Rc<Docs>>>);

impl Snap {
    /// For each pack the rows whose document lives, meets `f` (no text in it) and is of a trace of `traces` (numbers;
    /// None: any). None: these are ALL rows of the pack, proven from the columns and the word lists of the documents.
    pub fn inside(&self, f: &Filter, traces: Option<&Bits>) -> Res<Vec<Option<Bits>>> {
        let cache = Cache(Default::default());
        self.packs.iter().map(|x| {
            let mut rows = self.meet(f, x, &cache)?;
            if let Some(t) = traces {
                let no: Vec<usize> = (0..x.pack.runs()).filter(|r| x.nums[*r].is_none_or(|n| !t.has(n as usize))).collect();
                if !no.is_empty() {
                    let mut out = Bits::new(x.pack.rows());
                    no.iter().for_each(|r| { let r = x.pack.run_rows(*r); out.fill(r.start, r.end) });
                    rows.get_or_insert_with(|| Bits::full(x.pack.rows())).minus(&out);
                }
            }
            if let Some(l) = &x.live { match &mut rows { Some(r) => r.and(l), None => rows = Some(l.clone()) } }
            Ok(rows.filter(|r| r.count() < x.pack.rows() as u64))
        }).collect()
    }
    /// None: every live row. Only the bits of live rows mean something.
    fn meet(&self, f: &Filter, x: &Packed, cache: &Cache) -> Res<Option<Bits>> {
        if f.error_text.is_some() || !f.attributes.is_empty() { return bad("this fact is not in this prototype") }
        let mut all: Option<Bits> = None;
        let mut and = |b: Option<Bits>| if let Some(b) = b { match &mut all { Some(a) => a.and(&b), None => all = Some(b) } };
        let (from, to) = (f.from.unwrap_or(i64::MIN), f.to.unwrap_or(i64::MAX));
        // `to` is not in the range; no `to`: every time is.
        let inside = |t: i64| t >= from && (t < to || f.to.is_none());
        if !(inside(x.times.0) && inside(x.times.1)) {
            let mut b = Bits::new(x.pack.rows());
            if x.times.1 >= from && (x.times.0 < to || f.to.is_none()) {
                for p in &x.places {
                    let start = &self.spans[p.seg as usize].start;
                    for i in 0..p.len { if start.first(p.doc + i).is_some_and(inside) { b.set((p.row + i) as usize) } }
                }
            }
            and(Some(b));
        }
        for (field, v) in [("trace_id", &f.trace_id), ("kind", &f.kind), ("model", &f.model), ("user_id", &f.user_id), ("session_id", &f.session_id), ("name", &f.name), ("service", &f.service), ("environment", &f.environment), ("tags", &f.tag)] {
            if let Some(v) = v { and(Some(self.rows_with(Term::from_field_text(self.schema.get_field(field)?, v), x, cache)?)) }
        }
        for (field, v) in [("has_error", f.has_error), ("is_root", f.root_only.then_some(true))] {
            if let Some(v) = v { and(Some(self.rows_with(Term::from_field_bool(self.schema.get_field(field)?, v), x, cache)?)) }
        }
        for c in &f.and { and(self.meet(c, x, cache)?) }
        if let Some(l) = &f.or {
            let mut any = Some(Bits::new(x.pack.rows()));
            for c in l { match (&mut any, self.meet(c, x, cache)?) { (Some(a), Some(b)) => a.or(&b), _ => any = None } }
            and(any);
        }
        if let Some(n) = &f.not {
            let mut b = Bits::full(x.pack.rows());
            match self.meet(n, x, cache)? { Some(n) => b.minus(&n), None => b = Bits::new(x.pack.rows()) }
            and(Some(b));
        }
        Ok(all)
    }
    fn rows_with(&self, term: Term, x: &Packed, cache: &Cache) -> Res<Bits> {
        let docs = match cache.0.borrow().get(&term) { Some(d) => Some(d.clone()), None => None };
        let docs = match docs { Some(d) => d, None => { let d = std::rc::Rc::new(docs_with(&self.searcher, &term)?); cache.0.borrow_mut().insert(term, d.clone()); d } };
        let mut b = Bits::new(x.pack.rows());
        for p in &x.places { b.copy(p.row as usize, &docs[p.seg as usize], p.doc as usize, p.len as usize) }
        Ok(b)
    }

    /// The summaries that meet a filter on the trace, by segment and document, and the numbers of their traces. None:
    /// every one.
    pub fn traces_with(&self, f: &TraceFilter) -> Res<Option<(Docs, Bits)>> {
        if *f == TraceFilter::default() { return Ok(None) }
        let known = TraceFilter { trace_id: f.trace_id.clone(), user_id: f.user_id.clone(), session_id: f.session_id.clone(), name: f.name.clone(), has_error: f.has_error, from: f.from, to: f.to, ..Default::default() };
        if *f != known { return bad("this condition on the trace is not in this prototype") }
        let mut docs: Docs = self.traces.iter().map(|t| {
            let mut b = Bits::new(t.docs as usize);
            for d in 0..t.docs { if t.start.first(d).is_some_and(|s| f.from.is_none_or(|x| s >= x) && f.to.is_none_or(|x| s < x)) { b.set(d as usize) } }
            b
        }).collect();
        let mut terms = vec![];
        for (field, v) in [("tr_id", &f.trace_id), ("tr_user", &f.user_id), ("tr_session", &f.session_id), ("tr_name", &f.name)] { if let Some(v) = v { terms.push(Term::from_field_text(self.schema.get_field(field)?, v)) } }
        if let Some(e) = f.has_error { terms.push(Term::from_field_bool(self.schema.get_field("tr_has_error")?, e)) }
        for t in terms { docs.iter_mut().zip(docs_with(&self.trace_searcher, &t)?).for_each(|(a, b)| a.and(&b)) }
        let mut nums = Bits::new(self.most as usize + 1);
        for (t, d) in self.traces.iter().zip(&mut docs) {
            if let Some(a) = &t.alive { for i in 0..t.docs { if a.is_deleted(i) && d.has(i as usize) { d.0[i as usize >> 6] &= !(1 << (i & 63)) } } }
            for i in d.iter(0, t.docs as usize) { nums.set(t.num.first(i as u32).ok_or("a summary has no number")? as usize) }
        }
        Ok(Some((docs, nums)))
    }
}
fn docs_with(s: &tantivy::Searcher, term: &Term) -> Res<Docs> {
    s.segment_readers().iter().map(|seg| {
        let mut b = Bits::new(seg.max_doc() as usize);
        if let Some(mut p) = seg.inverted_index(term.field())?.read_postings(term, Basic)? {
            while p.doc() != TERMINATED { b.set(p.doc() as usize); p.advance(); }
        }
        Ok(b)
    }).collect()
}
