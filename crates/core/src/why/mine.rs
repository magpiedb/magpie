//! Makes one set of runs for each thing that a run can have (ANU-135), and tests it.
//!
//! Words and phrases are many (tens of millions in 300 MB of text) and nearly all of them are in a few runs only. So
//! first every phrase is counted in a small table that can only count too much (`Sketch`), and a phrase that is in
//! too few runs to ever pass is never looked at again. The rest is done in parts by hash: a part makes its sets,
//! tests them and lets them go, so the memory is the same however many phrases there are. Which phrases are left
//! out never depends on the labels.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;

use super::read::{fold, hash, join, spread, Chunk, Class, Found, Stop, ALT, ERROR, INPUT, OUTPUT};
use super::score::{bound, by_size, overlap, weight, Facts, Family, Strata, ALPHA};
use crate::Result;

/// The sets that take part in the search for two things together: the most even ones. No other pair is looked at.
pub(super) const POOL: usize = 2_048;
/// Of those, the room that values and steps have first.
const POOL_STEPS: usize = 512;
/// The step names that take part in the orders, the most common first: each pair of names is one question.
pub(super) const ORDER_NAMES: usize = 64;
/// A step ran this often or more.
const REPEATS: [u32; 7] = [2, 3, 5, 10, 20, 50, 100];
/// Most sets of runs with words and phrases that go on to the choice, the surest first.
pub(super) const MOST_SETS: usize = 20_000;

/// A thing that a run has.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum What {
    /// One to three words of a text. `natural`: with no raw form of an escape (`nrefund`).
    Words { field: u16, len: u8, words: [u64; 3], natural: bool },
    Value { key: u64 },
    /// The first step that failed has this name.
    Failed { key: u64 },
    /// A step with the first name started before a step with the second name.
    Order { first: u64, second: u64 },
    Repeat { name: u64, times: u32 },
    /// 0: tokens, 1: milliseconds.
    More { of: u8, than: u64 },
    Both(Box<What>, Box<What>),
}

impl What {
    /// The order in which one of several names of one set is taken: the one that says most first.
    pub(super) fn rank(&self) -> (u8, u64) {
        match self {
            What::Failed { key } => (0, *key),
            What::Value { key } => (1, *key),
            What::Words { field, len, words, natural: true } => (if *field > ERROR { 2 } else { 3 }, u64::from(*len) << 60 | gram(&words[..*len as usize]) >> 4),
            What::Order { first, second } => (4, join(*first, *second)),
            What::Repeat { name, times } => (5, join(*name, u64::from(*times))),
            What::More { of, than } => (6, join(u64::from(*of), *than)),
            What::Words { len, words, .. } => (7, gram(&words[..*len as usize])),
            What::Both(a, b) => (8, join(a.rank().1, b.rank().1)),
        }
    }

    /// Two limits of one measure: the tokens of a run, its time, or how many times one step ran.
    pub(super) fn same_measure(&self, other: &What) -> bool {
        match (self, other) {
            (What::More { of: x, .. }, What::More { of: y, .. }) => x == y,
            (What::Repeat { name: x, .. }, What::Repeat { name: y, .. }) => x == y,
            _ => false,
        }
    }
}

/// A set of runs with everything that is in exactly these runs.
pub(super) struct Set {
    pub bits: Box<[u64]>,
    pub k: usize,
    /// How many of them are in A.
    pub x: usize,
    pub score: f64,
    /// What it had to reach.
    pub bar: f64,
    pub whats: Vec<What>,
}

/// The runs, their labels, and how a set of runs is tested.
pub(super) struct Bench {
    pub n: usize,
    /// The runs of A.
    pub a: usize,
    pub in_a: Box<[u64]>,
    /// The number of steps of each run.
    pub spans: Vec<u64>,
    pub facts: Facts,
    pub ceilings: Vec<f64>,
    /// The strata that are used, with the name of each.
    pub strata: Vec<(&'static str, Strata)>,
}

impl Bench {
    pub(super) fn lanes(&self) -> usize {
        self.n.div_ceil(64)
    }

    /// The test of a set. Err: it would pass, but not inside these strata.
    pub(super) fn test(&self, bits: &[u64], k: usize, x: usize, bar: f64, scratch: &mut Vec<u32>) -> Option<std::result::Result<f64, usize>> {
        self.test_by(bits, k, x, bar, None, scratch)
    }

