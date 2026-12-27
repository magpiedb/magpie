//! The runs of a source in the order of the pack, each row with its sharing (revision 2, section 3).
use crate::format::{MAX_FRAME, MAX_RUN_ROWS};
use crate::rules::plain;
use crate::util::*;
use magpiedb::Span;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::fs::FileExt;

/// The rows of the three real data sets.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct In {
    trace_id: String,
    user_id: String,
    span_id: String,
    parent_span_id: Option<String>,
    name: String,
    span_type: String,
    model: Option<String>,
    started_at: i64,
    ended_at: i64,
    input_tokens: u64,
    output_tokens: u64,
    error: Option<String>,
    input: String,
    output: String,
}

/// A line of a source file: a row of a real data set, or a `Span` as JSON (the made-up stores).
pub struct Source { pub file: File, pub path: String, real: bool }
impl Source {
    pub fn open(path: &str) -> Res<Source> {
        let file = File::open(path)?;
        let mut first = vec![];
        BufReader::new(File::open(path)?).read_until(10, &mut first)?;
        Ok(Source { file, path: path.into(), real: serde_json::from_slice::<In>(&first).is_ok() })
    }
    pub fn span(&self, line: &[u8]) -> Res<Span> {
        if !self.real { return Ok(serde_json::from_slice(line)?) }
        let i: In = serde_json::from_slice(line)?;
        let mut s = Span::new(i.trace_id, i.span_id, i.span_type, i.started_at);
        s.parent_span_id = i.parent_span_id;
        s.name = i.name;
        s.model = i.model;
        s.user_id = Some(i.user_id);
        s.ended_at = Some(i.ended_at);
        s.input_tokens = i.input_tokens;
        s.output_tokens = i.output_tokens;
        s.error = i.error;
        (s.input, s.output) = (i.input, i.output);
        Ok(s)
    }
    pub fn at(&self, (at, n): (u64, u32)) -> Res<Span> {
        let mut b = vec![0; n as usize];
        self.file.read_exact_at(&mut b, at)?;
        self.span(&b)
    }
    /// Every line: its place and its bytes.
    pub fn each(&self, mut f: impl FnMut((u64, u32), &[u8]) -> Res<()>) -> Res<()> {
        let mut r = BufReader::with_capacity(8 << 20, File::open(&self.path)?);
        let (mut at, mut b) = (0u64, vec![]);
        loop {
            b.clear();
            let n = r.read_until(10, &mut b)?;
            if n == 0 { return Ok(()) }
            f((at, n as u32), &b)?;
            at += n as u64;
        }
    }
}

/// One run (the spans of a trace that are packed together, or a part of them when they are many bytes: `share`): its
/// place in `runs.bin` and what the writer must know.
#[derive(Serialize, Deserialize, Clone)]
pub struct Run {
    pub trace: String,
    pub epoch: u8,
    pub at: u64,
    pub head: u32,
    pub tails: u32,
    pub outs: u32,
    /// Bytes of the whole texts, before sharing; the largest row.
    pub whole: u64,
    pub largest: u64,
    pub first: i64,
    pub last: i64,
    pub special: u8,
    /// The lines of the rows, in the order of the pack (`tree_order`): place and length in the source.
    pub lines: Vec<(u64, u32)>,
}
impl Run {
    pub fn new_bytes(&self) -> u64 { self.tails as u64 + self.outs as u64 }
}
/// The hard limits of revision 2 (section 0, 3C and 5A): a trace over one is not packed and stays live.
pub fn over(trace: &[Run]) -> bool {
    let sum = |f: fn(&Run) -> u64| trace.iter().map(f).sum::<u64>();
    sum(|r| r.lines.len() as u64) > MAX_ROWS || sum(Run::new_bytes) > MAX_NEW || sum(|r| r.whole) > MAX_WHOLE || trace.iter().any(|r| r.largest > (MAX_FRAME - FRAME_HEAD - ROW_HEAD) as u64)
}
pub const MAX_ROWS: u64 = 1 << 16;
pub const MAX_NEW: u64 = 16 << 20;
pub const MAX_WHOLE: u64 = 1 << 30;
/// A run is cut at this many plain bytes, or later when one row alone is large (`share`).
pub const CUT: usize = 1 << 20;
/// The most bytes that a frame has before its rows, and that a row has in the head of a frame.
const FRAME_HEAD: usize = 16;
const ROW_HEAD: usize = 20;

