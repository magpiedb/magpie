//! Small made-up stores, packed and live, asked the same questions. The cases of the review are made often: a child that
//! shares only a part, words too long to index, escapes, scripts without spaces, copies with one id, ties, runs over
//! packs and live rows, segments in any order, histories kept as JSON lists, deleted runs, spans written again, a trace
//! cut into several runs, times of real clocks, and questions with a second condition.
use crate::ask::{Same, compare, rebuild};
use crate::questions::Question;
use crate::util::*;
use crate::write::{SHAPE, Shape};
use magpiedb::{DeleteTraces, Filter, Options, Span, Store, Text, TraceFilter};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;

#[derive(Clone)]
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 { // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize { (self.next() % n.max(1) as u64) as usize }
    pub fn one_in(&mut self, n: usize) -> bool { self.below(n) == 0 }
    pub fn pick<'a, T>(&mut self, l: &'a [T]) -> &'a T { &l[self.below(l.len())] }
}

pub fn vocabulary(r: &mut Rng) -> Vec<String> {
    let mut v: Vec<String> = ["the", "of", "a", "is", "to", "error", "file", "run", "test", "refund", "nrefund", "New", "null", "true", "tab", "b", "n", "t", "u00e9t", "x1", "0", "404", "e", "mail", "kiss", "sky", "This",
        "straße", "STRASSE", "ẞa", "İstanbul", "istanbul", "\u{212A}elvin", "kelvin", "ΣΟΦΟΣ", "σοφος", "σοφοσ", "é", "e\u{301}t", "été", "naïve", "हिन्दी", "Ünal", "日本語", "日", "本日は", "東京都", "カタカナ",
        "ภาษาไทย", "ภาษา", "ไทย", "ก", "한국어", "한국", "국어를", "어", "ភាសា\u{200B}ខ្មែរ", "ភាសាខ្មែរ", "ខ្មែរ", "🙂", "👨\u{200D}👩", "1️⃣", "\u{200B}", "\u{A0}", "—"].iter().map(|s| s.to_string()).collect();
    for n in [254, 255, 256, 257, 300] { v.push(["ab", "q", "Zz9"][n % 3].chars().cycle().take(n).collect()) }
    v.push("é".repeat(127));
    v.push("é".repeat(128));
    v.push(format!("s{}", "ß".repeat(127)));
    // Letters whose small form has more bytes: the longest words of list 1, 382 bytes, and one that is too long.
    for s in ["\u{23A}".repeat(127), "\u{23E}".repeat(127) + "a", "\u{23A}".repeat(127) + "A", "\u{23A}".repeat(128)] { v.push(s) }
    for i in 0..r.below(60) { v.push(format!("w{}", i * i)) }
    v
}
pub const BETWEEN: [&str; 25] = [" ", " ", " ", " ", " ", " ", " ", ", ", ". ", "\n", "\t", "", "-", "_", ".", "\\n", "\\\\n", "\\", "\\t", "\\u00e9", "\\\"", "\",\"", ": ", "/", "\\\\\\n"];
pub fn text(r: &mut Rng, v: &[String], words: usize, common: usize) -> String {
    let mut s = String::new();
    for _ in 0..words {
        s += if r.below(3) < 2 { &v[r.below(common)] } else { r.pick(v) };
        s += if r.below(4) < 3 { " " } else { r.pick(&BETWEEN) };
    }
    s
}
fn at_char(s: &str, mut i: usize) -> usize { while !s.is_char_boundary(i) { i -= 1 } i }

