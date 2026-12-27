//! Writes a pack file: frames of whole runs, the start text, list 1 (words), list 2 (two words next to each other),
//! list 3 (three words) and so on, the tables, the footer.
//!
//! LIST 1 says for each run the rows that have the word: a word of a shared text is in every row that inherits it, so
//! for most runs that is a few numbers (a run of a chat: "from row k to the end").
//! LIST n has the keys of n common words that follow each other: those whose first n-1 words and last n-1 words are
//! both common in list n-1. Common: in at least 1 of `every` frames. A key of list n is the two numbers of these two
//! in list n-1. For each run with a common key it says the rows that have it, told from the rows that have both of these
//! two; of every other key only the runs, so its text must be looked at: less than 1 of `every` frames.
//! POPULAR BLOCKS: lines that the first input of many runs has (a system prompt), with the rows that have them.
use crate::format::*;
use crate::runs::Runs;
use crate::scan::NONE;
use crate::tokenizer::{each_word, Words};
use crate::util::*;
use serde_json::json;
use std::collections::HashMap;
use std::fs::File;
use std::hash::Hash;
use std::io::{BufWriter, Write};
use std::os::unix::fs::FileExt;

/// New text per frame, at least; bytes of the start text, at most; plain bytes per page of a list; words in at least
/// 1 of `every` frames are common; the last list (1: only words); do the lists of longer keys have the rows of their
/// common keys (else no rows, but a number for each key); plain bytes of the popular blocks, at most.
#[derive(Clone, Copy, Debug)]
pub struct Shape { pub frame: usize, pub start_text: usize, pub page: usize, pub every: usize, pub depth: usize, pub rows: bool, pub blocks: usize }
pub const SHAPE: Shape = Shape { frame: 64 << 10, start_text: 4 << 20, page: 32 << 10, every: 5, depth: 8, rows: true, blocks: MAX_TABLE };
pub const LEVEL: i32 = 19;
/// Bytes that a popular block takes over on each side, at most: longer than a phrase that a person asks for.
const AROUND: usize = 1024;
/// The most bytes that the number of blocks takes.
const BLOCKS_HEAD: usize = 2;

/// The plain bytes of a frame: the mask of its special characters, the lengths, then all heads, all rests, all outputs.
struct Plain { bytes: Vec<u8>, runs: std::ops::Range<usize> }

/// A key in a run: where its two streams and its bits are.
struct Entry { key: u32, run: u32, at: u32, ends: u32, others: u32, bits: u32 }
/// The keys of one frame, by key and run.
struct Entries<K> { keys: Vec<K>, list: Vec<Entry>, starts: Vec<u32>, buf: Vec<u8>, bits: Vec<u64>, main: Vec<u32>, /// rows with the key
    total: Vec<u32> }

