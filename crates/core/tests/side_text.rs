//! A text on ONE side of a span: `inputText` and `outputText` of a span filter (ANU-162). Run it:
//!
//! `cargo test --release -p magpiedb --test side_text -- --nocapture`
//!
//! THE RULE. `inputText` holds when the INPUT of the span has every part of the text, `outputText` when the OUTPUT
//! has every part. The parts and their rules are those of `text` (words, phrase, contains, prefix). `text` itself
//! is as before: each part in the input or in the output.
//!
//! THE REFERENCE of these tests is `holds` below: it reads the spans that were written, and no index. The texts
//! are made-up ASCII words, so its words are runs of letters and digits. Every filter is a JSON value: the file
//! compiles, and fails, in a build that does not know the two fields.
//!
//! More seeds: `SIDE_TEXT_SEEDS=6..40`.
#![allow(dead_code)]

include!("pack_lists_support/base.rs");

// ---------------------------------------------------------------- the reference

/// The words of a made-up text of this file.
fn toks(t: &str) -> Vec<String> {
    t.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect()
}

/// One part in one text: its words next to each other, in their order. `before`: the first word may be the end of
/// a longer word. `after`: the last word may be the start of one.
fn part_in(text: &str, part: &str, (before, after): (bool, bool)) -> bool {
    let (d, q) = (toks(text), toks(part));
    assert!(!q.is_empty(), "a part of these tests has a word: {part:?}");
    (0..d.len()).any(|p| {
        q.iter().enumerate().all(|(i, w)| {
            d.get(p + i).is_some_and(|x| match (before && i == 0, after && i + 1 == q.len()) {
                (true, true) => x.contains(w.as_str()),
                (true, false) => x.ends_with(w.as_str()),
                (false, true) => x.starts_with(w.as_str()),
                (false, false) => x == w,
            })
        })
    })
}

/// A text condition on these texts of one span: every part in one of them.
fn text_holds(t: &Value, texts: &[&str]) -> bool {
    let (kind, raw) = t.as_object().and_then(|m| m.iter().next()).map(|(k, v)| (k.as_str(), v.as_str().unwrap())).unwrap();
    let parts: Vec<&str> = if kind == "words" { raw.split_whitespace().collect() } else { vec![raw] };
    let open = match kind {
        "contains" => (true, true),
        "prefix" => (false, true),
        _ => (false, false),
    };
    parts.iter().all(|p| texts.iter().any(|t| part_in(t, p, open)))
}

/// Does the span meet the filter? `wide`: `inputText` and `outputText` are read as `text` (what a search that
/// forgets the side says).
fn holds(f: &Value, s: &Span, wide: bool) -> bool {
    f.as_object().unwrap().iter().all(|(k, v)| match k.as_str() {
        "text" => text_holds(v, &[&s.input, &s.output]),
        "inputText" | "outputText" if wide => text_holds(v, &[&s.input, &s.output]),
        "inputText" => text_holds(v, &[&s.input]),
        "outputText" => text_holds(v, &[&s.output]),
        "errorText" => text_holds(v, &[s.error.as_deref().unwrap_or("")]),
        "kind" => v.as_str() == Some(&s.kind),
        "userId" => v.as_str() == s.user_id.as_deref(),
        "hasError" => v.as_bool() == Some(s.status == Status::Error || s.error.is_some()),
        "from" => s.started_at >= v.as_i64().unwrap(),
        "to" => s.started_at < v.as_i64().unwrap(),
        "and" => v.as_array().unwrap().iter().all(|c| holds(c, s, wide)),
        "or" => v.as_array().unwrap().iter().any(|c| holds(c, s, wide)),
        "not" => !holds(v, s, wide),
        other => panic!("the reference does not know {other}"),
    })
}

fn has_side(f: &Value) -> bool {
    match f {
        Value::Object(m) => m.iter().any(|(k, v)| k == "inputText" || k == "outputText" || has_side(v)),
        Value::Array(a) => a.iter().any(has_side),
        _ => false,
    }
}

// ---------------------------------------------------------------- the stores