/// A run: chats that grow, chats as JSON lists, chats that lose their middle, and rows with nothing in common.
fn run(r: &mut Rng, v: &[String], trace: usize, start: i64, step: i64, common: usize, prompt: &str) -> Vec<Span> {
    let n = 1 + if r.one_in(8) { r.below(90) } else { r.below(14) };
    let kind = r.below(4);
    let (mut out, mut inputs): (Vec<Span>, Vec<String>) = (vec![], vec![]);
    let mut messages: Vec<String> = vec![];
    let long = 1 + r.below(30);
    let user = r.below(4);
    for i in 0..n {
        let new = { let n = r.below(long); text(r, v, n, common) };
        let input = match (kind, inputs.is_empty()) {
            _ if r.one_in(9) => new,
            // The shared start right after a letter: its first word is another word here.
            _ if r.one_in(12) => format!("z{prompt}{new}"),
            (0, false) => { let from = r.pick(&inputs[inputs.len().saturating_sub(12)..]).clone(); from + &new }
            (1, false) => { let from = r.pick(&inputs[inputs.len().saturating_sub(3)..]); let k = at_char(from, r.below(from.len() + 1)); from[..k].to_string() + &new }
            (2, _) => { messages.push(serde_json::to_string(&new).unwrap()); if r.one_in(10) { messages.remove(0); } format!("[{}]", messages.join(",")) }
            (3, _) if r.one_in(2) => new,
            _ => { let n = r.below(9); prompt.replace("VARIABLE", &text(r, v, n, common)) + &new } // the start that many runs share
        };
        inputs.push(input.clone());
        // Few times, so there are many ties; the same span ids in many runs.
        let mut s = Span::new(format!("t{trace:03}"), format!("s{}", if r.one_in(6) { r.below(5) } else { i }), ["generation", "tool", "agent"][r.below(3)], start + step * r.below(4) as i64);
        s.name = ["x", "y", "z"][r.below(3)].into();
        s.parent_span_id = (i > 0 && !r.one_in(5)).then(|| "s0".into());
        s.input = input;
        s.output = if r.one_in(3) { String::new() } else { let n = r.below(12); text(r, v, n, common) };
        s.input_tokens = r.below(3) as u64;
        s.user_id = (!r.one_in(4)).then(|| format!("u{}", if r.one_in(5) { r.below(4) } else { user }));
        s.session_id = r.one_in(2).then(|| format!("c{}", trace % 3));
        s.model = r.one_in(2).then(|| ["m1", "m2"][r.below(2)].into());
        s.environment = r.one_in(3).then(|| "test".into());
        if r.one_in(3) { s.tags = vec!["a".into(), ["b", "c"][r.below(2)].into()] }
        s.error = r.one_in(5).then(|| "the error of refund".into());
        if r.one_in(5) { // a copy with the id: the same, another cost, or another text
            let mut c = s.clone();
            match r.below(3) { 0 => {} 1 => c.input_tokens += 7, _ => { c.output += " late"; c.output_tokens = 5 } }
            out.push(c);
        }
        out.push(s);
    }
    out
}