/// For one frame: each key with its rows per run. `f` gives the keys of a node (with the common words at the last
/// position before it) and of an output. `within`: the rows of a run that can have the key (None: all); `rows`: no
/// rows are wanted.
fn entries<K: Hash + Eq + Clone>(p: &Plain, runs: &[u32], rows: bool, within: impl Fn(&K, u32) -> Option<Vec<u64>>, mut f: impl FnMut(&str, &mut Vec<Vec<u32>>, &mut dyn FnMut(&K))) -> Entries<K> {
    let mut ids: HashMap<K, u32> = HashMap::new();
    let mut out = Entries { keys: vec![], list: vec![], starts: vec![], buf: vec![], bits: vec![], main: vec![], total: vec![] };
    let mut others = vec![];
    for (run, (layout, tails, outs)) in p.runs.clone().zip(layouts(p, runs)) {
        let n = layout.rows.len();
        let w = n.div_ceil(64);
        let below = layout.rows_below();
        // key -> its place in `out.bits`
        let mut slots: HashMap<u32, usize> = HashMap::new();
        let mut order: Vec<u32> = vec![];
        let (keys, bits) = (&mut out.keys, &mut out.bits);
        let mut add = |key: &K, set: &dyn Fn(&mut [u64])| {
            let id = match ids.get(key) { Some(i) => *i, None => { let i = keys.len() as u32; ids.insert(key.clone(), i); keys.push(key.clone()); i } };
            let at = *slots.entry(id).or_insert_with(|| { order.push(id); bits.resize(bits.len() + w, 0); bits.len() - w });
            set(&mut bits[at..at + w]);
        };
        let mut ends: Vec<Vec<Vec<u32>>> = Vec::with_capacity(layout.nodes.len());
        for (i, node) in layout.nodes.iter().enumerate() {
            let mut last = if node.parent == NONE { vec![] } else { ends[node.parent as usize].clone() };
            f(&tails[node.from as usize..node.to as usize], &mut last, &mut |key| add(key, &|b| b.iter_mut().zip(&below[i * w..]).for_each(|(a, b)| *a |= b)));
            ends.push(last);
        }
        for (i, r) in layout.rows.iter().enumerate() { f(&outs[r.out.0 as usize..r.out.1 as usize], &mut vec![], &mut |key| add(key, &|b| b[i >> 6] |= 1 << (i & 63))) }
        out.total.resize(out.keys.len(), 0);
        for key in order {
            let (at, bits) = (out.buf.len(), slots[&key]);
            others.clear();
            let set = &out.bits[bits..bits + w];
            out.total[key as usize] += set.iter().map(|w| w.count_ones()).sum::<u32>();
            if rows {
                let bit = |b: &[u64], i: usize| b[i >> 6] >> (i & 63) & 1 != 0;
                let can = within(&out.keys[key as usize], run as u32);
                let mut m = 0;
                let has: Vec<bool> = (0..n).filter(|i| can.as_ref().is_none_or(|c| bit(c, *i))).map(|i| { m += (i < layout.main) as usize; bit(set, i) }).collect();
                code(&has, m, &mut out.buf, &mut others);
            }
            out.list.push(Entry { key, run: run as u32, at: at as u32, ends: (out.buf.len() - at) as u32, others: others.len() as u32, bits: bits as u32 });
            out.buf.extend(&others);
        }
        out.main.push(layout.main as u32);
    }
    out.list.sort_unstable_by_key(|e| (e.key, e.run));
    out.starts = vec![0u32; out.keys.len() + 1];
    for e in &out.list { out.starts[e.key as usize + 1] += 1 }
    for i in 0..out.keys.len() { out.starts[i + 1] += out.starts[i] }
    out
}
/// The runs of a frame that this program made: (tree, rests, outputs).
fn layouts<'a>(p: &'a Plain, runs: &[u32]) -> Vec<(crate::scan::Layout, &'a str, &'a str)> {
    let mut b = p.bytes.as_slice();
    let _ = cut(&mut b, 1);
    let mut n = || vget(&mut b).expect("made here") as usize;
    let (h, t) = (n(), n());
    let (mut head, texts) = b.split_at(h);
    let (tails, outs) = std::str::from_utf8(texts).expect("whole texts").split_at(t);
    let (mut t, mut o) = (0, 0);
    p.runs.clone().map(|r| {
        let (l, x, y) = crate::scan::Layout::read(&mut head, runs[r] as usize, &tails.as_bytes()[t..], outs.len() - o).expect("made here");
        (t, o) = (t + x, o + y);
        (l, &tails[t - x..t], &outs[o - y..o])
    }).collect()
}