/// Made-up ASCII words from a small list: a word is often in the input of one span and in the output of another.
fn ascii(rng: &mut Rng, least: usize, more: usize) -> String {
    let n = least + rng.below(more);
    let mut t = String::new();
    for _ in 0..n {
        t.push_str(&format!("kw{}", rng.below(70)));
        t.push_str(*rng.pick(&[" ", " ", " ", " ", ", ", ".\n", " - ", "  "]));
    }
    t
}

/// One run: a chat that grows. The output of a step is in the input of the next one, so a phrase of an answer is
/// on one side in one span and on the other side in the next.
fn chat(rng: &mut Rng, trace: &str, at: i64) -> Vec<Span> {
    let steps = 3 + rng.below(5);
    let mut history = ascii(rng, 30, 120);
    let user = *rng.pick(&USERS);
    let mut out = Vec::new();
    for i in 0..steps {
        let start = at + i as i64 * 1_000 + rng.below(3) as i64;
        let mut s = Span::new(trace, format!("{trace}-s{i:02}"), if i == 0 { "agent_run" } else { *rng.pick(&KINDS[..2]) }, start);
        s.ended_at = Some(start + 5);
        s.parent_span_id = (i > 0).then(|| format!("{trace}-s00"));
        s.user_id = Some(user.to_string());
        match rng.below(8) {
            0 => {} // no text
            1 => s.output = ascii(rng, 1, 30),
            2 => s.input = ascii(rng, 1, 30),
            _ => {
                s.input = history.clone();
                s.output = ascii(rng, 3, 40);
                history.push_str(&s.output);
                history.push_str(&ascii(rng, 2, 12));
            }
        }
        out.push(s);
    }
    out
}

/// A pair of stores (`Pair`) with the spans that are live in them, for the reference.
struct World {
    p: Pair,
    /// (trace, span id) -> the span as it was last written.
    live: std::collections::BTreeMap<(String, String), Span>,
}

impl World {
    fn new(tag: &str, pieces: bool) -> World {
        World { p: Pair::new(tag, pieces), live: Default::default() }
    }
    fn write(&mut self, spans: Vec<Span>) {
        for s in &spans {
            self.live.insert((s.trace_id.clone(), s.span_id.clone()), s.clone());
        }
        self.p.write(spans, true);
    }
    fn delete(&mut self, trace: &str) {
        for st in self.p.both() {
            st.delete_trace(trace).unwrap();
        }
        self.live.retain(|k, _| k.0 != trace);
    }
    /// The spans that meet the filter, by the reference: "trace/span", sorted.
    fn want(&self, f: &Value, wide: bool) -> Vec<String> {
        self.live.values().filter(|s| holds(f, s, wide)).map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect()
    }
}

/// Every span that a store gives for a filter, over pages of 7: "trace/span", sorted.
fn rows(st: &Store, f: &Value, sort: Sort) -> Vec<String> {
    let (mut cursor, mut out) = (None, Vec::new());
    loop {
        let list = st.search_query(&SearchQuery { filter: filter(f), sort, limit: 7, cursor: cursor.take(), preview_chars: None }).unwrap_or_else(|e| panic!("{f}: {e}"));
        out.extend(list.spans.into_iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)));
        match list.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    out.sort();
    out
}

fn traces(st: &Store, q: Value) -> Vec<String> {
    let q: TraceQuery = serde_json::from_value(q.clone()).unwrap_or_else(|e| panic!("{q}: {e}"));
    let mut ids = st.find_trace_ids(&q).unwrap_or_else(|e| panic!("{q:?}: {e}")).trace_ids;
    ids.sort();
    ids
}