#[derive(Serialize, Deserialize)]
pub struct Runs {
    pub source: String,
    pub raw: u64,
    pub rows: u64,
    pub runs: Vec<Run>,
    /// Lines that are never packed (made-up stores: late spans that are still live).
    pub live: Vec<(u64, u32)>,
}
impl Runs {
    pub fn read(dir: &str) -> Res<Runs> { Ok(serde_json::from_reader(BufReader::new(File::open(format!("{dir}/runs.json"))?))?) }
}

pub fn lcp(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let mut i = 0;
    while i + 256 <= n && a[i..i + 256] == b[i..i + 256] { i += 256 }
    while i < n && a[i] == b[i] { i += 1 }
    i
}
/// How much of `new` can be taken from `old`: up to right after a shared plain sign (the tokenizer starts anew there on
/// both sides), or all of two equal texts.
pub fn shared(old: &str, new: &str) -> usize {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let n = lcp(a, b);
    if n == a.len() && n == b.len() { return n }
    b[..n].iter().rposition(|c| plain(*c)).map_or(0, |i| i + 1)
}
/// The characters whose lower case has an ASCII letter: a byte search for a word with that letter would miss them.
pub fn special(s: &str) -> u8 {
    if s.is_ascii() { return 0 }
    s.chars().fold(0, |m, c| m | match c { 'ß' | 'ẞ' => 1, 'İ' => 2, '\u{212A}' => 4, _ => 0 })
}
const BACK: usize = 8;
const LEAST: usize = 32;

/// For each row (in the order of time) the earlier row that it shares most with and how much, and where the runs start.
/// A trace of many bytes becomes several runs, the first row of each whole. A run is cut before the row that takes it
/// over `cut` bytes, or over 4 times the whole size of that row: so the cuts cost at most about a quarter, until
/// `MAX_FRAME` stops it.
fn share(rows: &[(String, String)], cut: usize) -> (Vec<(Option<usize>, usize)>, Vec<usize>) {
    let (mut up, mut starts, mut size) = (vec![(None, 0); rows.len()], vec![0], 0);
    for (i, (input, output)) in rows.iter().enumerate() {
        let from = starts[starts.len() - 1];
        for j in (i.saturating_sub(BACK).max(from)..i).rev() {
            let s = shared(&rows[j].0, input);
            if s > up[i].1 && s >= LEAST { up[i] = (Some(j), s) }
        }
        let whole = input.len() + output.len() + ROW_HEAD;
        if i > from && (size + whole - up[i].1 > (4 * whole).max(cut).min(MAX_FRAME - FRAME_HEAD) || i - from == MAX_RUN_ROWS) {
            starts.push(i);
            (up[i], size) = ((None, 0), 0);
        }
        size += whole - up[i].1;
    }
    (up, starts)
}

/// The order of the rows of a run in the pack: the tree of the inputs, from the root down. Of two rows that share with
/// one row, the one that shares more comes first, and the largest tree comes last. So the rows that have a piece of
/// input text are neighbours, and most often the last rows of the run. Gives (row, its earlier row, how much it shares).
fn tree_order(up: &[(Option<usize>, usize)], run: std::ops::Range<usize>) -> Vec<(usize, Option<usize>, usize)> {
    let at = run.start;
    let mut below: Vec<Vec<usize>> = vec![vec![]; run.len()];
    let mut size = vec![1; run.len()];
    for i in run.clone().rev() { if let Some(j) = up[i].0 { below[j - at].push(i); size[j - at] += size[i - at] } }
    let mut stack: Vec<usize> = run.clone().filter(|i| up[*i].0.is_none()).collect();
    stack.sort_by_key(|i| size[*i - at]);
    stack.reverse();
    let mut out = Vec::with_capacity(run.len());
    while let Some(i) = stack.pop() {
        out.push((i, up[i].0, up[i].1));
        below[i - at].sort_by_key(|c| (up[*c].1, std::cmp::Reverse(*c)));
        stack.extend(&below[i - at]);
    }
    out
}

/// head: per row the distance to an earlier row (0: none), how much shorter than that row's input the shared part is,
/// the length of the rest of the input, the length of the output. Then the rests, then the outputs.
fn encode(rows: &[(String, String)], order: &[(usize, Option<usize>, usize)], head: &mut Vec<u8>, tails: &mut Vec<u8>, outs: &mut Vec<u8>) {
    let mut place = vec![0; rows.len()];
    for (at, &(i, up, n)) in order.iter().enumerate() {
        place[i] = at;
        let (input, output) = &rows[i];
        vput(head, up.map_or(0, |j| at - place[j]) as u64);
        if let Some(j) = up { vput(head, (rows[j].0.len() - n) as u64) }
        vput(head, (input.len() - n) as u64);
        vput(head, output.len() as u64);
        tails.extend(&input.as_bytes()[n..]);
        outs.extend(output.as_bytes());
    }
}