/// A text made from the texts of `spans`, or from the words: most have a hit, some have none.
fn ask_for(r: &mut Rng, v: &[String], spans: &[Span], prompt: &str) -> Text {
    let part = |r: &mut Rng, chars: usize| -> String {
        let s = r.pick(spans);
        let t = if r.below(3) == 0 { &s.output } else { &s.input };
        let all: Vec<char> = t.chars().collect();
        let a = r.below(all.len() + 1);
        all[a..(a + 1 + r.below(chars)).min(all.len())].iter().collect()
    };
    match r.below(14) {
        0 => Text::Words(r.pick(v).clone()),
        1 => Text::Words({ let n = 2 + r.below(3); (0..n).map(|_| r.pick(v).clone()).collect::<Vec<_>>().join(" ") }),
        2 => Text::Words(part(r, 40)),
        3 => Text::Phrase(r.pick(v).clone()),
        4 => Text::Phrase({ let n = 2 + r.below(2); let c = 6; (0..n).map(|_| v[r.below(c)].clone()).collect::<Vec<_>>().join(" ") }),
        5 => Text::Phrase(part(r, 15)),
        6 | 7 => Text::Phrase(part(r, 60)),
        8 => Text::Phrase(part(r, 600)),
        9 | 10 => Text::Prefix(part(r, 14)),
        11 => Text::Contains(part(r, 4)),
        12 if !prompt.is_empty() => Text::Phrase(prompt.chars().take(1 + r.below(200)).collect()), // the start of the shared start
        _ => Text::Contains(part(r, 25)),
    }
}
/// A time range: around one span, around all, before all, or two times of spans, with and without the borders.
fn range(r: &mut Rng, spans: &[Span]) -> (Option<i64>, Option<i64>) {
    let (a, b) = (r.pick(spans).started_at, r.pick(spans).started_at);
    let (a, b) = (a.min(b), a.max(b));
    let near = |r: &mut Rng, t: i64| t.saturating_add(r.below(3) as i64 - 1);
    match r.below(6) {
        0 => (Some(near(r, a)), None),
        1 => (None, Some(near(r, b))),
        2 => (Some(a), Some(a.saturating_add(1))),
        3 => (Some(i64::MIN), Some(i64::MAX)),
        4 => (Some(b.saturating_add(1)), Some(b.saturating_add(2))),
        _ => (Some(near(r, a)), Some(near(r, b))),
    }
}
/// Conditions on the facts, most of them met by `s`.
fn facts(r: &mut Rng, s: &Span, spans: &[Span], deep: usize) -> Filter {
    let mut f = Filter::default();
    for _ in 0..1 + r.one_in(3) as usize {
        let s = if r.one_in(5) { r.pick(spans) } else { s };
        match r.below(if deep > 0 { 15 } else { 12 }) {
            0..=2 => (f.from, f.to) = range(r, spans),
            3 => f.user_id = s.user_id.clone(),
            4 => f.trace_id = Some(s.trace_id.clone()),
            5 => f.kind = Some(s.kind.clone()),
            6 => f.name = Some(s.name.clone()),
            7 => f.has_error = Some(s.error.is_some()),
            8 => f.session_id = s.session_id.clone(),
            9 => f.model = s.model.clone(),
            10 => f.tag = s.tags.first().cloned(),
            11 => if r.one_in(2) { f.root_only = true } else { f.environment = Some("test".into()) },
            12 => f.not = Some(Box::new(facts(r, r.clone().pick(spans), spans, deep - 1))),
            13 => f.or = Some((0..1 + r.below(3)).map(|_| facts(r, s, spans, deep - 1)).collect()),
            _ => f.and.push(facts(r, s, spans, deep - 1)),
        }
    }
    f
}
fn question(r: &mut Rng, v: &[String], spans: &[Span], prompt: &str, id: usize) -> Question {
    let s = r.pick(spans).clone();
    let one = std::slice::from_ref(&s);
    let mut f = Filter { text: Some(ask_for(r, v, one, prompt)), ..Default::default() };
    if r.one_in(3) { let t = ask_for(r, v, one, prompt); f.and.push(Filter { text: Some(t), ..Default::default() }) }
    if r.one_in(6) { // what the viewer sends for words that are typed: the last one is the start of a word
        let w: Vec<String> = s.input.split_whitespace().take(40).map(str::to_string).collect();
        if w.len() > 2 {
            let (a, last) = (w[r.below(w.len())].clone(), w[r.below(w.len())].chars().take(3).collect());
            f = Filter { and: vec![Filter { text: Some(Text::Words(a)), ..Default::default() }, Filter { text: Some(Text::Prefix(last)), ..Default::default() }], ..Default::default() };
        }
    }
    let any_span = f.clone();
    if r.one_in(2) { return Question { id, family: "made up".into(), filter: f.clone(), traces: TraceFilter::default(), any_span: f } }
    let c = facts(r, &s, spans, 2);
    // The conditions next to the text, or a level of their own.
    if r.one_in(2) && c.and.is_empty() { f = Filter { text: f.text, and: f.and, ..c } } else { f.and.push(c) }
    let mut t = TraceFilter::default();
    if r.one_in(2) {
        match r.below(6) {
            0..=1 => (t.from, t.to) = range(r, spans),
            2 => t.user_id = s.user_id.clone(),
            3 => t.trace_id = Some(s.trace_id.clone()),
            4 => t.has_error = Some(r.one_in(2)),
            _ => { t.name = Some(s.name.clone()); t.session_id = s.session_id.clone() }
        }
    }
    let any_span = if r.one_in(3) { any_span } else { f.clone() };
    Question { id, family: "made up".into(), filter: f, traces: t, any_span }
}