    /// `length`: these strata in the place of the length of the runs (`loops`).
    fn test_by(&self, bits: &[u64], k: usize, x: usize, bar: f64, length: Option<&Strata>, scratch: &mut Vec<u32>) -> Option<std::result::Result<f64, usize>> {
        let mut score = self.facts.exact(x, k, self.a, self.n);
        if score < bar {
            return None;
        }
        for (i, (what, s)) in self.strata.iter().enumerate() {
            let s = length.filter(|_| *what == "length").unwrap_or(s);
            score = score.min(s.test(bits, x, scratch));
            if score < bar {
                return Some(Err(i));
            }
        }
        Some(Ok(score))
    }
}

/// The strata for a step that runs again and again. Such a step makes its runs longer, so among runs of one length
/// every run would have it: the fact would hide itself. It is compared between runs with about as many OTHER steps.
/// Only when the runs of A have no more other steps than those of B: else A is just longer, long runs have more of
/// every step, and that is no story. None also when the runs are made of this step (more than half of the steps in
/// three of four runs): then it is the length. The exact test of all runs stays as it is, so a fact is never easier
/// to get by chance with this.
fn loops(b: &Bench, times: &HashMap<u16, u32>) -> Option<Strata> {
    let of = |r: usize| u64::from(times.get(&(r as u16)).copied().unwrap_or(0));
    let mostly = (0..b.n).filter(|&r| of(r) * 2 > b.spans[r]).count();
    if mostly * 4 >= b.n * 3 {
        return None;
    }
    let other: Vec<u64> = (0..b.n).map(|r| b.spans[r].saturating_sub(of(r))).collect();
    let mut sorted = other.clone();
    sorted.sort_unstable();
    for i in 1..20 {
        let than = sorted[(b.n - 1) * i / 20];
        let set = bits_of((0..b.n).filter(|&r| other[r] > than), b.lanes());
        if b.facts.exact(overlap(&set, &b.in_a), weight(&set), b.a, b.n) >= 5.0 {
            return None;
        }
    }
    let labels: Vec<bool> = (0..b.n).map(|r| b.in_a[r / 64] >> (r % 64) & 1 == 1).collect();
    Some(Strata::new(by_size(&other), &labels))
}

/// What the search found.
#[derive(Default)]
pub(super) struct Mined {
    pub sets: Vec<Set>,
    /// For each of `Bench::strata`: the sets that did not pass inside them.
    pub fell: Vec<u64>,
    pub asked: u64,
    /// Sets that passed and were not kept (`MOST_SETS`).
    pub left_out: u64,
    /// Out of time: some parts of the words were not looked at.
    pub stopped: bool,
    pub columns: u64,
    pub pool: Vec<Candidate>,
    /// Sets that could take part in a pair and are not in the pool.
    pub unpaired: u64,
    pub passes: u32,
}

/// A set for the search of pairs.
pub(super) struct Candidate {
    pub bits: Box<[u64]>,
    pub k: usize,
    pub what: What,
}

impl Mined {
    fn new(strata: usize) -> Mined {
        Mined { fell: vec![0; strata], ..Default::default() }
    }