/// The keys of all frames in order, with where each frame has them.
fn joined<K: Hash + Eq + Ord + Clone>(per: &[Entries<K>]) -> Vec<(K, Vec<(u32, u32)>)> {
    let mut m: HashMap<K, Vec<(u32, u32)>> = HashMap::new();
    for (f, e) in per.iter().enumerate() { for (i, k) in e.keys.iter().enumerate() { m.entry(k.clone()).or_default().push((f as u32, i as u32)) } }
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    v
}
/// A page before it is packed. `first`: its first key as the page starts.
struct RawPage { first: Vec<u8>, names: Vec<u8>, rows: Vec<u8>, cuts: [usize; 2], commons: usize }
/// The pages of one list, and its common keys. A page of names: for each key its name (`name`: told from the key before
/// it on the page), then (how many runs have it) * 2 + (it is common), then without rows how many rows more than runs
/// have it. A page of rows: three streams, each with all keys of the page: the distance to the next run with the key,
/// `ends`, `others` (`format.rs`); without rows only the first.
fn list<K: Hash + Eq + Ord + Clone>(per: &[Entries<K>], shape: &Shape, words: bool, name: impl Fn(Option<&K>, &K, &mut Vec<u8>)) -> (Vec<RawPage>, Vec<K>, usize) {
    let all = joined(per);
    let (mut pages, mut commons, mut last): (Vec<RawPage>, Vec<K>, Option<&K>) = (vec![], vec![], None);
    let (mut names, mut s, mut first, mut before): (Vec<u8>, [Vec<u8>; 3], Vec<u8>, usize) = Default::default();
    for (i, (k, at)) in all.iter().enumerate() {
        if last.is_none() { (first, before) = (vec![], commons.len()); name(None, k, &mut first) }
        name(last, k, &mut names);
        last = Some(k);
        let is = at.len() * shape.every >= per.len();
        if is { commons.push(k.clone()) }
        let (mut next, mut runs, mut total) = (0, 0, 0);
        let rows = words || (shape.rows && is);
        for &(f, id) in at {
            let e = &per[f as usize];
            total += e.total[id as usize] as u64;
            for x in &e.list[e.starts[id as usize] as usize..e.starts[id as usize + 1] as usize] {
                vput(&mut s[0], (x.run - next) as u64);
                (next, runs) = (x.run + 1, runs + 1);
                if !rows { continue }
                let (a, b) = e.buf[x.at as usize..][..(x.ends + x.others) as usize].split_at(x.ends as usize);
                s[1].extend(a);
                s[2].extend(b);
            }
        }
        vput(&mut names, runs * 2 + is as u64);
        if !words && !shape.rows { vput(&mut names, total - runs) }
        if names.len() + s.iter().map(Vec::len).sum::<usize>() >= shape.page || i + 1 == all.len() {
            let s = std::mem::take(&mut s);
            pages.push(RawPage { first: std::mem::take(&mut first), names: std::mem::take(&mut names), rows: s.concat(), cuts: [s[0].len(), s[1].len()], commons: before });
            last = None;
        }
    }
    (pages, commons, all.len())
}
/// The table of the pages of one list; its pages go to the two parts.
fn table(pages: &[RawPage], t: &mut Vec<u8>, names: &mut Vec<u8>, rows: &mut Vec<u8>) -> Res<[usize; 2]> {
    within(pages.iter().map(|p| p.names.len().max(p.rows.len())).max().unwrap_or(0), MAX_PAGE, "bytes in a page")?;
    let z = par(pages.len(), THREADS, |i| (zip(&pages[i].names), zip(&pages[i].rows)));
    let before = [names.len(), rows.len()];
    vput(t, pages.len() as u64);
    for (p, z) in pages.iter().zip(&z) {
        t.extend(&p.first);
        for x in [p.commons, z.0.len(), p.names.len(), z.1.len(), p.rows.len(), p.cuts[0], p.cuts[1]] { vput(t, x as u64) }
        for z in [&z.0, &z.1] { t.extend(crc32fast::hash(z).to_le_bytes()) }
        names.extend(&z.0);
        rows.extend(&z.1);
    }
    Ok([names.len() - before[0], rows.len() - before[1]])
}
/// The writer tests every limit that the reader tests: a file that no reader takes is never made.
fn within(n: usize, most: usize, what: &str) -> Res<()> { if n > most { bad(format!("a pack would have {n} {what}, over the limit of {most}")) } else { Ok(()) } }
fn zip(b: &[u8]) -> Vec<u8> { zstd::bulk::compress(b, LEVEL).expect("zstd") }

/// The rows of the common keys of a list in one frame: (number of the key, run) -> its bits.
struct Known { at: HashMap<(u32, u32), usize>, bits: Vec<u64> }
impl Known {
    fn of<K: Hash + Eq>(e: Entries<K>, num: impl Fn(&K) -> Option<u32>) -> Known {
        let nums: Vec<Option<u32>> = e.keys.iter().map(num).collect();
        Known { at: e.list.iter().filter_map(|x| nums[x.key as usize].map(|n| ((n, x.run), x.bits as usize))).collect(), bits: e.bits }
    }
    /// The rows of a run of `n` rows with both.
    fn both(&self, k: &(u32, u32), run: u32, n: u32) -> Vec<u64> {
        let [a, b] = [k.0, k.1].map(|x| &self.bits[self.at[&(x, run)]..][..n.div_ceil(64) as usize]);
        a.iter().zip(b).map(|(a, b)| a & b).collect()
    }
}