/// Every caller of this file on one store against the reference.
fn check_one(when: &str, w: &World, st: &Store, f: &Value) {
    let want = w.want(f, false);
    assert_eq!(st.count(&filter(f)).unwrap_or_else(|e| panic!("{when}: {f}: {e}")), want.len() as u64, "{when}: the count of {f}");
    assert_eq!(testing::count_on_threads(st, &filter(f), 3).unwrap(), want.len() as u64, "{when}: the count on 3 threads of {f}");
    for sort in [Sort::Newest, Sort::Oldest] {
        assert_eq!(rows(st, f, sort), want, "{when}: the list ({sort:?}) of {f}");
    }
    // A trace with such a span, a trace with no such span, and the sum of a group.
    let with: BTreeSet<String> = want.iter().map(|r| r.split('/').next().unwrap().to_string()).collect();
    let all: BTreeSet<String> = w.live.keys().map(|k| k.0.clone()).collect();
    assert_eq!(traces(st, json!({"anySpan": [f], "limit": 100000})), with.iter().cloned().collect::<Vec<_>>(), "{when}: the traces with a span of {f}");
    assert_eq!(traces(st, json!({"filter": {"not": {"anySpan": [f]}}, "limit": 100000})), all.difference(&with).cloned().collect::<Vec<_>>(), "{when}: the traces with no span of {f}");
    let sum: u64 = st.aggregate(&filter(f), GroupBy::Field(StrField::Kind), &[Metric::ErrorCount]).unwrap().iter().map(|r| r.count).sum();
    assert_eq!(sum, want.len() as u64, "{when}: the sum by kind of {f}");
}

// ---------------------------------------------------------------- the questions

/// A text of a question from the texts that were written. `kind`: 0 one word, 1 two words apart, 2 a phrase, 3 the
/// start of a word, 4 a part inside a word, 5 a phrase whose ends are parts of words, 6 a word that no text has.
fn ask(rng: &mut Rng, pool: &[String], kind: usize) -> Value {
    let words = |rng: &mut Rng, n: usize| -> Vec<String> {
        for _ in 0..20 {
            let all = toks(rng.pick(pool));
            if all.len() >= n {
                let at = rng.below(all.len() - n + 1);
                return all[at..at + n].to_vec();
            }
        }
        vec!["kw1".to_string(); n]
    };
    match kind {
        0 => json!({"words": words(rng, 1)[0]}),
        1 => json!({"words": format!("{} {}", words(rng, 1)[0], words(rng, 1)[0])}),
        2 => {
            let n = 2 + rng.below(4);
            json!({"phrase": words(rng, n).join(" ")})
        }
        3 => {
            let n = 1 + rng.below(3);
            let mut t = words(rng, n);
            let last = t.pop().unwrap();
            t.push(last[..1 + rng.below(last.len())].to_string());
            json!({"prefix": t.join(" ")})
        }
        4 => {
            let w = &words(rng, 1)[0];
            let from = rng.below(w.len());
            json!({"contains": w[from..from + 1 + rng.below(w.len() - from)]})
        }
        5 => {
            let n = 2 + rng.below(3);
            let mut t = words(rng, n);
            let first = t.remove(0);
            t.insert(0, first[rng.below(first.len())..].to_string());
            let last = t.pop().unwrap();
            t.push(last[..1 + rng.below(last.len())].to_string());
            json!({"contains": t.join(" ")})
        }
        _ => json!({"words": format!("zzq{}", rng.below(50))}),
    }
}

/// One level of a filter: most often a text on one side, sometimes on both, with `text`, a key or a time range.
fn one_level(rng: &mut Rng, pool: &[String]) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    let mut put = |rng: &mut Rng, name: &str, kinds: usize| {
        let kind = rng.below(kinds);
        m.insert(name.into(), ask(rng, pool, kind));
    };
    match rng.below(10) {
        0 => {}
        1 | 2 | 3 => put(rng, "inputText", 7),
        4 | 5 | 6 => put(rng, "outputText", 7),
        7 => {
            put(rng, "inputText", 6);
            put(rng, "outputText", 6);
        }
        8 => {
            put(rng, "text", 6);
            let side = *rng.pick(&["inputText", "outputText"]);
            put(rng, side, 6);
        }
        _ => put(rng, "text", 7),
    }
    if rng.one_in(5) {
        m.insert("kind".into(), json!(*rng.pick(&KINDS)));
    }
    if rng.one_in(8) {
        m.insert("userId".into(), json!(*rng.pick(&USERS)));
    }
    if rng.one_in(5) {
        let a = rng.below(8) as i64 * HOUR / 2 + rng.below(4) as i64 * 1_000;
        match rng.below(3) {
            0 => m.insert("from".into(), json!(a)),
            1 => m.insert("to".into(), json!(a)),
            _ => {
                m.insert("from".into(), json!(a));
                m.insert("to".into(), json!(a + (1 + rng.below(5)) as i64 * HOUR / 2))
            }
        };
    }
    m
}