    pub(super) fn add(&mut self, o: Mined) {
        self.sets.extend(o.sets);
        self.pool.extend(o.pool);
        for (a, b) in self.fell.iter_mut().zip(o.fell) {
            *a += b;
        }
        self.asked += o.asked;
        self.left_out += o.left_out;
        self.stopped |= o.stopped;
        self.columns += o.columns;
        self.unpaired += o.unpaired;
        self.passes = self.passes.max(o.passes);
    }
}

/// The hash of a phrase from the hashes of its words.
pub(super) fn gram(words: &[u64]) -> u64 {
    words[1..].iter().fold(words[0] & !ALT, |g, w| join(g, w & !ALT))
}

/// Every phrase of one to three words that starts in the first `own` words of a part: (words, hash, place, natural).
#[inline]
pub(super) fn grams(w: &[u64], own: usize, see: &mut impl FnMut(u8, u64, usize, bool)) {
    // The forms of the word at a position: the word, and its raw form when one follows.
    let after = |i: usize| i + 1 + usize::from(w.get(i + 1).is_some_and(|x| x & ALT == 1));
    let mut i = 0;
    while i < own {
        let j = after(i);
        if w[i] != 0 {
            let two = j < w.len() && w[j] != 0;
            let k = if two { after(j) } else { j };
            let three = two && k < w.len() && w[k] != 0;
            for a in &w[i..j] {
                let (g, n) = (a & !ALT, a & ALT == 0);
                see(1, g, i, n);
                if !two {
                    continue;
                }
                for b in &w[j..k] {
                    let (g, n) = (join(g, b & !ALT), n && b & ALT == 0);
                    see(2, g, i, n);
                    if !three {
                        continue;
                    }
                    for c in &w[k..after(k).min(w.len())] {
                        see(3, join(g, c & !ALT), i, n && c & ALT == 0);
                    }
                }
            }
        }
        i = j;
    }
}

/// The runs that have a part of a text in a field.
struct Place {
    chunk: u32,
    field: u16,
    from: u32,
    n: u32,
}

/// The parts of the texts, each with its runs.
pub(super) struct Places {
    buckets: Vec<(Vec<Place>, Vec<u16>)>,
    /// The hash of the name of each text field.
    names: Vec<u64>,
}

impl Places {
    /// From what the threads noted, only for runs below `n`.
    pub(super) fn new(found: &mut [Found], classes: &[Class], chunks: usize, n: usize, threads: usize) -> Result<Places> {
        const BUCKETS: usize = 32;
        let wide = (chunks / BUCKETS + 1) as u64;
        let lists: Vec<Mutex<Vec<u64>>> = found.iter_mut().map(|x| Mutex::new(std::mem::take(&mut x.places))).collect();
        let split: Vec<Vec<(usize, Vec<Vec<u64>>)>> = spread(threads, lists.len(), Vec::new, |out, i| {
            let mut parts = vec![Vec::new(); BUCKETS];
            for p in std::mem::take(&mut *lists[i].lock().unwrap()) {
                if ((p & 0xFFFF) as usize) < n {
                    parts[((p >> 32) / wide) as usize].push(p);
                }
            }
            out.push((i, parts));
            Ok(())
        })?;
        let split: Vec<Mutex<Vec<Vec<u64>>>> = split.into_iter().flatten().map(|(_, p)| Mutex::new(p)).collect();
        let mut buckets: Vec<(usize, (Vec<Place>, Vec<u16>))> = spread(threads, BUCKETS, Vec::new, |out, b| {
            let mut all: Vec<u64> = Vec::new();
            for s in &split {
                let part = std::mem::take(&mut s.lock().unwrap()[b]);
                all.extend(part);
            }
            all.sort_unstable();
            all.dedup();
            let (mut places, mut runs): (Vec<Place>, Vec<u16>) = (Vec::new(), Vec::with_capacity(all.len()));
            for same in all.chunk_by(|a, b| a >> 16 == b >> 16) {
                places.push(Place { chunk: (same[0] >> 32) as u32, field: (same[0] >> 16) as u16, from: runs.len() as u32, n: same.len() as u32 });
                runs.extend(same.iter().map(|p| *p as u16));
            }
            out.push((b, (places, runs)));
            Ok(())
        })?
        .into_iter()
        .flatten()
        .collect();
        buckets.sort_by_key(|b| b.0);
        Ok(Places { buckets: buckets.into_iter().map(|b| b.1).collect(), names: field_names(classes).iter().map(|n| hash(n.as_bytes())).collect() })
    }

    /// The fields that a text of `field` counts for: the result of a tool is an output too, and what a user wrote an
    /// input.
    fn fields(&self, classes: &[Class], field: u16) -> [Option<u16>; 2] {
        match field.checked_sub(ERROR + 1).map(|c| &classes[c as usize]) {
            Some(Class::Tool(_)) => [Some(OUTPUT), Some(field)],
            Some(Class::User) => [Some(INPUT), Some(field)],
            _ => [Some(field), None],
        }
    }
}

/// The name of each text field: the keys of the phrases depend on the names, never on the order in which the threads
/// met them.
pub(super) fn field_names(classes: &[Class]) -> Vec<String> {
    let mut v = vec!["input".to_string(), "output".into(), "error".into()];
    debug_assert!(INPUT == 0 && OUTPUT == 1 && ERROR == 2);
    v.extend(classes.iter().map(|c| match c {
        Class::Tool(t) => format!("toolResult:{t}"),
        Class::Attribute(p) => format!("attributes.{p}"),
        // One name, so one key: what a user wrote, alone in an input or as one of its messages.
        Class::User | Class::Message => BY_USER.into(),
    }));
    v
}

/// The name of the texts that a user wrote.
pub(super) const BY_USER: &str = "input by the user";

#[derive(Default)]
struct Spread64(u64);

impl Hasher for Spread64 {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, b: &[u8]) {
        self.0 = hash(b);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = fold(n, 0x9FB2_1C65_1E98_DF25);
    }
}

type Keys = hashbrown::HashMap<u64, u32, BuildHasherDefault<Spread64>>;