/// The common keys of a list n >= 2: number -> key, and back.
#[derive(Default)]
pub struct Level { pub keys: Vec<(u32, u32)>, pub nums: HashMap<(u32, u32), u32> }
/// The one place that says what a key of list 2, 3, .. is. `levels`: the lists that are known, from list 2 on; `f` gets
/// the keys of the next one. `last`: in, for each list the common keys that end at the last position before the text;
/// out, those that end at its last position.
pub fn grams(text: &str, room: &mut [String; 2], last: &mut Vec<Vec<u32>>, common: impl Fn(&str) -> Option<u32>, levels: &[Level], mut f: impl FnMut((u32, u32))) {
    let n = levels.len() + 1;
    last.resize(n, vec![]);
    let (mut prev, mut cur, mut at) = (std::mem::take(last), vec![vec![]; n], 0); // `at`: one more than the position of `cur`
    // All words of a position are known: what ends there, list by list.
    let mut close = |prev: &mut Vec<Vec<u32>>, cur: &mut Vec<Vec<u32>>| {
        for l in 0..n {
            let (a, b) = cur.split_at_mut(l + 1);
            for x in &prev[l] { for y in &a[l] {
                // The two parts of n words have n-2 words in common: with two words at one position they can be others.
                if l > 0 && levels[l - 1].keys[*x as usize].1 != levels[l - 1].keys[*y as usize].0 { continue }
                if l + 1 == n { f((*x, *y)) } else if let Some(k) = levels[l].nums.get(&(*x, *y)) { b[0].push(*k) }
            } }
        }
        std::mem::swap(prev, cur);
        cur.iter_mut().for_each(Vec::clear);
    };
    each_word::<()>(text, room, |p, w| {
        if at != p + 1 {
            if at > 0 { close(&mut prev, &mut cur) }
            if at != p { prev.iter_mut().for_each(Vec::clear) }
            at = p + 1;
        }
        cur[0].extend(common(std::str::from_utf8(w).expect("a word is UTF-8")));
        Ok(())
    }).unwrap();
    if at > 0 { close(&mut prev, &mut cur) }
    // A word too long to index at the end has a position and is no word.
    let positions = Words::new(text).last().map_or(0, |w| w.position + 1);
    if positions != at { prev.iter_mut().for_each(Vec::clear) }
    *last = prev;
}

