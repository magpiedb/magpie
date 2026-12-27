//! Questions from the texts of a data set. The file stays in tmp/: it has text of the data.
use crate::rules::{parse, tokenize};
use crate::runs::{Runs, Source};
use crate::synth::Rng;
use crate::util::*;
use magpiedb::{Filter, Span, Text, TraceFilter};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};

/// The count and the newest spans ask for `filter`; the trace list asks for the traces that meet `traces` and have a span
/// that meets `any_span`.
#[derive(Serialize, Deserialize, Clone)]
pub struct Question { pub id: usize, pub family: String, pub filter: Filter, pub traces: TraceFilter, pub any_span: Filter }
impl Question { pub fn hash(&self) -> String { format!("{:016x}", crate::ask::hash(serde_json::to_string(&(&self.filter, &self.traces, &self.any_span)).unwrap().as_bytes())) } }

#[derive(Clone, Default)]
struct Pool { texts: Vec<String>, /// a letter that is not ASCII
    other: Vec<usize>, top: Vec<String>, set: HashSet<String>, rare: Vec<String>, foreign: Vec<String> }

/// A piece of about `n` characters from a random place of a random text.
fn window<'a>(r: &mut Rng, t: &'a str, n: usize) -> &'a str {
    let mut a = r.below(t.len().max(1)).min(t.len());
    while !t.is_char_boundary(a) { a -= 1 }
    let mut b = (a + n).min(t.len());
    while !t.is_char_boundary(b) { b -= 1 }
    &t[a..b]
}
/// The words of a text, one per position, with their text.
fn run_of(t: &str) -> Vec<String> {
    let mut v: Vec<(usize, String)> = tokenize(t);
    v.dedup_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}
fn words(r: &mut Rng, p: &Pool, n: usize) -> Option<Vec<String>> {
    let v = { let t = r.pick(&p.texts); run_of(window(r, t, n * 12 + 60)) };
    (v.len() >= n + 2).then(|| { let a = 1 + r.below(v.len() - n - 1); v[a..a + n].to_vec() }) // not the first: it can be cut
}
/// `n` words that follow each other and are all among the most common ones.
fn common(r: &mut Rng, p: &Pool, n: usize) -> Option<Vec<String>> {
    let v = { let t = r.pick(&p.texts); run_of(window(r, t, 4000)) };
    let at: Vec<usize> = (0..v.len().saturating_sub(n - 1)).filter(|i| v[*i..i + n].iter().all(|w| p.set.contains(w))).collect();
    (!at.is_empty()).then(|| { let a = *r.pick(&at); v[a..a + n].to_vec() })
}
/// The text as it stands: `n` groups of signs between white space.
fn raw(r: &mut Rng, p: &Pool, n: usize) -> Option<String> {
    let t = r.pick(&p.texts);
    let w = window(r, t, n * 14 + 80);
    let at: Vec<usize> = w.char_indices().filter(|(i, c)| c.is_whitespace() && *i > 0).map(|x| x.0).collect();
    (at.len() > n).then(|| { let a = r.below(at.len() - n); w[at[a]..at[a + n]].trim().to_string() }).filter(|s| !s.is_empty())
}
fn cut_end(r: &mut Rng, w: &str) -> String { let c: Vec<char> = w.chars().collect(); let n = c.len(); c[..n.min(2 + r.below(n.max(3) - 2))].iter().collect() }
fn cut_start(r: &mut Rng, w: &str) -> String { let c: Vec<char> = w.chars().collect(); c[r.below(c.len().saturating_sub(1).max(1))..].iter().collect() }