/// The words and phrases of all texts: their sets of runs, tested. Gives the sets with words of an input, an output
/// or an attribute, and apart from them those with words of an error.
///
/// `room`: about the bytes that the sets of one pass may take.
#[allow(clippy::too_many_arguments)]
pub(super) fn words(b: &Bench, places: &Places, classes: &[Class], chunks: &[Chunk], found: &[Found], threads: usize, room: usize, stop: &Stop) -> Result<[Mined; 2]> {
    let each = |bucket: &(Vec<Place>, Vec<u16>), see: &mut dyn FnMut(&Place, &[u64], usize)| {
        for p in &bucket.0 {
            let c = chunks[p.chunk as usize];
            see(p, &found[c.thread as usize].words[c.at as usize..(c.at + c.len) as usize], c.own as usize);
        }
    };
    // 1. The sketch: for each phrase of each field, at least the number of its runs.
    let words: usize = found.iter().map(|f| f.words.len()).sum();
    let bits = (words * 3).next_power_of_two().trailing_zeros().clamp(12, 24);
    let sketch: Vec<AtomicU32> = (0..1usize << bits).map(|_| AtomicU32::new(0)).collect();
    let slot = |key: u64| (key >> (64 - bits)) as usize;
    spread(threads, places.buckets.len(), || (), |_, i| {
        if stop.now() {
            return Ok(());
        }
        each(&places.buckets[i], &mut |p, w, own| {
            let names = places.fields(classes, p.field).map(|f| f.map(|f| places.names[f as usize]));
            grams(w, own, &mut |_, g, _, _| {
                for name in names.into_iter().flatten() {
                    sketch[slot(join(g, name))].fetch_add(p.n, Relaxed);
                }
            });
        });
        Ok(())
    })?;
    let mut out = [Mined::new(b.strata.len()), Mined::new(b.strata.len())];
    if stop.now() {
        out[0].stopped = true;
        return Ok(out);
    }
    // 2. The fewest runs that a phrase must be in: so that a phrase with all its runs in A could pass, if every
    // slot of the sketch with as many runs were a question. It looks at counts only, never at the labels.
    let mut at_least = vec![0u64; b.n + 1];
    for s in &sketch {
        at_least[(s.load(Relaxed) as usize).min(b.n)] += 1;
    }
    for k in (0..b.n).rev() {
        at_least[k] += at_least[k + 1];
    }
    let Some(least) = (1..b.n).find(|&k| at_least[k] > 0 && b.ceilings[k] >= (at_least[k] as f64 / ALPHA[1]).ln()) else {
        return Ok(out);
    };
    // 3. The sets, in parts by hash.
    let lanes = b.lanes();
    let size = (at_least[least] as usize).saturating_mul(lanes * 8 + 64);
    let parts = (size / (room / threads).max(1) + 1).max(threads).min(512);
    let results: Vec<Vec<(usize, [Part; 2])>> = spread(threads, parts, Vec::new, |done, part| {
        if stop.now() {
            return Ok(());
        }
        let mut keys = Keys::default();
        let mut sets: Vec<u64> = Vec::new();
        let mut whats: Vec<Phrase> = Vec::new();
        for bucket in &places.buckets {
            if stop.now() {
                return Ok(());
            }
            each(bucket, &mut |p, w, own| {
                let fields = places.fields(classes, p.field);
                let runs = &bucket.1[p.from as usize..(p.from + p.n) as usize];
                grams(w, own, &mut |len, g, at, natural| {
                    for field in fields.into_iter().flatten() {
                        let key = join(g, places.names[field as usize]);
                        // Other bits than those of the slot: a slot is in all parts.
                        if (((key >> 1) & 0xFFFF) * parts as u64) >> 16 != part as u64 || sketch[slot(key)].load(Relaxed) < least as u32 {
                            continue;
                        }
                        let i = *keys.entry(key).or_insert_with(|| {
                            sets.resize(sets.len() + lanes, 0);
                            whats.push(Phrase { field, len, natural: false, chunk: 0, at: 0, hash: key });
                            (whats.len() - 1) as u32
                        }) as usize;
                        if whats[i].chunk == 0 || natural && !whats[i].natural {
                            (whats[i].natural, whats[i].chunk, whats[i].at) = (natural, p.chunk + 1, at as u32);
                        }
                        let set = &mut sets[i * lanes..(i + 1) * lanes];
                        for &r in runs {
                            set[r as usize / 64] |= 1 << (r % 64);
                        }
                    }
                });
            });
        }
        drop(keys);
        let words_at = |p: &Phrase| {
            let c = chunks[p.chunk as usize - 1];
            let w = &found[c.thread as usize].words[c.at as usize..(c.at + c.len) as usize];
            // A place can have two forms of a word: the one with this hash is taken.
            let mut words = [0; 3];
            let mut i = p.at as usize;
            let mut at = Vec::with_capacity(3);
            for _ in 0..p.len {
                let j = i + 1 + usize::from(w.get(i + 1).is_some_and(|x| x & ALT == 1));
                at.push(&w[i..j]);
                i = j;
            }
            for n in 0..1usize << p.len {
                let mut now = [0; 3];
                for (d, forms) in at.iter().enumerate() {
                    now[d] = forms[(n >> d & 1) % forms.len()] & !ALT;
                }
                if join(gram(&now[..p.len as usize]), places.names[p.field as usize]) == p.hash {
                    words = now;
                    break;
                }
            }
            words
        };
        let share = (parts, b);
        done.push((part, [false, true].map(|error| Part::new(share, &sets, &whats, least, error, &words_at))));
        Ok(())
    })?;
    let mut results: Vec<(usize, [Part; 2])> = results.into_iter().flatten().collect();
    results.sort_by_key(|r| r.0);
    let stopped = results.len() < parts;
    for (i, out) in out.iter_mut().enumerate() {
        out.stopped = stopped;
        out.passes = parts as u32;
        let mut all = Family::new(ALPHA[1 + i], b.n);
        results.iter().for_each(|r| all.add(&r.1[i].asked));
        let (bar, asked) = all.bar(&b.ceilings);
        (out.asked, out.columns) = (asked, all.total());
        for (_, parts) in &mut results {
            let p = &mut parts[i];
            for (f, sets) in out.fell.iter_mut().zip(std::mem::take(&mut p.fell)) {
                *f += sets.iter().filter(|s| **s >= bar).count() as u64;
            }
            out.sets.extend(std::mem::take(&mut p.sets).into_iter().filter(|s| s.score >= bar).map(|s| Set { bar, ..s }));
            out.pool.append(&mut p.pool);
            out.unpaired += p.unpaired;
            out.left_out += p.left_out;
        }
        out.left_out += keep_best(&mut out.sets, MOST_SETS);
    }
    Ok(out)
}