/// The blocks of lines that the first input of the largest tree has in at least 1 of 20 runs (a system prompt, the fixed
/// parts of a task), and for each run the rows that have the block: those whose input starts as the first one up to its
/// end. A block starts and ends right after a line break, so its words are the words of every text that has it.
fn popular(frames: &[Plain], rows: &[u32]) -> Vec<(String, Vec<(usize, Vec<u64>, usize)>)> {
    let runs: Vec<crate::scan::ParsedRun> = frames.iter().flat_map(|p| layouts(p, rows)).map(|(layout, tails, outs)| crate::scan::ParsedRun { layout, tails: tails.as_bytes(), outs: outs.as_bytes() }).collect();
    let firsts = par(runs.len(), THREADS, |i| runs[i].layout.input(runs[i].layout.main, runs[i].tails));
    // The rows that start the other trees, with their inputs.
    let others: Vec<Vec<(usize, String)>> = par(runs.len(), THREADS, |i| {
        let l = &runs[i].layout;
        l.roots.iter().filter(|x| **x != l.main).map(|x| (*x, String::from_utf8(l.input(*x, runs[i].tails)).expect("cut at a character"))).collect()
    });
    // The lines of each: (place, text). Only the first 256 KiB.
    let lines = |t: &[u8]| -> Vec<(usize, usize)> { let mut v = vec![]; let mut at = 0; for (i, c) in t.iter().take(256 << 10).enumerate() { if *c == b'\n' { v.push((at, i + 1)); at = i + 1 } } v };
    let mut groups: HashMap<&[u8], Vec<usize>> = HashMap::new(); // runs whose first input starts with the same 256 bytes
    for (i, t) in firsts.iter().enumerate().filter(|x| x.1.len() >= 256) { groups.entry(&t[..256]).or_default().push(i) }
    let mut groups: Vec<_> = groups.into_values().filter(|g| g.len() >= 2 && g.len() * 20 >= runs.len()).collect();
    groups.sort();
    let mut out = vec![];
    for g in groups {
        // The prompt can have variants: after the first run as the model, the next one that has little of its blocks.
        let (mut next, mut has) = (Some(g[0]), vec![0; g.len()]); // `has`: the bytes of the blocks of each run
        for _ in 0..4 {
            let Some(m) = next else { break };
            let (model, ml) = (&firsts[m], lines(&firsts[m]));
            // For each run where each line of the model is: first the lines that are there once in both, then from line to
            // line forward and back, as long as the text is the same.
            let one = |t: &[u8]| -> HashMap<Vec<u8>, usize> { let mut n: HashMap<Vec<u8>, (usize, usize)> = HashMap::new(); for (a, z) in lines(t) { let e = n.entry(t[a..z].to_vec()).or_insert((a, 0)); e.1 += 1 } n.into_iter().filter(|x| x.1.1 == 1).map(|x| (x.0, x.1.0)).collect() };
            let mine = one(model);
            let place: Vec<Vec<usize>> = par(g.len(), THREADS, |k| {
                let t = &firsts[g[k]];
                let by = one(t);
                let mut p: Vec<usize> = ml.iter().map(|(a, z)| by.get(&model[*a..*z]).copied().filter(|_| mine.contains_key(&model[*a..*z])).unwrap_or(usize::MAX)).collect();
                for i in 1..ml.len() { let x = &model[ml[i].0..ml[i].1]; if p[i] == usize::MAX && p[i - 1] != usize::MAX { let at = p[i - 1] + ml[i - 1].1 - ml[i - 1].0; if t[at..].starts_with(x) { p[i] = at } } }
                for i in (1..ml.len()).rev() { let x = &model[ml[i - 1].0..ml[i - 1].1]; if p[i - 1] == usize::MAX && p[i] != usize::MAX && p[i] >= x.len() && t[..p[i]].ends_with(x) && (p[i] == x.len() || t[p[i] - x.len() - 1] == b'\n') { p[i - 1] = p[i] - x.len() } }
                p
            });
            // Blocks: lines that the same runs have, one right after the other.
            let mut i = 0;
            while i < ml.len() {
                let with: Vec<usize> = (0..g.len()).filter(|k| place[*k][i] != usize::MAX).collect();
                let same = |j: usize| place.iter().all(|p| if p[i] == usize::MAX { p[j] == usize::MAX } else { p[j] == p[j - 1] + ml[j - 1].1 - ml[j - 1].0 });
                let mut j = i + 1;
                while j < ml.len() && same(j) { j += 1 }
                let text = &model[ml[i].0..ml[j - 1].1];
                let enough = with.len() >= 2 && with.len() * 20 >= runs.len();
                // The block, and again with what all these runs have around it, from sign to sign: a phrase can go over
                // its border.
                let (mut a, mut b) = (AROUND, AROUND);
                for k in with.iter().filter(|_| enough) {
                    let parts = |k: usize| { let (t, at) = (&firsts[g[k]], place[k][i]); (&t[..at], &t[at + text.len()..]) };
                    let ((x, y), (z, w)) = (parts(with[0]), parts(*k));
                    a = x.iter().rev().zip(z.iter().rev()).take(a).take_while(|(a, b)| a == b).count();
                    b = crate::runs::lcp(&y[..b.min(y.len())], w);
                }
                let sign = |c: &u8| crate::rules::plain(*c);
                let whole = &firsts[g[with.first().copied().unwrap_or(0)]];
                let at = with.first().map_or(0, |k| place[*k][i]);
                if enough {
                    a = whole[at - a..at].iter().position(sign).map_or(0, |i| a - i - 1);
                    b = whole[at + text.len()..][..b].iter().rposition(sign).map_or(0, |i| i + 1);
                }
                for (a, b) in [(0, 0), (a, b)].into_iter().take(if !enough { 0 } else if a + b > 0 { 2 } else { 1 }) {
                    let text = &whole[at - a..at + text.len() + b];
                    if text.len() < 64 { continue }
                    let mut of: Vec<(usize, Vec<u64>, usize)> = runs.iter().map(|r| (r.layout.rows.len(), vec![0; r.layout.rows.len().div_ceil(64)], r.layout.main)).collect();
                    for &k in &with {
                        if a + b == 0 { has[k] += text.len() }
                        let (r, end) = (g[k], place[k][i] - a + text.len());
                        for x in 0..of[r].0 { if runs[r].layout.starts(x, runs[r].tails, &firsts[r][..end]) { of[r].1[x >> 6] |= 1 << (x & 63) } }
                    }
                    // The other trees of every run: a row that starts one, with the block after a plain sign.
                    let find = std::str::from_utf8(text).expect("cut after an ASCII sign");
                    let more = par(runs.len(), THREADS, |r| {
                        let (l, mut b) = (&runs[r].layout, of[r].1.clone());
                        for (_, t) in others[r].iter().filter(|x| x.1.len() >= text.len()) {
                            let Some(at) = t.match_indices(find).map(|x| x.0).find(|a| *a == 0 || crate::rules::plain(t.as_bytes()[a - 1])) else { continue };
                            for x in 0..l.rows.len() { if l.starts(x, runs[r].tails, &t.as_bytes()[..at + text.len()]) { b[x >> 6] |= 1 << (x & 63) } }
                        }
                        b
                    });
                    of.iter_mut().zip(more).for_each(|(o, b)| o.1 = b);
                    let text = String::from_utf8(text.to_vec()).expect("cut after an ASCII sign");
                    match out.iter_mut().find(|o: &&mut (String, Vec<(usize, Vec<u64>, usize)>)| o.0 == text) {
                        Some(o) => o.1.iter_mut().zip(&of).for_each(|(a, b)| a.1.iter_mut().zip(&b.1).for_each(|(a, b)| *a |= b)),
                        None => out.push((text, of)),
                    }
                }
                i = j;
            }
            let all = has.iter().copied().max().unwrap_or(0);
            next = (0..g.len()).find(|k| has[*k] * 2 < all).map(|k| g[k]);
        }
    }
    out
}