/// A filter that is a tree, to 3 levels.
fn a_tree(rng: &mut Rng, pool: &[String], depth: usize) -> Value {
    let mut m = one_level(rng, pool);
    if depth < 3 {
        if rng.one_in(5) {
            m.insert("and".into(), Value::Array((0..1 + rng.below(2)).map(|_| a_tree(rng, pool, depth + 1)).collect()));
        }
        if rng.one_in(4) {
            m.insert("or".into(), Value::Array((0..1 + rng.below(3)).map(|_| a_tree(rng, pool, depth + 1)).collect()));
        }
        if rng.one_in(3) {
            m.insert("not".into(), a_tree(rng, pool, depth + 1));
        }
    }
    Value::Object(m)
}

#[derive(Default)]
struct Seen {
    filters: u64,
    with_side: u64,
    with_rows: u64,
    /// Filters whose answer is another one when the side is forgotten.
    side_matters: u64,
    under_not: u64,
    packed: u64,
    dead_rows: u64,
}

/// `n` random filters on both stores of the pair, each against the reference.
fn check(when: &str, w: &World, rng: &mut Rng, n: usize, seen: &mut Seen) {
    let rule = testing::pack_rule(w.p.packed()).unwrap_or_else(|e| panic!("{when}: {e}"));
    (seen.packed, seen.dead_rows) = (seen.packed + rule.packed, seen.dead_rows + rule.dead_rows);
    for _ in 0..n {
        let f = a_tree(rng, &w.p.pool, 1);
        check_one(&format!("{when}, the store with packs"), w, w.p.packed(), &f);
        check_one(&format!("{when}, the control"), w, w.p.control(), &f);
        // The same count with other threads and another order of the packs.
        let (threads, order) = (1 + rng.below(8), rng.next() | 1);
        let before = testing::pack_search_order(threads, order);
        let again = w.p.packed().count(&filter(&f)).unwrap();
        testing::pack_search_order(before.0, before.1);
        let want = w.want(&f, false);
        assert_eq!(again, want.len() as u64, "{when}: the count with {threads} threads and the order {order:x} of {f}");
        seen.filters += 1;
        seen.with_side += u64::from(has_side(&f));
        seen.with_rows += u64::from(!want.is_empty());
        seen.side_matters += u64::from(want != w.want(&f, true));
        seen.under_not += u64::from(f.get("not").is_some_and(has_side));
    }
}