/// Keeps the surest `most` sets. Gives how many were left out.
fn keep_best(sets: &mut Vec<Set>, most: usize) -> u64 {
    sets.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| b.k.cmp(&a.k)).then_with(|| a.bits.cmp(&b.bits)));
    let out = sets.len().saturating_sub(most);
    sets.truncate(most);
    out as u64
}

/// A phrase of one part, while its set is made.
struct Phrase {
    field: u16,
    len: u8,
    natural: bool,
    /// The number of a part of a text that has it, plus 1, and the place in it.
    chunk: u32,
    at: u32,
    hash: u64,
}

/// The tested sets of one part of the phrases, against a bar that is never above the last one.
struct Part {
    asked: Family,
    sets: Vec<Set>,
    /// For each of the strata: the score without it of each set that fell there.
    fell: Vec<Vec<f64>>,
    pool: Vec<Candidate>,
    unpaired: u64,
    left_out: u64,
}

impl Part {
    /// `error`: the phrases of errors, else all others. `share`: the number of parts.
    fn new((parts, b): (usize, &Bench), sets: &[u64], whats: &[Phrase], least: usize, error: bool, words_at: &dyn Fn(&Phrase) -> [u64; 3]) -> Part {
        let lanes = b.lanes();
        let set = |i: usize| &sets[i * lanes..(i + 1) * lanes];
        let mut asked = Family::new(ALPHA[if error { 2 } else { 1 }], b.n);
        let mut mine: Vec<(u32, u32)> = Vec::new(); // (runs, index)
        for i in (0..whats.len()).filter(|i| (whats[*i].field == ERROR) == error) {
            let k = weight(set(i));
            if k >= least && k < b.n {
                asked.of[k] += 1;
                mine.push((k as u32, i as u32));
            }
        }
        let (bar, _) = asked.bar(&b.ceilings);
        let mut by: HashMap<&[u64], usize> = HashMap::new();
        let mut out = Part { asked, sets: Vec::new(), fell: vec![Vec::new(); b.strata.len()], pool: Vec::new(), unpaired: 0, left_out: 0 };
        let mut scratch = Vec::new();
        let what = |i: usize| What::Words { field: whats[i].field, len: whats[i].len, natural: whats[i].natural, words: words_at(&whats[i]) };
        const FELL: usize = usize::MAX;
        for &(k, i) in &mine {
            let (k, i) = (k as usize, i as usize);
            let bits = set(i);
            let x = overlap(bits, &b.in_a);
            if x * b.n <= k * b.a || b.facts.exact(x, k, b.a, b.n) < bar {
                continue;
            }
            match by.get(bits) {
                Some(&FELL) => {}
                Some(&s) => out.sets[s].whats.push(what(i)),
                None => {
                    let at = match b.test(bits, k, x, bar, &mut scratch) {
                        None => continue,
                        Some(Err(s)) => {
                            out.fell[s].push(b.facts.exact(x, k, b.a, b.n));
                            FELL
                        }
                        Some(Ok(score)) => {
                            out.sets.push(Set { bits: bits.into(), k, x, score, bar, whats: vec![what(i)] });
                            out.sets.len() - 1
                        }
                    };
                    by.insert(bits, at);
                }
            }
        }
        drop(by);
        // Each part keeps its share of the memory: four times what goes on when all parts are alike.
        out.left_out = keep_best(&mut out.sets, (4 * MOST_SETS / parts).max(500));
        if !error {
            let all = mine.iter().filter(|(_, i)| whats[*i as usize].natural).map(|&(k, i)| (k as usize, whats[i as usize].hash, i as usize)).collect();
            (out.pool, out.unpaired) = pool(all, b.n, (4 * POOL / parts).clamp(64, POOL), set, what);
        }
        out
    }
}