type Make = fn(&mut Rng, &Pool) -> Option<Text>;
const FAMILIES: [(&str, Make); 32] = [
    ("word", |r, p| words(r, p, 1).map(|w| Text::Words(w.concat()))),
    ("word rare", |r, p| Some(Text::Words(r.pick(&p.rare).clone()))),
    ("word common", |r, p| Some(Text::Words(r.pick(&p.top[..100]).clone()))),
    ("word not ascii", |r, p| (!p.foreign.is_empty()).then(|| Text::Words(r.pick(&p.foreign).clone()))),
    ("word absent", |r, p| { let mut c: Vec<char> = r.pick(&p.rare).chars().collect(); for _ in 0..3 { let i = r.below(c.len()); c[i] = (b'a' + r.below(26) as u8) as char } c.push('q'); Some(Text::Words(c.into_iter().collect())) }),
    ("2 words", |r, p| all_of(r, p, 2)),
    ("3 words", |r, p| all_of(r, p, 3)),
    ("5 words", |r, p| all_of(r, p, 5)),
    ("2 common words", |r, p| Some(Text::Words(format!("{} {}", r.pick(&p.top), r.pick(&p.top))))),
    ("common and rare", |r, p| Some(Text::Words(format!("{} {}", r.pick(&p.top), r.pick(&p.rare))))),
    ("common and absent", |r, p| Some(Text::Words(format!("{} {}zqx{}", r.pick(&p.top), r.pick(&p.rare), r.below(1000))))),
    ("phrase 2", |r, p| words(r, p, 2).map(|w| Text::Phrase(w.join(" ")))),
    ("phrase 2 common", |r, p| common(r, p, 2).map(|w| Text::Phrase(w.join(" ")))),
    ("phrase 3", |r, p| words(r, p, 3).map(|w| Text::Phrase(w.join(" ")))),
    ("phrase 3 common", |r, p| common(r, p, 3).map(|w| Text::Phrase(w.join(" ")))),
    ("phrase 4", |r, p| words(r, p, 4).map(|w| Text::Phrase(w.join(" ")))),
    ("phrase 4 common", |r, p| common(r, p, 4).map(|w| Text::Phrase(w.join(" ")))),
    ("phrase 6-8", |r, p| { let n = 6 + r.below(3); words(r, p, n).map(|w| Text::Phrase(w.join(" "))) }),
    ("phrase 9-19", |r, p| { let n = 9 + r.below(11); words(r, p, n).map(|w| Text::Phrase(w.join(" "))) }),
    ("phrase 20-70", |r, p| { let n = 20 + r.below(51); words(r, p, n).map(|w| Text::Phrase(w.join(" "))) }),
    ("phrase in a wrong order", |r, p| { let n = 3 + r.below(3); let mut w = words(r, p, n)?; let i = r.below(n - 1); w.swap(i, i + 1); Some(Text::Phrase(w.join(" "))) }),
    ("phrase of two ends", |r, p| { let (a, b) = (words(r, p, 2)?, words(r, p, 2)?); Some(Text::Phrase([a, b].concat().join(" "))) }),
    ("prefix 1", |r, p| { let w = words(r, p, 1)?.concat(); Some(Text::Prefix(cut_end(r, &w))) }),
    ("prefix 2-5", |r, p| { let n = 2 + r.below(4); let mut w = words(r, p, n)?; w[n - 1] = cut_end(r, &w[n - 1]); Some(Text::Prefix(w.join(" "))) }),
    ("contains 1", |r, p| { let w = words(r, p, 1)?.concat(); let c: Vec<char> = w.chars().collect(); if c.len() < 5 { return None } let n = 3 + r.below(c.len() - 4); let a = r.below(c.len() - n + 1); Some(Text::Contains(c[a..a + n].iter().collect())) }),
    ("contains 1 short", |r, p| { let w = words(r, p, 1)?.concat(); let c: Vec<char> = w.chars().collect(); if c.len() < 3 { return None } let a = r.below(c.len() - 1); Some(Text::Contains(c[a..a + 2].iter().collect())) }),
    ("contains 2-5", |r, p| { let n = 2 + r.below(4); let mut w = words(r, p, n)?; w[0] = cut_start(r, &w[0]); w[n - 1] = cut_end(r, &w[n - 1]); Some(Text::Contains(w.join(" "))) }),
    ("phrase not ascii", |r, p| near_foreign(r, p).map(Text::Phrase)),
    ("contains not ascii", |r, p| { let s = near_foreign(r, p)?; let c: Vec<char> = s.chars().collect(); let a = c.iter().position(|c| !c.is_ascii())?; let from = a.saturating_sub(r.below(6)); Some(Text::Contains(c[from..(a + 2 + r.below(5)).min(c.len())].iter().collect())) }),
    ("typed words", |r, p| { let n = 1 + r.below(5); raw(r, p, n).map(Text::Words) }),
    ("typed phrase", |r, p| { let n = 2 + r.below(8); raw(r, p, n).map(Text::Phrase) }),
    ("typed contains", |r, p| { let t = r.pick(&p.texts); let n = 6 + r.below(40); Some(Text::Contains(window(r, t, n).to_string())) }),
];
/// Words of one text, from different places.
fn all_of(r: &mut Rng, p: &Pool, n: usize) -> Option<Text> {
    let t = r.pick(&p.texts);
    let mut w = vec![];
    for _ in 0..n { let v = run_of(window(r, t, 200)); if v.len() < 3 { return None } w.push(v[1 + r.below(v.len() - 2)].clone()) }
    Some(Text::Words(w.join(" ")))
}
/// The text around a letter that is not ASCII.
fn near_foreign(r: &mut Rng, p: &Pool) -> Option<String> {
    if p.other.is_empty() { return None }
    let t = &p.texts[*r.pick(&p.other)];
    let at: Vec<usize> = t.char_indices().filter(|(_, c)| !c.is_ascii() && c.is_alphanumeric()).map(|x| x.0).collect();
    let i = *r.pick(&at);
    let a = t[..i].char_indices().rev().take(2 + r.below(14)).last().map_or(i, |x| x.0);
    let b = t[i..].char_indices().take(3 + r.below(16)).last().map_or(t.len(), |x| i + x.0);
    Some(t[a..b].to_string())
}