pub fn prep(source: &str, dir: &str, cut: usize) -> Res<serde_json::Value> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct K { trace_id: String, span_id: String, started_at: i64 }
    std::fs::create_dir_all(dir)?;
    let src = Source::open(source)?;
    let epochs = std::fs::read(format!("{source}.epoch")).ok();
    let mut groups: HashMap<(u8, String), Vec<(i64, String, (u64, u32))>> = HashMap::new();
    let (mut live, mut raw, mut rows) = (vec![], 0u64, 0u64);
    src.each(|at, line| {
        let k: K = serde_json::from_slice(line)?;
        let e = epochs.as_ref().map_or(0, |e| e[rows as usize]);
        (raw, rows) = (raw + line.len() as u64, rows + 1);
        if e == 9 { live.push(at) } else { groups.entry((e, k.trace_id)).or_default().push((k.started_at, k.span_id, at)) }
        Ok(())
    })?;
    let mut order: Vec<_> = groups.into_iter().collect();
    // Two copies with one id and one start keep the order of the source: each is a row of its own.
    order.iter_mut().for_each(|(_, l)| l.sort());
    order.sort_by(|((e, t), l), ((f, u), m)| (e, l[0].0, t).cmp(&(f, m[0].0, u)));
    let mut out = BufWriter::new(File::create(format!("{dir}/runs.bin"))?);
    let (mut runs, mut pos) = (Vec::<Run>::with_capacity(order.len()), 0u64);
    for part in order.chunks(256) {
        let done: Vec<Res<Vec<(Run, Vec<u8>)>>> = par(part.len(), THREADS, |i| {
            let ((epoch, trace), lines) = &part[i];
            let mut texts = Vec::with_capacity(lines.len());
            for l in lines { let s = src.at(l.2)?; texts.push((s.input, s.output)) }
            let (up, starts) = share(&texts, cut);
            starts.iter().enumerate().map(|(k, from)| {
                let of = *from..starts.get(k + 1).copied().unwrap_or(texts.len());
                let (mut head, mut tails, mut outs) = (vec![], vec![], vec![]);
                let order = tree_order(&up, of.clone());
                encode(&texts, &order, &mut head, &mut tails, &mut outs);
                let size = |t: &(String, String)| (t.0.len() + t.1.len()) as u64;
                let run = Run {
                    trace: trace.clone(), epoch: *epoch, at: 0, head: head.len() as u32, tails: u32::try_from(tails.len())?, outs: u32::try_from(outs.len())?,
                    whole: texts[of.clone()].iter().map(size).sum(), largest: texts[of.clone()].iter().map(size).max().unwrap_or(0), first: lines[of.start].0, last: lines[of.end - 1].0,
                    special: special(std::str::from_utf8(&tails)?) | special(std::str::from_utf8(&outs)?),
                    lines: order.iter().map(|o| lines[o.0].2).collect(),
                };
                head.extend(tails);
                head.extend(outs);
                Ok((run, head))
            }).collect()
        });
        for (mut run, bytes) in done.into_iter().collect::<Res<Vec<_>>>()?.into_iter().flatten() {
            run.at = pos;
            out.write_all(&bytes)?;
            pos += bytes.len() as u64;
            runs.push(run);
        }
    }
    out.flush()?;
    let max = |f: fn(&Run) -> u64| runs.iter().map(f).max().unwrap_or(0);
    let sizes = json!({"source_bytes": raw, "rows": rows, "runs": runs.len(), "cut": cut, "traces": runs.chunk_by(|a, b| (a.epoch, &a.trace) == (b.epoch, &b.trace)).count(), "new_text": runs.iter().map(Run::new_bytes).sum::<u64>(), "whole_text": runs.iter().map(|r| r.whole).sum::<u64>(),
        "traces_over_a_limit": runs.chunk_by(|a, b| (a.epoch, &a.trace) == (b.epoch, &b.trace)).filter(|t| over(t)).count(), "most_rows": max(|r| r.lines.len() as u64), "most_new": max(Run::new_bytes), "most_whole": max(|r| r.whole), "largest_row": max(|r| r.largest),
        "runs_with_special": runs.iter().filter(|r| r.special > 0).count()});
    serde_json::to_writer(BufWriter::new(File::create(format!("{dir}/runs.json"))?), &Runs { source: source.into(), raw, rows, runs, live })?;
    Ok(sizes)
}