/// The most even sets, each once: those that the search for pairs looks at. Gives also how many were left out.
fn pool<'s>(mut all: Vec<(usize, u64, usize)>, n: usize, most: usize, set: impl Fn(usize) -> &'s [u64], what: impl Fn(usize) -> What) -> (Vec<Candidate>, u64) {
    all.sort_unstable_by_key(|&(k, key, _)| (n.abs_diff(2 * k), key));
    let mut seen: std::collections::HashSet<&[u64]> = Default::default();
    let (mut out, mut left) = (Vec::new(), 0);
    for (k, _, i) in all {
        if out.len() == most {
            left += 1;
        } else if seen.insert(set(i)) {
            out.push(Candidate { bits: set(i).into(), k, what: what(i) });
        }
    }
    (out, left)
}

/// Values, failed steps, orders and repeats of steps, and totals of a run.
pub(super) fn steps(b: &Bench, found: &mut [Found], cut_orders: &mut bool) -> Mined {
    let lanes = b.lanes();
    let mut all: Vec<(What, Box<[u64]>)> = Vec::new();
    // Values.
    for (failed, take) in [(false, (|f| std::mem::take(&mut f.values)) as fn(&mut Found) -> Vec<(u64, u16)>), (true, |f| std::mem::take(&mut f.failed))] {
        let mut values: Vec<(u64, u16)> = found.iter_mut().flat_map(take).filter(|v| (v.1 as usize) < b.n).collect();
        values.sort_unstable();
        values.dedup();
        for same in values.chunk_by(|a, b| a.0 == b.0).filter(|s| s.len() > 1 && s.len() < b.n) {
            let key = same[0].0;
            all.push((if failed { What::Failed { key } } else { What::Value { key } }, bits_of(same.iter().map(|v| v.1 as usize), lanes)));
        }
    }
    // Steps: for each run, each name with its first start, its last start and its number of spans.
    let mut steps: Vec<(u16, i64, u64, u64)> = found.iter_mut().flat_map(|f| std::mem::take(&mut f.steps)).filter(|s| (s.0 as usize) < b.n).collect();
    steps.sort_unstable_by_key(|s| (s.0, s.2, s.3, s.1));
    let mut names: Vec<(u16, u64, i64, i64, u32)> = Vec::new();
    for same in steps.chunk_by(|a, b| (a.0, a.2) == (b.0, b.2)) {
        let first = same.iter().map(|s| s.1).min().expect("a step");
        let last = same.iter().map(|s| s.1).max().expect("a step");
        let spans = same.chunk_by(|a, b| a.3 == b.3).count() as u32;
        names.push((same[0].0, same[0].2, first, last, spans));
    }
    let mut runs_of: HashMap<u64, usize> = HashMap::new();
    names.iter().for_each(|s| *runs_of.entry(s.1).or_default() += 1);
    let mut common: Vec<(u64, usize)> = runs_of.into_iter().filter(|(_, k)| *k > 1).collect();
    common.sort_unstable_by_key(|(name, k)| (std::cmp::Reverse(*k), *name));
    *cut_orders = common.len() > ORDER_NAMES;
    let mut repeats: HashMap<(u64, u32), Box<[u64]>> = HashMap::new();
    let mut counts: HashMap<u64, HashMap<u16, u32>> = HashMap::new();
    for s in names.iter().filter(|s| s.4 >= REPEATS[0]) {
        counts.entry(s.1).or_default().insert(s.0, s.4);
    }
    // A step that ran once in a run is in `names` too: its count matters for the other steps of that run.
    for s in names.iter().filter(|s| s.4 < REPEATS[0]) {
        if let Some(c) = counts.get_mut(&s.1) {
            c.insert(s.0, s.4);
        }
    }
    let loops: HashMap<u64, Strata> = if b.strata.iter().any(|s| s.0 == "length") { counts.iter().filter_map(|(name, c)| Some((*name, loops(b, c)?))).collect() } else { HashMap::new() };
    for s in &names {
        for times in REPEATS.into_iter().filter(|t| s.4 >= *t) {
            repeats.entry((s.1, times)).or_insert_with(|| vec![0; lanes].into()) [s.0 as usize / 64] |= 1 << (s.0 % 64);
        }
    }
    all.extend(repeats.into_iter().map(|((name, times), bits)| (What::Repeat { name, times }, bits)));
    common.truncate(ORDER_NAMES);
    let place: HashMap<u64, usize> = common.iter().enumerate().map(|(i, c)| (c.0, i)).collect();
    let m = common.len();
    let mut orders = vec![0u64; m * m * lanes];
    for run in names.chunk_by(|a, b| a.0 == b.0) {
        let r = run[0].0 as usize;
        let mine: Vec<(usize, i64, i64)> = run.iter().filter_map(|s| place.get(&s.1).map(|i| (*i, s.2, s.3))).collect();
        for &(i, first, _) in &mine {
            for &(j, _, _) in mine.iter().filter(|x| x.0 != i && first < x.2) {
                orders[(i * m + j) * lanes + r / 64] |= 1 << (r % 64);
            }
        }
    }
    for i in 0..m {
        for j in (0..m).filter(|j| *j != i) {
            all.push((What::Order { first: common[i].0, second: common[j].0 }, orders[(i * m + j) * lanes..(i * m + j + 1) * lanes].into()));
        }
    }
    // Totals of a run, against the values that cut all runs in twenty parts.
    let mut totals = vec![(0u64, i64::MAX, i64::MIN); b.n];
    for s in found.iter_mut().flat_map(|f| std::mem::take(&mut f.sums)).filter(|s| (s.0 as usize) < b.n) {
        let t = &mut totals[s.0 as usize];
        *t = (t.0.saturating_add(s.1), t.1.min(s.2), t.2.max(s.3));
    }
    for of in [0u8, 1] {
        let v: Vec<u64> = totals.iter().map(|t| if of == 0 { t.0 } else { t.2.saturating_sub(t.1).max(0) as u64 }).collect();
        let mut sorted = v.clone();
        sorted.sort_unstable();
        let mut bars: Vec<u64> = (1..20).map(|i| sorted[(b.n - 1) * i / 20]).collect();
        bars.dedup();
        for than in bars {
            all.push((What::More { of, than }, bits_of(v.iter().enumerate().filter(|(_, v)| **v > than).map(|(r, _)| r), lanes)));
        }
    }
    test_all(b, all, &loops)
}