// ---- a text and a second condition ----

/// A span with its trace: the start of the trace, and the text that the question is made of.
struct Hit<'a> { span: &'a Span, trace_start: i64 }
fn with(t: Text) -> Filter { Filter { text: Some(t), ..Default::default() } }
fn both(a: Text, b: Text) -> Filter { Filter { text: Some(a), and: vec![with(b)], ..Default::default() } }
fn phrase(r: &mut Rng, p: &Pool, n: usize) -> Option<Text> { words(r, p, n).map(|w| Text::Phrase(w.join(" "))) }
fn common_phrase(r: &mut Rng, p: &Pool) -> Option<Text> { let n = 2 + r.below(4); common(r, p, n).map(|w| Text::Phrase(w.join(" "))) }
fn contains(r: &mut Rng, p: &Pool) -> Option<Text> { let n = 2 + r.below(4); let mut w = words(r, p, n)?; w[0] = cut_start(r, &w[0]); w[n - 1] = cut_end(r, &w[n - 1]); Some(Text::Contains(w.join(" "))) }
type MakeText = fn(&mut Rng, &Pool) -> Option<Filter>;
const TEXTS: [(&str, MakeText); 5] = [
    ("2 words", |r, p| all_of(r, p, 2).map(with)),
    ("common phrase", |r, p| common_phrase(r, p).map(with)),
    ("phrase 6-19", |r, p| { let n = 6 + r.below(14); phrase(r, p, n).map(with) }),
    ("contains 2-5", |r, p| contains(r, p).map(with)),
    // web/viewer/src/lib/search.ts: the words, and the last one as the start of a word, each a condition on one span.
    ("viewer", |r, p| { let n = 2 + r.below(2); let Text::Words(w) = all_of(r, p, n)? else { return None }; let (a, last) = w.rsplit_once(' ')?; if last.chars().count() < 4 { return None } let last = cut_end(r, last); (last.chars().count() >= 3).then(|| Filter { and: vec![with(Text::Words(a.into())), with(Text::Prefix(last))], ..Default::default() }) }),
];
const TWO: [(&str, MakeText); 3] = [
    ("word and phrase", |r, p| Some(both(all_of(r, p, 1)?, { let n = 3 + r.below(4); phrase(r, p, n)? }))),
    ("phrase and phrase", |r, p| Some(both(common_phrase(r, p)?, common_phrase(r, p)?))),
    ("phrase and contains", |r, p| Some(both(common_phrase(r, p)?, contains(r, p)?))),
];
/// What the second condition needs to know of the data set.
struct Facts { /// the first and the last start of a trace; the start of the first trace of each pack of 64 MiB, and the end
    first: i64, last: i64, starts: Vec<i64>, /// the name that about 1 row in 100 has
    name: String }