fn seeds_here() -> std::ops::Range<u64> {
    match std::env::var("SIDE_TEXT_SEEDS") {
        Ok(v) => {
            let (a, b) = v.split_once("..").expect("SIDE_TEXT_SEEDS=from..to");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..6,
    }
}

// ---------------------------------------------------------------- the tests

/// The property test. Random chats with pieces on and off, every text cut into pieces in half of the stores; then
/// packs of some runs, late spans of packed runs, a packed span written again with its two texts the other way
/// round (its old row is dead), a deleted run, the rest in a second pack, a reopen. After each step: random filters
/// with a text on one side, in trees of `and`, `or`, `not`, on the store with packs and on the control, each
/// against the reference.
#[test]
fn a_text_on_one_side_finds_the_spans_of_the_reference() {
    let mut seen = Seen::default();
    for seed in seeds_here() {
        let pieces = seed % 3 != 2;
        testing::CUT_ALL.set(pieces && seed % 2 == 0);
        let mut rng = Rng(0x51DE_0000 + seed);
        let mut w = World::new(&format!("side{seed}"), pieces);
        for t in 0..12 {
            let at = (t as i64 + rng.below(3) as i64) * HOUR / 2;
            let spans = chat(&mut rng, &format!("t{t:02}"), at);
            w.write(spans);
            if rng.one_in(3) {
                w.p.commit();
            }
        }
        w.p.commit();
        check(&format!("seed {seed}, no pack"), &w, &mut rng, 40, &mut seen);

        let all = w.p.live_traces();
        w.p.publish(&all[..6]);
        check(&format!("seed {seed}, one pack"), &w, &mut rng, 40, &mut seen);

        // Late spans of packed runs: live rows next to packed rows of one trace.
        for trace in &all[..2] {
            let late: Vec<Span> = chat(&mut rng, trace, 20 * HOUR).into_iter().map(|mut s| {
                s.span_id = format!("late-{}", s.span_id);
                s.parent_span_id = None;
                s
            }).collect();
            w.write(late);
        }
        // Packed spans written again with the two texts the other way round: the old row is dead, and the words
        // are on the other side now.
        let turned: Vec<Span> = w.live.values().filter(|s| all[2..5].contains(&s.trace_id) && !s.input.is_empty() && rng.one_in(2)).cloned().map(|mut s| {
            std::mem::swap(&mut s.input, &mut s.output);
            s
        }).collect();
        assert!(!turned.is_empty(), "seed {seed}: no span to turn");
        w.write(turned);
        w.delete(&all[5]);
        w.p.commit();
        check(&format!("seed {seed}, a pack with dead rows and live spans"), &w, &mut rng, 40, &mut seen);

        let rest = w.p.live_traces();
        w.p.publish(&rest);
        check(&format!("seed {seed}, two packs"), &w, &mut rng, 30, &mut seen);
        w.p.reopen();
        check(&format!("seed {seed}, after a reopen"), &w, &mut rng, 20, &mut seen);
        testing::CUT_ALL.set(false);
    }
    let Seen { filters, with_side, with_rows, side_matters, under_not, packed, dead_rows } = seen;
    println!("side_text: {filters} filters, {with_side} with a text on one side, {with_rows} with a row, {side_matters} whose answer changes when the side is forgotten, {under_not} with a side under `not`; packed documents at the checks {packed}, dead rows {dead_rows}");
    let n = seeds_here().count() as u64;
    assert!(with_side >= 100 * n && with_rows >= 60 * n && side_matters >= 30 * n && under_not >= 20 * n, "too few filters that test the side");
    assert!(packed >= 100 * n && dead_rows >= n, "too few packed documents or dead rows");
}

/// A store of five spans by hand, live and packed.
fn by_hand(tag: &str) -> World {
    let mut w = World::new(tag, true);
    let span = |id: &str, at: i64, input: &str, output: &str, error: Option<&str>| {
        let mut s = Span::new("t", id, "tool_call", at);
        (s.input, s.output, s.error) = (input.to_string(), output.to_string(), error.map(str::to_string));
        s
    };
    w.write(vec![
        span("in", 1, "the refund policy is strict", "ok", None),
        span("out", 2, "ok", "the refund policy is strict", None),
        span("split", 3, "a refund was asked", "our policy says no", None),
        span("error", 4, "", "", Some("refund policy timeout")),
        span("none", 5, "", "", None),
    ]);
    w.p.commit();
    w
}

/// The rules, on spans by hand: the side, words that are on two sides, a phrase, both sides of one span, a span
/// with no text, and `text` and `errorText` as before. First with live spans, then with all of them in a pack.
#[test]
fn the_rules_on_spans_by_hand() {
    let w = by_hand("hand");
    let ids = |st: &Store, f: Value| -> Vec<String> { rows(st, &f, Sort::Oldest).into_iter().map(|r| r.split('/').nth(1).unwrap().to_string()).collect() };
    for packed in [false, true] {
        if packed {
            w.p.publish(&["t".to_string()]);
            assert_eq!(testing::pack_rule(w.p.packed()).unwrap().packed, 5);
        }
        for st in w.p.both() {
            let is = |f: Value, want: &[&str]| {
                let mut want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
                want.sort();
                assert_eq!(ids(st, f.clone()), want, "packed: {packed}, {f}");
                check_one(&format!("packed: {packed}"), &w, st, &f);
            };
            // One word, each side.
            is(json!({"inputText": {"words": "refund"}}), &["in", "split"]);
            is(json!({"outputText": {"words": "refund"}}), &["out"]);
            is(json!({"text": {"words": "refund"}}), &["in", "out", "split"]);
            // Words: `text` takes a word from each side; a side takes them all from its own text.
            is(json!({"text": {"words": "refund policy"}}), &["in", "out", "split"]);
            is(json!({"inputText": {"words": "refund policy"}}), &["in"]);
            is(json!({"outputText": {"words": "policy refund"}}), &["out"]);
            // A phrase never goes over two sides, in `text` too.
            is(json!({"text": {"phrase": "refund policy"}}), &["in", "out"]);
            is(json!({"inputText": {"phrase": "refund policy"}}), &["in"]);
            is(json!({"outputText": {"phrase": "refund policy"}}), &["out"]);
            // The start of a word, a part of a word.
            is(json!({"inputText": {"prefix": "refund pol"}}), &["in"]);
            is(json!({"outputText": {"prefix": "pol"}}), &["out", "split"]);
            is(json!({"inputText": {"contains": "efun"}}), &["in", "split"]);
            is(json!({"outputText": {"contains": "fund pol"}}), &["out"]);
            // Both sides: on ONE span.
            is(json!({"inputText": {"words": "refund"}, "outputText": {"words": "policy"}}), &["split"]);
            is(json!({"inputText": {"words": "refund"}, "outputText": {"words": "refund"}}), &[]);
            is(json!({"or": [{"inputText": {"words": "strict"}}, {"outputText": {"words": "strict"}}]}), &["in", "out"]);
            // `not`: also the spans with no text on that side.
            is(json!({"not": {"inputText": {"words": "refund"}}}), &["error", "none", "out"]);
            is(json!({"text": {"words": "refund"}, "not": {"outputText": {"words": "refund"}}}), &["in", "split"]);
            is(json!({"not": {"or": [{"inputText": {"words": "ok"}}, {"outputText": {"words": "ok"}}]}}), &["error", "none", "split"]);
            // With a key and a time range.
            is(json!({"kind": "tool_call", "from": 2, "inputText": {"words": "refund"}}), &["split"]);
            is(json!({"kind": "agent_run", "inputText": {"words": "refund"}}), &[]);
            // The error text is no side: it is found as before, and by it alone.
            is(json!({"errorText": {"phrase": "refund policy"}}), &["error"]);
            is(json!({"errorText": {"words": "refund"}, "not": {"inputText": {"words": "refund"}}}), &["error"]);
            // A refusal has the words of `text`.
            for side in ["text", "inputText", "outputText"] {
                let e = st.count(&filter(&json!({side: {"words": "!!!"}}))).unwrap_err().to_string();
                assert_eq!(e, "invalid query: text \"!!!\" has no searchable words", "{side}");
                let long = vec!["w"; 5000].join(" ");
                let e = st.count(&filter(&json!({side: {"phrase": long}}))).unwrap_err().to_string();
                assert!(e.starts_with("invalid query: text: a phrase of 4096 positions or more cannot be searched"), "{side}: {e}");
            }
        }
    }
}

/// The JSON of a filter: the two names, `null`, the place in a list, and a filter with neither field is written
/// as every build before wrote it (the record of a delete by filter in the write log is this JSON).
#[test]
fn the_json_of_a_filter() {
    let f: Filter = serde_json::from_value(json!({"inputText": {"words": "a"}, "outputText": {"phrase": "b c"}})).unwrap();
    assert_eq!(serde_json::to_value(&f).unwrap()["inputText"], json!({"words": "a"}));
    assert_eq!(serde_json::to_value(&f).unwrap()["outputText"], json!({"phrase": "b c"}));
    assert_eq!(serde_json::from_value::<Filter>(serde_json::to_value(&f).unwrap()).unwrap(), f);
    assert_eq!(serde_json::from_value::<Filter>(json!({"inputText": null, "outputText": null})).unwrap(), Filter::default());
    for wrong in ["inputtext", "input_text", "InputText", "outputtext"] {
        assert!(serde_json::from_value::<Filter>(json!({wrong: {"words": "a"}})).is_err(), "{wrong}");
    }
    // The JSON of a filter with neither field, byte for byte as before the two fields.
    let before = r#"{"text":null,"errorText":null,"traceId":null,"kind":null,"model":null,"userId":null,"sessionId":null,"name":null,"service":null,"environment":null,"tag":null,"hasError":null,"from":null,"to":null,"rootOnly":false,"attributes":[],"and":[],"or":null,"not":null}"#;
    assert_eq!(serde_json::to_string(&Filter::default()).unwrap(), before);
    let old: Filter = serde_json::from_value(json!({"text": {"words": "x"}, "kind": "k", "not": {"errorText": {"words": "y"}}})).unwrap();
    let written = serde_json::to_string(&old).unwrap();
    assert!(!written.contains("inputText") && !written.contains("outputText"), "{written}");
    // By place: the 19 places of before are the same, and the two fields are the last ones.
    let places = json!([{"words": "t"}, null, "trace", "kind", null, null, null, null, null, null, null, null, 1, 2, false, [], [], null, null]);
    let by_place: Filter = serde_json::from_value(places.clone()).unwrap();
    assert_eq!(by_place, serde_json::from_value(json!({"text": {"words": "t"}, "traceId": "trace", "kind": "kind", "from": 1, "to": 2})).unwrap());
    let mut more = places.as_array().unwrap().clone();
    more.extend([json!({"words": "i"}), json!({"prefix": "o"})]);
    let by_place: Filter = serde_json::from_value(Value::Array(more)).unwrap();
    assert_eq!(by_place, serde_json::from_value(json!({"text": {"words": "t"}, "traceId": "trace", "kind": "kind", "from": 1, "to": 2, "inputText": {"words": "i"}, "outputText": {"prefix": "o"}})).unwrap());
}

/// The bytes of the write log of a store.
fn log_bytes(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir.join("wal")).unwrap().map(|e| e.unwrap().path()).map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap())).collect();
    out.sort();
    out
}