/// Tests sets that are all made already, as one family.
fn test_all(b: &Bench, all: Vec<(What, Box<[u64]>)>, loops: &HashMap<u64, Strata>) -> Mined {
    let mut out = Mined::new(b.strata.len());
    let mut family = Family::new(ALPHA[0], b.n);
    let all: Vec<(What, Box<[u64]>, usize)> = all
        .into_iter()
        .map(|(w, bits)| {
            let k = weight(&bits);
            (w, bits, k)
        })
        .filter(|x| x.2 > 0 && x.2 < b.n)
        .collect();
    all.iter().for_each(|x| family.of[x.2] += 1);
    let (bar, asked) = family.bar(&b.ceilings);
    (out.asked, out.columns) = (asked, family.total());
    let mut by: HashMap<&[u64], usize> = HashMap::new();
    let mut scratch = Vec::new();
    for (w, bits, k) in &all {
        if let Some(&s) = by.get(&**bits) {
            out.sets[s].whats.push(w.clone());
            continue;
        }
        let x = overlap(bits, &b.in_a);
        let own = if let What::Repeat { name, .. } = w { loops.get(name) } else { None };
        match b.test_by(bits, *k, x, bar, own, &mut scratch) {
            None => {}
            Some(Err(s)) => out.fell[s] += 1,
            Some(Ok(score)) => {
                out.sets.push(Set { bits: bits.clone(), k: *k, x, score, bar, whats: vec![w.clone()] });
                by.insert(bits, out.sets.len() - 1);
            }
        }
    }
    drop(by);
    (out.pool, out.unpaired) = pool(all.iter().enumerate().filter(|(_, x)| !matches!(x.0, What::Failed { .. })).map(|(i, x)| (x.2, x.0.rank().1, i)).collect(), b.n, POOL, |i| &*all[i].1, |i| all[i].0.clone());
    out
}