/// (the condition on a span, the condition on a trace, the trace list asks for the time or the user of the trace)
type MakeFacts = fn(&mut Rng, &Facts, &Hit) -> Option<(Filter, TraceFilter)>;
const CONDITIONS: [(&str, MakeFacts); 6] = [
    ("time that cuts", |r, f, h| { let all = (f.last - f.first) as usize; let n = all / 20 + r.below(all / 2); let from = h.span.started_at - r.below(n) as i64; Some(range(from, from + n as i64)) }),
    // By the start of a trace these are whole packs; by the start of a span the last one is cut a little.
    ("time of whole packs", |r, f, h| {
        let k = f.starts.partition_point(|s| *s <= h.trace_start).checked_sub(1)?;
        let (a, b) = (r.below(k + 1), k + 1 + r.below(f.starts.len() - k - 1));
        Some(range(f.starts[a], f.starts[b]))
    }),
    ("nearly all rows", |_, _, h| h.span.error.is_none().then(|| (Filter { has_error: Some(false), ..Default::default() }, TraceFilter::default()))),
    ("1 row in 100", |_, f, h| (h.span.name == f.name).then(|| (Filter { name: Some(f.name.clone()), ..Default::default() }, TraceFilter::default()))),
    ("one user", |_, _, h| h.span.user_id.clone().map(|u| (Filter { user_id: Some(u.clone()), ..Default::default() }, TraceFilter { user_id: Some(u), ..Default::default() }))),
    ("one trace", |_, _, h| Some((Filter { trace_id: Some(h.span.trace_id.clone()), ..Default::default() }, TraceFilter { trace_id: Some(h.span.trace_id.clone()), ..Default::default() }))),
];
fn range(from: i64, to: i64) -> (Filter, TraceFilter) { (Filter { from: Some(from), to: Some(to), ..Default::default() }, TraceFilter { from: Some(from), to: Some(to), ..Default::default() }) }

/// `per` questions of each pair of a text and a condition. The text is of a span that meets the condition. The trace
/// list has the condition on the trace where the viewer sends it so (its time range, a user, a trace), and for the
/// whole packs; else on the span.
fn conditions(r: &mut Rng, p: &Pool, f: &Facts, hits: &[Hit], per: usize, out: &mut Vec<Question>) {
    let pairs = TEXTS.iter().flat_map(|t| CONDITIONS.iter().map(move |c| (t, Some(c)))).chain(TWO.iter().flat_map(|t| [(t, None), (t, Some(&CONDITIONS[0]))]));
    for ((text, make_text), c) in pairs {
        let family = format!("{text} | {}", c.map_or("no condition", |c| c.0));
        let (mut n, mut tries, mut seen) = (0, 0, HashSet::new());
        while n < per && tries < per * 2000 {
            tries += 1;
            let h = r.pick(hits);
            let (facts, traces) = match c { Some(c) => match (c.1)(r, f, h) { Some(x) => x, None => continue }, None => Default::default() };
            let t = if r.one_in(3) { &h.span.output } else { &h.span.input };
            if t.len() < 60 { continue }
            let Some(q) = make_text(r, &Pool { texts: vec![t.clone()], set: p.set.clone(), ..Default::default() }) else { continue };
            if crate::facts::split(&q).is_ok_and(|s| s.0.iter().any(|t| parse(t).is_err())) || !seen.insert(serde_json::to_string(&(&q, &facts)).unwrap()) { continue }
            let filter = Filter { text: q.text.clone(), and: q.and.clone(), ..facts };
            let on_trace = *text == "viewer" && traces != TraceFilter::default() || c.is_some_and(|c| c.0 == "time of whole packs");
            let (traces, any_span) = if on_trace { (traces, q) } else { (TraceFilter::default(), filter.clone()) };
            out.push(Question { id: out.len(), family: family.clone(), filter, traces, any_span });
            n += 1;
        }
        if n < per { eprintln!("{family}: only {n}") }
    }
}