/// JSON with no empty field.
fn short(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value::*;
    match v {
        Object(m) => Object(m.into_iter().map(|(k, v)| (k, short(v))).filter(|(_, v)| !matches!(v, Null | Bool(false)) && *v != serde_json::json!([]) && *v != serde_json::json!({})).collect()),
        Array(l) => Array(l.into_iter().map(short).collect()),
        v => v,
    }
}
type Sums = BTreeMap<&'static str, u64>;
fn one(seed: u64, dir: &str) -> Res<Sums> {
    let r = &mut Rng(seed);
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    let v = vocabulary(r);
    let common = 1 + r.below(12);
    let (mut spans, mut epochs) = (vec![], vec![]);
    // Now and then every word of it follows the letters `\\n`, so it stands there twice.
    let prompt: String = if r.one_in(4) { String::new() } else if r.one_in(5) { (0..30 + r.below(120)).map(|_| r.pick(&v).clone() + "\\n").collect() } else { (0..1 + r.below(4)).map(|_| { let n = 10 + r.below(90); text(r, &v, n, common.max(8)) + ["\n", "\nVARIABLE\n", " VARIABLE "][r.below(3)] }).collect() };
    let traces = 2 + r.below(28);
    // The clock: small numbers, over 0, ms and ns since 1970, before 1970, and the ends of what a time can be.
    let (base, step) = *r.pick(&[(0i64, 1i64), (-3002, 1), (1_767_000_000_000, 1), (1_767_000_000_000_000_000, 1_000_000), (-1_767_000_000_000, 1000), (i64::MIN / 2, i64::MAX / 6_000)]);
    for t in 0..traces {
        let start = base + step * (1_000 * (r.below(6) as i64) + r.below(3) as i64);
        let epoch = r.below(2) as u8;
        for s in run(r, &v, t, start, step, common, &prompt) {
            // A late span: packed with the other rows of its epoch, or live.
            epochs.push(if r.one_in(14) { [1 - epoch, 9][r.below(2)] } else { epoch });
            spans.push(s);
        }
    }
    // Traces at a limit of the format: a row larger than a frame (it stays live), rows of which two are larger than a
    // frame, more rows than a run can have (both are cut into runs).
    let large = if r.one_in(20) { 1 + r.below(3) } else { 0 };
    if large > 0 {
        let (n, words) = [(1, 900_000), (4, 400_000), (9_000, 3)][large - 1];
        for i in 0..n {
            let mut s = Span::new(format!("t{traces:03}"), format!("s{i}"), "agent", base + step * (i % 5000) as i64);
            s.name = "x".into();
            s.input = (0..words).map(|k| format!("w{} ", (k * (i + 7)) % 997)).collect();
            s.output = format!("the end of {i}");
            epochs.push(0);
            spans.push(s);
        }
    }
    // The source has them in any order.
    for i in (1..spans.len()).rev() { let j = r.below(i + 1); spans.swap(i, j); epochs.swap(i, j) }
    // A cost with no total (the writer adds it). No id over 65,530 bytes: the live engine itself is wrong there
    // (src/bin/longid.rs), so it cannot judge.
    for s in spans.iter_mut() {
        if !r.one_in(4) { continue }
        (s.input_cost, s.output_cost) = [(Some(0.75), None), (None, Some(0.1)), (Some(0.1), Some(0.2)), (Some(1.0 / 3.0), None)][r.below(4)];
    }
    let source = format!("{dir}/spans.ndjson");
    let mut f = std::fs::File::create(&source)?;
    for s in &spans { serde_json::to_writer(&mut f, s)?; f.write_all(b"\n")? }
    std::fs::write(format!("{source}.epoch"), &epochs)?;
    crate::runs::prep(&source, dir, if r.one_in(2) { 1 + r.below(8000) } else { crate::runs::CUT })?;
    let runs = crate::runs::Runs::read(dir)?;
    let options = |r: &mut Rng| { let (c, t) = (r.one_in(2), 1 + r.below(4)); move |ro| Options { cluster_by_trace: c, indexing_threads: t, ..crate::stores::options(ro) } };
    let (o, ol) = (options(r), options(r));
    let live = Store::open(format!("{dir}/live"), ol(false))?;
    let size = 1 + r.below(200);
    for c in spans.chunks(size) { live.write(c.to_vec())?; if r.one_in(3) { live.commit()?; } }
    live.commit()?;
    // Deletes of whole traces, and spans that are written again: their old rows in the packs have no document, the
    // other rows of the run keep theirs.
    let gone: Vec<String> = if r.one_in(3) { vec![] } else { (0..1 + r.below(4)).map(|_| format!("t{:03}", r.below(traces))).collect() };
    let delete = |s: &Store| -> Res<()> { if !gone.is_empty() { s.delete_traces(&DeleteTraces::TraceIds(gone.clone()))?; s.commit()?; } Ok(()) };
    let (mut again, mut seen) = (vec![], HashSet::new());
    if r.one_in(2) {
        for s in spans.iter().filter(|s| !gone.contains(&s.trace_id)) {
            if !r.one_in(6) || !seen.insert((&s.trace_id, &s.span_id)) { continue }
            let mut c = s.clone();
            match r.below(3) { 0 => {} 1 => { let n = r.below(10); c.output = text(r, &v, n, common) } _ => { let n = r.below(20); c.input = text(r, &v, n, common) } }
            c.input_tokens += 100; // never equal to an old copy, so it is never taken for the document of an old row
            if r.one_in(4) { c.started_at = c.started_at.saturating_add(step) }
            again.push(c);
        }
    }
    delete(&live)?;
    crate::build::upsert(&live, &again)?;
    let shape = Shape { frame: 1 + r.below(6000), start_text: r.below(4000), page: 1 + r.below(3000), every: 1 + r.below(8), depth: 1 + r.below(9), rows: r.one_in(2), blocks: if r.one_in(3) { 2 + r.below(2000) } else { SHAPE.blocks } };
    let plan = crate::build::plan(&runs, [0, 0, 1, 3000, 30_000][r.below(5)], [0, 0, 10, 50][r.below(4)]);
    let to = format!("{dir}/p");
    std::fs::create_dir_all(&to)?;
    crate::build::facts(&to, &runs, &plan, o, &again, delete)?;
    let mut left_out = 0;
    for m in crate::build::packs(dir, &to, &runs, &plan, shape)? {
        let keys: Vec<u64> = m.parts["levels"].as_array().ok_or("no levels")?.iter().filter_map(|l| l["keys"].as_u64()).collect();
        if keys.iter().any(|n| *n > keys[0]) { return bad(format!("seed {seed}: a list is longer than list 2")) }
        left_out += (keys.len() + 1 < shape.depth) as u64;
    }
    let whole = |to: &str, runs: &crate::runs::Runs, plan: &crate::build::Plan| -> Res<(crate::search::Snap, u64)> {
        let snap = crate::search::Snap::open(to)?;
        let rows = rebuild(runs, plan, &snap)?;
        for (ids, x) in plan.packs.iter().zip(&snap.packs) { crate::ask::lists(runs, ids, &x.pack)?; x.pack.whole()? }
        if snap.packs.iter().any(|x| x.pack.foot.part(crate::format::BLOCKS).is_some_and(|b| b.plain as usize > shape.blocks)) { return bad(format!("seed {seed}: more bytes of popular blocks than they may have")) }
        Ok((snap, rows))
    };
    let (mut snap, rows) = whole(&to, &runs, &plan)?;
    // The rows with no document are purged, and all is asked again: the same answers from files with none of their text.
    let mut purged = 0;
    if r.one_in(2) {
        let new = format!("{dir}/purged");
        let (runs, plan) = crate::purge::purge(&to, &new, &runs, &plan, shape)?;
        let before = snap.dead_rows();
        let (s, n) = whole(&new, &runs, &plan)?;
        if n + before != rows || s.dead_rows() != before { return bad(format!("seed {seed}: a purge has {n} rows with a text, {before} of {rows} had no document")) }
        (snap, purged) = (s, before);
    }
    // Little room for the sets of common keys, so lookups run out of it.
    if r.one_in(3) { snap.packs.iter_mut().for_each(|x| x.pack.sets = r.below(4)) }
    let mut sum = Sums::new();
    for k in 0..if large > 0 { 40 } else { 150 } {
        let q = question(r, &v, if again.is_empty() || k % 3 > 0 { &spans } else { &again }, &prompt, k);
        let limits = [*r.pick(&[1usize, 2, 3, 7]), *r.pick(&[1usize, 5, 50])];
        let plain = q.filter == (Filter { text: q.filter.text.clone(), ..Default::default() });
        match compare(&snap, &live, &q, limits, 60) {
            Ok(Same::Answer(n, _)) => {
                *sum.entry("questions").or_default() += 1;
                *sum.entry("with_a_hit").or_default() += (n > 0) as u64;
                *sum.entry("with_a_second_condition_or_text").or_default() += !plain as u64;
                *sum.entry("of_these_with_a_hit").or_default() += (!plain && n > 0) as u64;
            }
            Ok(Same::Refused) => *sum.entry("refused_by_both").or_default() += 1,
            Ok(Same::WordLimit) => *sum.entry("over_the_word_limit_of_the_live_store").or_default() += 1,
            Err(e) => return bad(format!("seed {seed}, question {k}: {e}: {}", short(serde_json::to_value(&q)?))), // made-up text, so it can be shown
        }
    }
    let packed: Vec<&crate::runs::Run> = plan.packs.iter().flatten().map(|i| &runs.runs[*i]).collect();
    let mut keys = HashMap::new();
    for s in &spans { *keys.entry((&s.trace_id, &s.span_id, s.started_at)).or_insert(0u64) += 1 }
    let mut parts = HashMap::new();
    for p in &packed { *parts.entry((p.epoch, &p.trace)).or_insert(0u64) += 1 }
    for (k, n) in [("rows_rebuilt", rows), ("rows_purged", purged), ("stores_with_a_purge", (purged > 0) as u64), ("words_over_255_bytes", spans.iter().filter(|s| s.input.contains(&"\u{23A}".repeat(127)) || s.input.contains(&"\u{23E}".repeat(127))).count() as u64), ("traces_over_a_limit", plan.over as u64), ("traces_with_a_run_at_a_limit", (large > 1 && plan.packs.iter().flatten().filter(|i| runs.runs[**i].trace == format!("t{traces:03}")).count() > 1) as u64), ("packs", snap.packs.len() as u64), ("packs_with_lists_left_out", left_out), ("stores_with_rows_in_the_longer_lists", (shape.rows && shape.depth > 1) as u64), ("popular_blocks", snap.packs.iter().map(|p| p.pack.popular.len() as u64).sum()),
        ("dead_rows", snap.dead_rows()), ("spans_written_again", again.len() as u64), ("stores_with_spans_written_again", !again.is_empty() as u64), ("rows_that_are_copies", keys.values().filter(|n| **n > 1).sum::<u64>()),
        ("rows_with_a_tie", spans.len() as u64 - spans.iter().map(|s| s.started_at).collect::<HashSet<_>>().len() as u64), ("traces_cut_into_runs_of_one_pack", parts.values().filter(|n| **n > 1).count() as u64),
        ("traces_packed_and_live", snap.mixed.len() as u64), ("inputs_with_a_word_too_long", spans.iter().filter(|s| s.input.split(|c: char| !c.is_alphanumeric()).any(|w| w.len() >= 256)).count() as u64), ("entries_row_to_document", snap.intervals()[0] as u64)] { *sum.entry(k).or_default() += n }
    Ok(sum)
}

pub fn run_all(first: u64, n: u64) -> Res<()> {
    let base = format!("{}/synth", std::env::var("TMPDIR")?);
    let out = par(n as usize, 4, |i| {
        let dir = format!("{base}/{}", first + i as u64);
        let x = std::panic::catch_unwind(|| one(first + i as u64, &dir)).unwrap_or_else(|_| bad(format!("seed {}: a panic", first + i as u64)));
        let _ = std::fs::remove_dir_all(&dir);
        x
    });
    let (mut sum, mut failed) = (Sums::from([("stores", n)]), 0);
    for x in out { match x { Ok(x) => x.into_iter().for_each(|(k, n)| *sum.entry(k).or_default() += n), Err(e) => { failed += 1; if failed <= 5 { println!("{e}") } } } }
    sum.insert("failed", failed);
    println!("{}", serde_json::to_string(&sum)?);
    if failed > 0 { return bad(format!("{failed} of {n} stores")) }
    Ok(())
}