/// A delete by a filter with a text on one side is refused at the call, at any place in the filter: nothing goes
/// into the write log (a build that does not know the fields could not read the record), and no trace goes, also
/// after the store opens again from its log. A delete with `text` runs as before. The store keeps a real write
/// log (`Durability::Disk`), with spans that are committed and spans that are only in the log.
#[test]
fn a_delete_by_a_text_on_one_side_is_refused_before_the_log() {
    let dir = Dir::new("delete");
    let opts = Options { commit_interval: None, durability: Durability::Disk, ..Default::default() };
    let st = Store::open(dir.0.join("s"), opts.clone()).unwrap();
    let span = |trace: &str, input: &str, output: &str| {
        let mut s = Span::new(trace, "s", "tool_call", 1);
        (s.input, s.output) = (input.to_string(), output.to_string());
        s
    };
    st.write(vec![span("in", "a refund was asked", "ok")]).unwrap();
    st.commit().unwrap();
    // Not committed: only the write log has these two.
    st.write(vec![span("out", "ok", "a refund was made"), span("other", "hello", "bye")]).unwrap();
    let side = json!({"inputText": {"words": "refund"}});
    let places = [
        json!({"anySpan": [side]}),
        json!({"root": {"outputText": {"words": "refund"}}}),
        json!({"anySpan": [{"kind": "tool_call", "not": {"or": [{"kind": "x"}, {"and": [side]}]}}]}),
        json!({"not": {"or": [{"userId": "u"}, {"and": [{"anySpan": [{"kind": "x"}, {"or": [side]}]}]}]}}),
        json!({"and": [{"root": {"and": [{"not": {"outputText": {"contains": "fun"}}}]}}]}),
    ];
    let before = log_bytes(&dir.0.join("s"));
    assert!(before.iter().any(|f| !f.1.is_empty()), "the store has a write log with bytes");
    for tf in &places {
        let what = DeleteTraces::Filter(serde_json::from_value(tf.clone()).unwrap());
        let e = st.delete_traces(&what).unwrap_err();
        assert!(matches!(e, Error::InvalidQuery(_)), "{tf}: {e}");
        assert_eq!(e.to_string(), "invalid query: delete: inputText and outputText are only for reads. Check the matching traces before deleting by traceIds", "{tf}");
    }
    assert_eq!(log_bytes(&dir.0.join("s")), before, "a refused delete wrote to the log");
    // The same filter is a query: its traces can be read, and then deleted by their ids.
    st.commit().unwrap();
    assert_eq!(traces(&st, json!({"filter": places[0], "limit": 10})), ["in"]);
    // The store opens again from its log with every trace.
    st.close().unwrap();
    let st = Store::open(dir.0.join("s"), opts.clone()).unwrap();
    assert_eq!(traces(&st, json!({"limit": 10})), ["in", "other", "out"]);
    // With `text` the delete runs as before, its record has neither name, and it holds after the next open.
    let what = DeleteTraces::Filter(serde_json::from_value(json!({"anySpan": [{"text": {"words": "refund"}}]})).unwrap());
    let record = serde_json::to_string(&what).unwrap();
    assert!(!record.contains("inputText") && !record.contains("outputText"), "{record}");
    assert_eq!(st.delete_traces(&what).unwrap().traces_deleted, 2);
    st.close().unwrap();
    let st = Store::open(dir.0.join("s"), opts).unwrap();
    assert_eq!(traces(&st, json!({"limit": 10})), ["other"]);
}