pub struct Made { pub runs: usize, pub rows: usize, pub new_text: u64, pub parts: serde_json::Value, pub bytes: u64 }

/// Writes the runs `ids` (in this order) as the pack `id`, generation `generation`.
pub fn write(path: &str, dir: &str, runs: &Runs, ids: &[usize], id: u64, generation: u32, shape: Shape) -> Res<Made> {
    let bin = File::open(format!("{dir}/runs.bin"))?;
    let rows: Vec<u32> = ids.iter().map(|r| runs.runs[*r].lines.len() as u32).collect();
    within(rows.iter().map(|r| *r as usize).sum(), MAX_PACK_ROWS, "rows")?;
    // 1. The frames: whole runs, until there is enough new text or the next run does not fit.
    let (mut frames, mut from): (Vec<Plain>, usize) = (vec![], 0);
    while from < ids.len() {
        let (mut head, mut tails, mut outs, mut special, mut to) = (vec![], vec![], vec![], 0, from);
        while to < ids.len() && (to == from || (tails.len() + outs.len() < shape.frame && to - from < MAX_FRAME_RUNS)) {
            let r = &runs.runs[ids[to]];
            let mut b = vec![0; (r.head + r.tails + r.outs) as usize];
            if to > from && 16 + head.len() + tails.len() + outs.len() + b.len() > MAX_FRAME { break }
            bin.read_exact_at(&mut b, r.at)?;
            head.extend(&b[..r.head as usize]);
            tails.extend(&b[r.head as usize..][..r.tails as usize]);
            outs.extend(&b[(r.head + r.tails) as usize..]);
            special |= r.special;
            to += 1;
        }
        let mut bytes = vec![special];
        vput(&mut bytes, head.len() as u64);
        vput(&mut bytes, tails.len() as u64);
        for p in [&head, &tails, &outs] { bytes.extend::<&Vec<u8>>(p) }
        within(bytes.len(), MAX_FRAME, "bytes in a frame")?;
        within(rows[from..to].iter().copied().max().unwrap_or(0) as usize, MAX_RUN_ROWS, "rows in a run")?;
        frames.push(Plain { bytes, runs: from..to });
        from = to;
    }
    let n = frames.len();
    let new_text: u64 = ids.iter().map(|r| runs.runs[*r].new_bytes()).sum();
    // 2. The start text: pieces of frames spread over the pack.
    let size = shape.start_text.min(new_text as usize / 16).min(MAX_START);
    let parts = (size / 32768).clamp(1, n);
    let mut start = vec![];
    // From another place each time: the starts of the runs are all alike.
    for k in 0..parts { let b = &frames[k * n / parts].bytes; let each = b.len().min(size / parts); let from = (b.len() - each) * (k * 7 % 16) / 15; start.extend(&b[from..from + each]) }
    if start.starts_with(&TRAINED) { return bad("the start text of a pack would begin as a dictionary of zstd") } // it begins with the mask of a frame
    // 3. The frames, packed.
    let prepared = zstd::dict::EncoderDictionary::copy(&start, LEVEL);
    let packed: Vec<Vec<u8>> = par(n, THREADS, |i| zstd::bulk::Compressor::with_prepared_dictionary(&prepared).unwrap().compress(&frames[i].bytes).unwrap());
    // 4. List 1.
    let per: Vec<Entries<Box<str>>> = par(n, THREADS, |i| {
        let mut room = Default::default();
        entries(&frames[i], &rows, true, |_, _| None, |text, _, add| { each_word::<()>(text, &mut room, |_, w| { add(&std::str::from_utf8(w).unwrap().into()); Ok(()) }).unwrap() })
    });
    let main: Vec<u32> = per.iter().flat_map(|e| e.main.iter().copied()).collect();
    let (pages, commons, words) = list(&per, &shape, true, |last, w, out| {
        let same = last.map_or(0, |l| l.bytes().zip(w.bytes()).take_while(|(a, b)| a == b).count());
        vput(out, same as u64);
        vput(out, (w.len() - same) as u64);
        out.extend(&w.as_bytes()[same..]);
    });
    let (mut word_table, mut word_names, mut word_rows) = (vec![], vec![], vec![]);
    within(per.iter().flat_map(|e| &e.keys).map(|w| w.len()).max().unwrap_or(0), MAX_WORD, "bytes in a word")?;
    table(&pages, &mut word_table, &mut word_names, &mut word_rows)?;
    let entries_1 = per.iter().map(|e| e.list.len()).sum::<usize>();
    let common: HashMap<&str, u32> = commons.iter().enumerate().map(|(i, w)| (&**w, i as u32)).collect();
    let mut known: Vec<Known> = if shape.rows { per.into_iter().map(|e| Known::of(e, |w| common.get(&**w).copied())).collect() } else { vec![] };
    // 5. Lists 2, 3, ..: exact keys.
    let (mut levels, mut json_of): (Vec<Level>, Vec<serde_json::Value>) = Default::default();
    let (mut key_table, mut key_names, mut key_rows) = (vec![], vec![], vec![]);
    let mut most = usize::MAX;
    for nth in 2..=shape.depth {
        let per: Vec<Entries<(u32, u32)>> = par(n, THREADS, |i| {
            let mut room = Default::default();
            entries(&frames[i], &rows, shape.rows, |k, run| Some(known[i].both(k, run, rows[run as usize])), |text, last, add| grams(text, &mut room, last, |w| common.get(w).copied(), &levels, |k| add(&k)))
        });
        let (pages, keys, all) = list(&per, &shape, false, |last, k, out| {
            let l = last.copied().unwrap_or((0, 0));
            vput(out, (k.0 - l.0) as u64);
            vput(out, if k.0 == l.0 { k.1 - l.1 } else { k.1 } as u64);
        });
        // A word after the letters `\\n` stands there twice, with and without the `n`. In a text of such words alone each
        // list has twice the keys of the one before. So a list with more keys than list 2 is left out, and all later ones.
        if nth == 2 { most = all } else if all > most { break }
        let bytes = table(&pages, &mut key_table, &mut key_names, &mut key_rows)?;
        json_of.push(json!({"keys": all, "common": keys.len(), "runs": per.iter().map(|e| e.list.len()).sum::<usize>(), "names": bytes[0], "lists": bytes[1]}));
        let nums: HashMap<(u32, u32), u32> = keys.iter().enumerate().map(|(i, k)| (*k, i as u32)).collect();
        if shape.rows { known = per.into_iter().map(|e| Known::of(e, |k| nums.get(k).copied())).collect() }
        levels.push(Level { keys, nums });
    }
    within(levels.len(), MAX_LISTS, "lists")?;
    let mut head = vec![];
    vput(&mut head, levels.len() as u64);
    vput(&mut head, shape.rows as u64);
    key_table.splice(..0, head);
    // 6. The directory: the frames, then the runs.
    let mut d = vec![];
    let mut time = 0i64;
    for (f, c) in frames.iter().zip(&packed) {
        // A run whose rows are all purged has no time (`first` is after `last`).
        let of: Vec<_> = f.runs.clone().map(|r| &runs.runs[ids[r]]).collect();
        let (lo, hi) = of.iter().filter(|r| r.first <= r.last).map(|r| (r.first, r.last)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or((time, time));
        for x in [c.len() as u64, f.bytes.len() as u64, of.len() as u64, zig(lo.wrapping_sub(time)), hi.wrapping_sub(lo) as u64] { vput(&mut d, x) }
        time = lo;
        d.extend(crc32fast::hash(c).to_le_bytes());
    }
    for (r, m) in rows.iter().zip(&main) { vput(&mut d, *r as u64); vput(&mut d, *m as u64) }
    // 7. The popular blocks: the text, then its rows as one list. A block that has no room is left out: the answers are
    // right without it, and a pack must not fail for it.
    let (mut b, mut blocks) = (vec![], vec![]);
    for (text, of) in &popular(&frames, &rows) {
        let mut one = vec![];
        vput(&mut one, text.len() as u64);
        one.extend(text.as_bytes());
        let (mut s, mut runs, mut next): ([Vec<u8>; 3], u64, usize) = (Default::default(), 0, 0);
        for (r, (n, bits, main)) in of.iter().enumerate().filter(|x| x.1.1.iter().any(|w| *w != 0)) {
            vput(&mut s[0], (r - next) as u64);
            (next, runs) = (r + 1, runs + 1);
            let [_, x, y] = &mut s;
            code(&(0..*n).map(|i| bits[i >> 6] >> (i & 63) & 1 != 0).collect::<Vec<_>>(), *main, x, y);
        }
        for x in [runs as usize, s[0].len(), s[1].len(), s[2].len()] { vput(&mut one, x as u64) }
        s.iter().for_each(|x| one.extend(x));
        if blocks.len() == MAX_BLOCKS || BLOCKS_HEAD + b.len() + one.len() > shape.blocks { continue }
        b.extend(one);
        blocks.push(text.len());
    }
    let mut head = vec![];
    vput(&mut head, blocks.len() as u64);
    b.splice(..0, head);
    // 8. The file: written, flushed to the drive, closed.
    let mut foot = Footer { format: FORMAT, schema: magpiedb::internals::SCHEMA_VERSION, tokenizer: TOKENIZER, start_in: START_HERE, id, generation, rows: rows.iter().sum(), runs: ids.len() as u32, frames: n as u32, parts: vec![] };
    let mut out = BufWriter::new(File::create(path)?);
    let mut at = 0u64;
    let mut put = |kind: u16, flags: u16, bytes: &mut dyn Iterator<Item = &[u8]>, plain: usize| -> Res<usize> {
        let (mut crc, mut len) = (crc32fast::Hasher::new(), 0);
        for b in bytes { crc.update(b); out.write_all(b)?; len += b.len() }
        foot.parts.push(Piece { kind, flags, crc: crc.finalize(), at, len: len as u64, plain: plain as u64 });
        at += len as u64;
        Ok(len)
    };
    let one = |b: &[u8], most: usize| -> Res<(Vec<u8>, usize)> { within(b.len(), most, "bytes in a table")?; Ok((zip(b), b.len())) };
    let text = put(FRAMES, 0, &mut packed.iter().map(|p| &p[..]), 0)?;
    put(WORD_NAMES, 0, &mut [&word_names[..]].into_iter(), 0)?;
    put(WORD_ROWS, 0, &mut [&word_rows[..]].into_iter(), 0)?;
    let mut tables = 0;
    if shape.depth > 1 {
        put(KEY_NAMES, SKIP, &mut [&key_names[..]].into_iter(), 0)?;
        put(KEY_ROWS, SKIP, &mut [&key_rows[..]].into_iter(), 0)?;
        let (z, n) = one(&key_table, MAX_TABLE)?;
        tables += put(KEY_PAGES, SKIP, &mut [&z[..]].into_iter(), n)?;
    }
    if !blocks.is_empty() { let (z, n) = one(&b, MAX_TABLE)?; tables += put(BLOCKS, SKIP, &mut [&z[..]].into_iter(), n)?; }
    let (z, m) = one(&start, MAX_START)?;
    let start_text = put(START, 0, &mut [&z[..]].into_iter(), m)?;
    for (kind, b) in [(WORD_PAGES, &word_table), (DIRECTORY, &d)] { let (z, n) = one(b, MAX_TABLE)?; tables += put(kind, 0, &mut [&z[..]].into_iter(), n)?; }
    let foot = foot.bytes();
    out.write_all(&foot)?;
    out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    let parts = json!({"frames": n, "text": text, "start_text": start_text, "directory": tables + foot.len(), "largest_frame": frames.iter().map(|f| f.bytes.len()).max(),
        "words": words, "word_rows": entries_1, "word_names": word_names.len(), "word_lists": word_rows.len(),
        "common_words": commons.len(), "levels": json_of, "popular_blocks": blocks});
    Ok(Made { runs: ids.len(), rows: rows.iter().sum::<u32>() as usize, new_text, parts, bytes: std::fs::metadata(path)?.len() })
}