/// Two things together, when neither says it alone: the pairs of the most even sets. A pair must pass like any other
/// fact, and inside the runs of each of its two things it must say more than that thing.
pub(super) fn pairs(b: &Bench, steps: Vec<Candidate>, words: Vec<Candidate>, threads: usize, stop: &Stop) -> Result<(Mined, usize)> {
    let mut out = Mined::new(b.strata.len());
    let mut pool: Vec<Candidate> = Vec::with_capacity(POOL);
    let mut seen: std::collections::HashSet<Box<[u64]>> = Default::default();
    let even = |v: &mut Vec<Candidate>| v.sort_by_key(|c| (b.n.abs_diff(2 * c.k), c.what.rank()));
    let (mut steps, mut words) = (steps, words);
    even(&mut steps);
    even(&mut words);
    let rest = steps.split_off(steps.len().min(POOL_STEPS));
    words.extend(rest);
    even(&mut words);
    for c in steps.into_iter().chain(words) {
        if pool.len() == POOL {
            out.unpaired += 1;
        } else if seen.insert(c.bits.clone()) {
            pool.push(c);
        }
    }
    drop(seen);
    let m = pool.len();
    let asked = (m * m.saturating_sub(1) / 2) as u64;
    if asked == 0 {
        return Ok((out, m));
    }
    let bar = (asked as f64 / ALPHA[3]).ln();
    let Some(least) = (1..b.n).find(|&k| b.ceilings[k] >= bar) else { return Ok((out, m)) };
    out.asked = asked;
    let x_of: Vec<usize> = pool.iter().map(|c| overlap(&c.bits, &b.in_a)).collect();
    let parts = spread(threads, m, || (Mined::new(b.strata.len()), Vec::new(), vec![0u64; b.lanes()]), |(out, scratch, both), i| {
        if stop.now() {
            out.stopped = true;
            return Ok(());
        }
        for j in 0..i {
            let (mut k, mut x) = (0usize, 0usize);
            for (((o, u), v), a) in both.iter_mut().zip(&*pool[i].bits).zip(&*pool[j].bits).zip(&*b.in_a) {
                *o = u & v;
                k += o.count_ones() as usize;
                x += (*o & a).count_ones() as usize;
            }
            if k < least || x * b.n <= k * b.a {
                continue;
            }
            // Inside the runs of each of the two, the other one says more.
            if [i, j].iter().any(|&p| bound(x, k, k as f64 * x_of[p] as f64 / pool[p].k as f64) < bar) {
                continue;
            }
            match b.test(both, k, x, bar, scratch) {
                None => {}
                Some(Err(s)) => out.fell[s] += 1,
                Some(Ok(score)) => {
                    let (p, q) = if pool[i].what.rank() <= pool[j].what.rank() { (i, j) } else { (j, i) };
                    let what = What::Both(Box::new(pool[p].what.clone()), Box::new(pool[q].what.clone()));
                    out.sets.push(Set { bits: both.as_slice().into(), k, x, score, bar, whats: vec![what] });
                }
            }
        }
        if out.sets.len() > 4 * MOST_SETS {
            out.left_out += keep_best(&mut out.sets, MOST_SETS);
        }
        Ok(())
    })?;
    parts.into_iter().for_each(|p| out.add(p.0));
    out.asked = asked;
    out.left_out += keep_best(&mut out.sets, MOST_SETS);
    Ok((out, m))
}

/// The runs of a set of rows as bits.
pub(super) fn bits_of(runs: impl IntoIterator<Item = usize>, lanes: usize) -> Box<[u64]> {
    let mut b = vec![0u64; lanes].into_boxed_slice();
    runs.into_iter().for_each(|r| b[r / 64] |= 1 << (r % 64));
    b
}

#[cfg(test)]
mod tests {
    use super::super::score::ones;
    use super::*;

    #[test]
    fn phrases_with_two_forms_of_a_word() {
        let mut a = crate::tokenizer::analyzer();
        let mut w = Vec::new();
        let t = r"see\nRefund now";
        let own = super::super::read::split(&mut a, t, t.len(), &mut w);
        assert_eq!((own, w.len()), (4, 4)); // see, refund, its raw form, now
        let h = |s: &[&str]| gram(&s.iter().map(|x| hash(x.as_bytes())).collect::<Vec<_>>());
        let mut got = Vec::new();
        grams(&w, own, &mut |len, g, _, natural| got.push((len, g, natural)));
        got.sort_unstable();
        let mut want: Vec<(u8, u64, bool)> = [
            (&["see"][..], true),
            (&["refund"], true),
            (&["nrefund"], false),
            (&["now"], true),
            (&["see", "refund"], true),
            (&["see", "nrefund"], false),
            (&["refund", "now"], true),
            (&["nrefund", "now"], false),
            (&["see", "refund", "now"], true),
            (&["see", "nrefund", "now"], false),
        ]
        .into_iter()
        .map(|(s, n)| (s.len() as u8, h(s), n))
        .collect();
        want.sort_unstable();
        assert_eq!(got, want);
    }

    #[test]
    fn the_pool_takes_the_most_even_sets_once() {
        let sets: Vec<Vec<u64>> = vec![vec![0b1], vec![0b11], vec![0b11], vec![0b1111], vec![0b101]];
        let all = sets.iter().enumerate().map(|(i, s)| (weight(s), i as u64, i)).collect();
        let (p, left) = pool(all, 4, 2, |i| &sets[i], |i| What::Value { key: i as u64 });
        assert_eq!(p.iter().map(|c| c.what.clone()).collect::<Vec<_>>(), [What::Value { key: 1 }, What::Value { key: 4 }]);
        assert_eq!(left, 2);
        assert_eq!(ones(&bits_of([3, 70], 2)).collect::<Vec<_>>(), [3, 70]);
    }
}