pub fn make(dir: &str, seed: u64, per: usize) -> Res<()> {
    let runs = Runs::read(dir)?;
    let src = Source::open(&runs.source)?;
    let r = &mut Rng(seed);
    let (mut lines, mut from): (Vec<(u64, u32)>, Vec<usize>) = (vec![], vec![]);
    for _ in 0..6000 { let i = r.below(runs.runs.len()); from.push(i); lines.push(*r.pick(&runs.runs[i].lines)) }
    let mut p = Pool { texts: vec![], other: vec![], top: vec![], set: HashSet::new(), rare: vec![], foreign: vec![] };
    let mut spans = vec![];
    for s in par(lines.len(), THREADS, |i| src.at(lines[i])) {
        let s = s?;
        if spans.len() < 3000 { spans.push(s.clone()) }
        let other = |t: &str| t.chars().any(|c| !c.is_ascii() && c.is_alphanumeric());
        for t in [s.input, s.output] {
            if t.len() < 20 { continue }
            let o = other(&t);
            // The first 2,000 texts, and the next ones only with other letters.
            if p.texts.len() < 2000 || o { if o { p.other.push(p.texts.len()) } p.texts.push(t) }
        }
    }
    let sets = par(p.texts.len().min(1500), THREADS, |i| run_of(&p.texts[i]).into_iter().collect::<HashSet<_>>());
    let mut df: HashMap<String, usize> = HashMap::new();
    for s in sets { for w in s { *df.entry(w).or_insert(0) += 1 } }
    let mut v: Vec<(usize, String)> = df.into_iter().map(|(w, n)| (n, w)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    p.top = v.iter().take(250).map(|x| x.1.clone()).collect();
    p.set = p.top.iter().cloned().collect();
    p.rare = v.iter().filter(|x| x.0 <= 2 && x.1.len() < 60).map(|x| x.1.clone()).collect();
    p.foreign = v.iter().filter(|x| !x.1.is_ascii()).map(|x| x.1.clone()).collect();
    let (mut seen, mut out) = (HashSet::new(), vec![]);
    for (family, f) in FAMILIES {
        let (mut n, mut tries) = (0, 0);
        while n < per && tries < per * 50 {
            tries += 1;
            let Some(t) = f(r, &p) else { continue };
            if parse(&t).is_err() || !seen.insert(format!("{t:?}")) { continue }
            out.push(Question { id: out.len(), family: family.into(), filter: with(t.clone()), traces: TraceFilter::default(), any_span: with(t) });
            n += 1;
        }
        if n < per { eprintln!("{family}: only {n}") }
    }
    let one = out.len();
    // The first run of a trace has its start.
    let mut start = HashMap::new();
    for x in &runs.runs { let s = start.entry(&x.trace).or_insert(x.first); *s = x.first.min(*s) }
    let hits: Vec<Hit> = spans.iter().zip(&from).map(|(span, i)| Hit { span, trace_start: start[&runs.runs[*i].trace] }).collect();
    let mut names: HashMap<&str, usize> = HashMap::new();
    for s in &spans { *names.entry(&s.name).or_default() += 1 }
    let part = |n: usize| (n as f64 / spans.len() as f64 / 0.01).ln().abs();
    let name = names.iter().min_by(|a, b| part(*a.1).total_cmp(&part(*b.1)).then(a.0.cmp(b.0))).ok_or("no span")?;
    let mut f = Facts { first: *start.values().min().unwrap(), last: *start.values().max().unwrap(), starts: crate::build::plan(&runs, 64 << 20, 0).packs.iter().map(|p| start[&runs.runs[p[0]].trace]).collect(), name: name.0.to_string() };
    f.starts.push(f.last + 1);
    // The rows of the name are few: every one of the sample is in the row to pick from as often as the others together.
    let mut hits = hits;
    let few: Vec<Hit> = hits.iter().filter(|h| h.span.name == f.name).map(|h| Hit { ..*h }).collect();
    while hits.len() < 2 * spans.len() { hits.extend(few.iter().map(|h| Hit { ..*h })) }
    conditions(&mut Rng(seed + 1), &p, &f, &hits, per * 5 / 9, &mut out);
    let mut f = std::io::BufWriter::new(std::fs::File::create(format!("{dir}/questions.jsonl"))?);
    for q in &out { serde_json::to_writer(&mut f, q)?; f.write_all(b"\n")? }
    f.flush()?;
    println!("{}", serde_json::json!({"questions": out.len(), "one_text_alone": one, "families": out.iter().map(|q| &q.family).collect::<HashSet<_>>().len(), "seed": seed, "share_of_the_rare_name": *name.1 as f64 / spans.len() as f64}));
    Ok(())
}
pub fn read(dir: &str) -> Res<Vec<Question>> {
    std::io::BufReader::new(std::fs::File::open(format!("{dir}/questions.jsonl"))?).lines().map(|l| Ok(serde_json::from_str(&l?)?)).collect()
}