/// A contract takes `words` and `phrase` on one side, and refuses `contains` and `prefix` there as in `text`.
#[test]
fn a_contract_refuses_contains_and_prefix_on_one_side() {
    let contract = |span: Value| magpiedb::read_contract(json!({"version": 1, "scope": {}, "mode": "require", "predicate": {"steps": [{"span": span}]}}).to_string().as_bytes()).unwrap();
    let w = by_hand("contract");
    for st in w.p.both() {
        for side in ["inputText", "outputText"] {
            for kind in ["contains", "prefix"] {
                let e = st.check_contract(&contract(json!({"not": {"or": [{side: {kind: "refund"}}]}}))).unwrap_err().to_string();
                assert!(e.contains(&format!("not.or[0].{side}")) && e.contains("contains and prefix are not taken in a contract"), "{side} {kind}: {e}");
            }
        }
        for (span, holds) in [(json!({"inputText": {"phrase": "refund policy"}}), true), (json!({"outputText": {"words": "asked"}}), false)] {
            let got = st.check_contract(&contract(span.clone())).unwrap();
            assert_eq!((got.passed_traces, got.failed_traces), if holds { (1, 0) } else { (0, 1) }, "{span}");
        }
    }
}

/// The work limit of a search in packs holds for a text on one side: the lists of a pack do not say the side, so
/// the text of every row that has the word is read, and a search over the limit is refused with the words of
/// `text`. A store with a limit that has room answers.
#[test]
fn the_work_limit_of_packs_holds_for_a_side() {
    let dir = Dir::new("limit");
    let mut rng = Rng(0x11A1);
    let spans: Vec<Vec<Span>> = (0..8).map(|t| chat(&mut rng, &format!("t{t}"), t * HOUR)).collect();
    let want = |f: &Value| spans.iter().flatten().filter(|s| holds(f, s, false)).count() as u64;
    let f = json!({"outputText": {"words": "kw7"}});
    assert!(want(&f) > 0);
    for (name, scan, refused) in [("small", 64u64, true), ("room", 64 << 20, false)] {
        let st = Store::open(dir.0.join(name), Options { commit_interval: None, durability: Durability::None, pack_scan_bytes: scan, ..Default::default() }).unwrap();
        for s in &spans {
            st.write(s.clone()).unwrap();
        }
        st.commit().unwrap();
        let all: Vec<String> = (0..8).map(|t| format!("t{t}")).collect();
        testing::publish_packs(&st, &all, Some(small_shape())).unwrap();
        for side in ["text", "inputText", "outputText"] {
            let f = json!({side: {"words": "kw7"}});
            match (st.count(&filter(&f)), refused && side != "text") {
                (Err(e), true) => assert!(e.to_string().starts_with("invalid query: text: this search must read") && e.to_string().contains("pack_scan_bytes"), "{side}: {e}"),
                (Ok(n), false) => assert_eq!(n, want(&f), "{name}, {side}"),
                (other, _) => panic!("{name}, {side}: {other:?}"),
            }
        }
        st.close().unwrap();
    }
}
