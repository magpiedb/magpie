//! The one pass over the word lists (ANU-72; src/word.rs, D686 to D692, docs/plans/WORD-PIECES.md).
//!
//! THE RULE OF THESE TESTS: every answer is the answer of a set of spans that the test keeps itself (`Model`), and of
//! four ways of the two stores (one with pieces, one with none): the pass, the query of before (`testing::one_pass`),
//! the scan (`testing::scan_search`), the pass of the control.

use std::collections::{BTreeMap, BTreeSet};

use magpiedb::*;

mod folder;
#[path = "shared/invariants.rs"]
mod invariants;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-words-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn opts(pieces: bool) -> Options {
    Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// The same numbers in every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
    fn pick<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
        of[self.below(of.len())]
    }
}

const HOUR: i64 = 3_600_000;

/// The live spans, by (trace, span).
#[derive(Clone, Default)]
struct Model(BTreeMap<(String, String), Span>);

fn has_word(text: &str, word: &str) -> bool {
    text.split_whitespace().any(|w| w == word)
}

/// Words next to each other; `head`: the first may be the end of a longer word, `tail`: the last the start of one.
fn has_words(text: &str, words: &str, head: bool, tail: bool) -> bool {
    let (text, words): (Vec<&str>, Vec<&str>) = (text.split_whitespace().collect(), words.split_whitespace().collect());
    let last = words.len() - 1;
    let one = |i: usize, have: &str| match (head && i == 0, tail && i == last) {
        (false, false) => have == words[i],
        (true, false) => have.ends_with(words[i]),
        (false, true) => have.starts_with(words[i]),
        (true, true) => have.contains(words[i]),
    };
    text.windows(words.len()).any(|w| w.iter().enumerate().all(|(i, have)| one(i, have)))
}

/// Does the span match? Written from the words of the docs of `Filter` (the fields that this test uses).
fn matches(s: &Span, f: &Filter) -> bool {
    let same = |want: &Option<String>, have: Option<&str>| want.as_deref().is_none_or(|w| have == Some(w));
    let words = |t: &Text| match t {
        Text::Words(t) => t.split_whitespace().all(|w| has_word(&s.input, w) || has_word(&s.output, w)),
        Text::Phrase(t) => [&s.input, &s.output].iter().any(|text| has_words(text, t, false, false)),
        Text::Prefix(t) => [&s.input, &s.output].iter().any(|text| has_words(text, t, false, true)),
        Text::Contains(t) => [&s.input, &s.output].iter().any(|text| has_words(text, t, true, true)),
    };
    f.text.as_ref().is_none_or(words)
        && same(&f.trace_id, Some(&s.trace_id))
        && same(&f.user_id, s.user_id.as_deref())
        && same(&f.kind, Some(&s.kind))
        && f.root_only <= s.parent_span_id.is_none()
        && f.from.is_none_or(|t| s.started_at >= t)
        && f.to.is_none_or(|t| s.started_at < t)
        && f.and.iter().all(|f| matches(s, f))
        && f.or.as_ref().is_none_or(|or| or.iter().any(|f| matches(s, f)))
        && f.not.as_ref().is_none_or(|f| !matches(s, f))
}

impl Model {
    fn list(&self, f: &Filter, sort: Sort) -> Vec<(i64, String, String)> {
        let mut rows: Vec<_> = self.0.values().filter(|s| matches(s, f)).map(|s| (s.started_at, s.span_id.clone(), s.trace_id.clone())).collect();
        rows.sort();
        if sort == Sort::Newest {
            rows.sort_by_key(|r| std::cmp::Reverse(r.0)); // ties stay: span id, then trace id
        }
        rows
    }
}

/// Every page of a list.
fn pages(st: &Store, f: &Filter, sort: Sort, limit: usize) -> Vec<(i64, String, String)> {
    let mut q = SearchQuery { filter: f.clone(), sort, limit, ..Default::default() };
    let mut rows = Vec::new();
    loop {
        let page = st.search_query(&q).unwrap();
        assert!(page.spans.len() <= limit);
        let full = page.spans.len() == limit;
        rows.extend(page.spans.into_iter().map(|s| (s.started_at, s.span_id, s.trace_id)));
        assert!(page.next_cursor.is_none() || full, "a page that is not full is the last one");
        q.cursor = page.next_cursor;
        if q.cursor.is_none() {
            return rows;
        }
    }
}

/// Everything that can ask a filter, on one store in the way that it is set to.
fn check(st: &Store, model: &Model, f: &Filter, limit: usize, what: &str) -> usize {
    // Not more than some ten pages of one list.
    let limit = limit.max(model.list(f, Sort::Newest).len() / 10);
    for sort in [Sort::Newest, Sort::Oldest] {
        assert_eq!(pages(st, f, sort, limit), model.list(f, sort), "{what}: {sort:?}, pages of {limit}: {f:?}");
    }
    let want = model.list(f, Sort::Newest);
    assert_eq!(st.count(f).unwrap(), want.len() as u64, "{what}: count {f:?}");
    assert_eq!(testing::count_on_threads(st, f, 3).unwrap(), want.len() as u64, "{what}: count on threads {f:?}");
    let traces: BTreeSet<&String> = want.iter().map(|r| &r.2).collect();
    let q = TraceQuery { any_span: vec![f.clone()], limit: 1_000, ..Default::default() };
    let found = st.find_trace_ids(&q).unwrap();
    assert_eq!((found.count, found.trace_ids.iter().collect()), (traces.len() as u64, traces), "{what}: traces {f:?}");
    let mut kinds: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for s in model.0.values().filter(|s| matches(s, f)) {
        let k = kinds.entry(s.kind.clone()).or_default();
        *k = (k.0 + 1, k.1 + (s.ended_at.unwrap() - s.started_at) as u64);
    }
    let sums = st.aggregate(f, GroupBy::Field(StrField::Kind), &[Metric::DurationMs]).unwrap();
    let sums: BTreeMap<String, (u64, u64)> = sums.into_iter().map(|r| (if let GroupKey::Str(k) = r.key { k } else { panic!("{:?}", r.key) }, (r.count, r.sums[0]))).collect();
    assert_eq!(sums, kinds, "{what}: sums {f:?}");
    want.len()
}

/// The four ways: one answer.
fn same(stores: &[Store; 2], model: &Model, f: &Filter, limit: usize) -> usize {
    let n = check(&stores[0], model, f, limit, "pieces, the pass");
    check(&stores[1], model, f, limit, "no pieces, the pass");
    for (st, what) in stores.iter().zip(["pieces", "no pieces"]) {
        let before = testing::word_counts(st);
        let was = testing::one_pass(st, false);
        check(st, model, f, limit, &format!("{what}, the query of before"));
        testing::one_pass(st, was);
        assert_eq!(testing::word_counts(st), before, "the switch is off");
    }
    let was = testing::scan_search(&stores[0], true);
    let scan = SearchQuery { filter: f.clone(), limit: 1_000, ..Default::default() };
    let rows: Vec<_> = stores[0].search_query(&scan).unwrap().spans.into_iter().map(|s| (s.started_at, s.span_id, s.trace_id)).collect();
    assert_eq!(rows, model.list(f, Sort::Newest), "the scan: {f:?}");
    testing::scan_search(&stores[0], was);
    n
}

/// A text of the words of a message; `topic` words are common, some are rare.
fn message(rng: &mut Rng, who: &str, n: usize) -> String {
    let mut s = String::new();
    for i in 0..n {
        match rng.below(40) {
            0 => s.push_str(&format!("rare{} ", rng.below(60))),
            1 | 2 => s.push_str(&format!("some{} ", rng.below(8))),
            3..=8 => s.push_str(&format!("many{} ", rng.below(3))),
            _ => s.push_str(&format!("{who}w{i} ")),
        }
    }
    s
}

/// Chats (each call sends the history again) and single spans, with keys and times; `at`: the first time.
fn load(rng: &mut Rng, trace: &str, at: i64) -> Vec<Span> {
    let mut history = String::new();
    let user = [None, Some("ann"), Some("bob"), Some("cy")][rng.below(4)];
    (0..1 + rng.below(12))
        .map(|i| {
            let (a, b) = (20 + rng.below(50), 20 + rng.below(50));
            let ask = message(rng, &format!("{trace}q{i}"), a);
            let input = format!("{history}{ask}");
            let output = message(rng, &format!("{trace}a{i}"), b);
            history = format!("{input}{output}");
            let mut s = Span::new(trace, format!("s{i}"), rng.pick(&["llm", "llm", "llm", "tool"]), at + i as i64 * (rng.below(40) as i64) * 60_000);
            (s.input, s.output, s.ended_at) = (input, output, Some(s.started_at + 5));
            s.user_id = user.map(Into::into);
            s.parent_span_id = (i > 0).then(|| "s0".into());
            s
        })
        .collect()
}

fn words(rng: &mut Rng, model: &Model) -> String {
    let one = |rng: &mut Rng| match rng.below(9) {
        0 => format!("rare{}", rng.below(61)),
        1..=3 => format!("some{}", rng.below(8)),
        4 | 5 => format!("many{}", rng.below(3)),
        6 => "nowhere".to_string(),
        // A word of one message: in the span that wrote it, and in every later call that sends it again.
        _ => {
            let spans: Vec<&Span> = model.0.values().collect();
            let Some(s) = (!spans.is_empty()).then(|| spans[rng.below(spans.len())]) else { return "none".into() };
            let all: Vec<&str> = s.input.split_whitespace().chain(s.output.split_whitespace()).collect();
            all[rng.below(all.len())].to_string()
        }
    };
    (0..1 + rng.below(5) / 2).map(|_| one(rng)).collect::<Vec<_>>().join(" ")
}

/// One to three words of a span that are next to each other: a phrase, a prefix or a `contains`.
fn piece(rng: &mut Rng, model: &Model) -> Text {
    let spans: Vec<&Span> = model.0.values().collect();
    let Some(s) = (!spans.is_empty()).then(|| spans[rng.below(spans.len())]) else { return Text::phrase("none") };
    let all: Vec<&str> = [&s.input, &s.output][rng.below(2)].split_whitespace().collect();
    let (from, n) = (rng.below(all.len()), 1 + rng.below(3));
    let words = all[from..all.len().min(from + n)].join(" ");
    match rng.below(4) {
        0 | 1 => Text::phrase(words),
        2 => Text::prefix(&words[..words.len() - rng.below(2)]),
        _ => Text::contains(&words[rng.below(2)..]),
    }
}

fn filter(rng: &mut Rng, model: &Model, depth: usize) -> Filter {
    let text = match rng.below(10) {
        0 => None,
        1 | 2 => Some(piece(rng, model)),
        _ => Some(Text::words(words(rng, model))),
    };
    let mut f = Filter { text, ..Default::default() };
    if rng.below(5) == 0 {
        f.trace_id = Some(format!("t{:03}", rng.below(60)));
    }
    if rng.below(5) == 0 {
        f.user_id = Some(rng.pick(&["ann", "bob", "cy", "nobody"]).into());
    }
    if rng.below(4) == 0 {
        f.kind = Some(rng.pick(&["llm", "tool", "none"]).into());
    }
    f.root_only = rng.below(12) == 0;
    if rng.below(3) == 0 {
        let from = rng.below(20) as i64 * HOUR - HOUR;
        f.from = (rng.below(4) > 0).then_some(from);
        f.to = (rng.below(4) > 0).then_some(from + rng.below(4) as i64 * HOUR + rng.below(2) as i64 * 60_000);
    }
    if depth > 0 {
        match rng.below(6) {
            0 => f.and = vec![filter(rng, model, depth - 1), filter(rng, model, depth - 1)],
            1 | 2 => f.or = Some((0..rng.below(4)).map(|_| filter(rng, model, depth - 1)).collect()),
            3 => f.not = Some(Box::new(filter(rng, model, depth - 1))),
            _ => {}
        }
    }
    f
}

/// Joins the span segments of a closed store. Gives how many there were.
fn merge(d: &std::path::Path) -> usize {
    let _lock = internals::writer_lock(d).unwrap();
    let mut w: tantivy::IndexWriter = internals::open_index(d).unwrap().writer(50_000_000).unwrap();
    w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
    let ids = w.index().searchable_segment_ids().unwrap();
    if ids.len() > 1 {
        w.merge(&ids).wait().unwrap();
    }
    w.wait_merging_threads().unwrap();
    ids.len()
}

/// Writes, upserts that move a span to another hour with other words, deletes of traces and of hours, purges, and
/// reopens with the other option. After each commit: lists, counts, sums and traces of filters of every shape, on the
/// four ways. At the end a read-only store. (A reader of before a commit: the unit tests of src/word.rs.)
#[test]
fn the_pass_the_query_of_before_the_scan_and_a_set() {
    let mut all = [0u64; testing::WORD_COUNTS];
    let (mut found, mut asked, mut pointed, mut joined) = (0, 0, 0, 0);
    for seed in 1..=3u64 {
        let mut rng = Rng(seed * 7_919);
        let dirs = [dir(&format!("on-{seed}")), dir(&format!("off-{seed}"))];
        let mut stores = [Store::open(&dirs[0], opts(true)).unwrap(), Store::open(&dirs[1], opts(false)).unwrap()];
        let mut model = Model::default();
        let (mut next, mut on) = (0, true);
        for step in 0..12 {
            let both = |f: &dyn Fn(&Store)| stores.iter().for_each(f);
            match rng.below(if step < 4 { 1 } else { 8 }) {
                0..=3 => {
                    let mut spans = Vec::new();
                    for _ in 0..1 + rng.below(6) {
                        let at = rng.below(18) as i64 * HOUR + rng.below(60) as i64 * 60_000;
                        spans.extend(load(&mut rng, &format!("t{next:03}"), at));
                        next += 1;
                    }
                    both(&|s| assert_eq!(s.write(spans.clone()).unwrap(), spans.len()));
                    spans.into_iter().for_each(|s| drop(model.0.insert((s.trace_id.clone(), s.span_id.clone()), s)));
                }
                4 => {
                    // Some spans again, at another time, with a text of other words or of the same.
                    let keys: Vec<_> = model.0.keys().cloned().collect();
                    let mut spans: BTreeMap<_, Span> = BTreeMap::new();
                    for _ in 0..(1 + rng.below(8)).min(keys.len()) {
                        let mut s = model.0[&keys[rng.below(keys.len())]].clone();
                        s.started_at = rng.below(18) as i64 * HOUR;
                        s.ended_at = Some(s.started_at + 1);
                        if rng.below(2) == 0 {
                            s.input = message(&mut rng, "new", 60);
                        }
                        spans.insert((s.trace_id.clone(), s.span_id.clone()), s);
                    }
                    both(&|s| assert_eq!(s.upsert(spans.values().cloned().collect::<Vec<_>>()).unwrap(), spans.len()));
                    model.0.extend(spans);
                }
                5 => {
                    for _ in 0..1 + rng.below(4) {
                        let t = format!("t{:03}", rng.below(next.max(1)));
                        both(&|s| s.delete_trace(&t).unwrap());
                        model.0.retain(|k, _| k.0 != t);
                    }
                }
                6 if rng.below(3) == 0 => {
                    let cutoff = (1 + rng.below(3)) as i64 * HOUR;
                    both(&|s| drop(s.drop_before(cutoff).unwrap()));
                    model.0.retain(|_, s| s.started_at >= cutoff);
                }
                6 => both(&|s| drop(s.purge_deleted().unwrap())),
                _ => {
                    // The store with pieces gets the other option: old spans with pieces, new ones with none, or both.
                    on = !on;
                    let [a, b] = stores;
                    (a.close().unwrap(), b.close().unwrap());
                    stores = [Store::open(&dirs[0], opts(on)).unwrap(), Store::open(&dirs[1], opts(false)).unwrap()];
                }
            }
            for st in &stores {
                st.commit().unwrap();
            }
            let before = testing::word_counts(&stores[0]);
            for _ in 0..8 {
                let f = filter(&mut rng, &model, 2);
                let limit = [1, 3, 7, 50, 400][rng.below(5)];
                found += same(&stores, &model, &f, limit);
                asked += 1;
            }
            let now = testing::word_counts(&stores[0]);
            (0..all.len()).for_each(|i| all[i] += now[i] - before[i]);
            pointed += invariants::check(&stores[0]).unwrap()[1];
        }
        // Every segment into one: the same answers.
        let [a, b] = stores;
        (a.close().unwrap(), b.close().unwrap());
        joined += dirs.iter().map(|d| merge(d)).sum::<usize>();
        let stores = [Store::open(&dirs[0], opts(true)).unwrap(), Store::open(&dirs[1], opts(false)).unwrap()];
        assert!(stores.iter().all(|s| s.segments().unwrap().iter().filter(|s| s.index == "spans").count() == 1), "one segment each");
        for _ in 0..30 {
            found += same(&stores, &model, &filter(&mut rng, &model, 2), 50);
        }
        for (st, d) in stores.into_iter().zip(dirs) {
            st.close().unwrap();
            let reader = Store::open(&d, Options { read_only: true, ..Default::default() }).unwrap();
            for _ in 0..10 {
                check(&reader, &model, &filter(&mut rng, &model, 1), 30, "a read-only store");
            }
            drop(reader);
            std::fs::remove_dir_all(d).unwrap();
        }
    }
    println!("{asked} filters, {found} spans found, {pointed} texts with a pointer, {joined} segments joined, counts {all:?}");
    assert!(found > 2_500 && pointed > 500 && joined > 12, "{found} {pointed} {joined}");
    assert!(all[1] > 1_000 && all[2] > 100 && all[3] > 1_000 && all[6] > 100 && all[7] > 100, "each way ran: {all:?}");
    assert_eq!(all[4], 0, "there was room: {all:?}");
}

/// The texts of the tokenizer that are not plain words: JSON, escapes, marks, capitals, CJK. The control with no pieces
/// on the query of before is the reference.
#[test]
fn texts_of_every_script() {
    let dirs = [dir("script-on"), dir("script-off")];
    let stores = [Store::open(&dirs[0], opts(true)).unwrap(), Store::open(&dirs[1], opts(false)).unwrap()];
    let part = |i: usize| format!("Straße{i} ÅNGSTRÖM naïve{i} {{\"k{i}\":\"a\\nb\\u00e9 c\"}} 東京都{i} ไทย İstanbul{i} {} ", "pad ".repeat(30 + i));
    let mut spans = Vec::new();
    for t in 0..4 {
        let mut history = String::new();
        for i in 0..6 {
            history.push_str(&part(t * 10 + i));
            let mut s = Span::new(format!("t{t}"), format!("s{i}"), "llm", (t * 10 + i) as i64);
            (s.input, s.output) = (history.clone(), part(i));
            spans.push(s);
        }
    }
    for st in &stores {
        for s in spans.chunks(9) {
            st.write(s.to_vec()).unwrap();
            st.commit().unwrap();
        }
    }
    testing::one_pass(&stores[1], false);
    let (mut found, mut refused) = (0, 0);
    for i in [0, 3, 12, 25, 33, 99] {
        for w in [format!("straße{i}"), format!("STRASSE{i}"), "ångström".into(), format!("naïve{i}"), format!("k{i}"), "é".into(), "nb".into(), format!("京{i}"), "東".into(), "ไทย".into(), format!("istanbul{i}"), format!("İSTANBUL{i}"), "pad".into(), "...".into(), format!("k{i} pad 東"), "pad ...".into()] {
            let f = Filter { text: Some(Text::words(&w)), ..Default::default() };
            let ask = |st: &Store| (st.count(&f).map_err(|e| e.to_string()), st.search(&f, Sort::Newest, 100).map(|v| v.iter().map(|s| (s.trace_id.clone(), s.span_id.clone())).collect::<Vec<_>>()).map_err(|e| e.to_string()));
            let want = ask(&stores[1]);
            assert_eq!(ask(&stores[0]), want, "{w:?}");
            testing::one_pass(&stores[1], true);
            assert_eq!(ask(&stores[1]), want, "{w:?}, no pieces");
            testing::one_pass(&stores[1], false);
            match want.0 {
                Ok(n) => found += n,
                Err(_) => refused += 1,
            }
        }
    }
    assert!(found > 500 && refused > 0, "{found} {refused}");
    for (st, d) in stores.into_iter().zip(dirs) {
        st.close().unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// The stores that 0.1.0 and the builds of its format left (`testdata/stores`), with pieces and with none, some stopped
/// in the middle of a write: the pass, the query of before and the scan give the same spans, for the words of their own
/// texts. Then with new spans next to the old ones, and with every segment joined.
#[test]
fn the_stores_of_before() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores");
    let mut rng = Rng(17);
    let (mut found, mut stores) = (0, 0);
    for e in std::fs::read_dir(root).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().into_string().unwrap();
        if !e.file_type().unwrap().is_dir() || name.ends_with("-newer") {
            continue; // of a later format: every open refuses it
        }
        stores += 1;
        let d = dir(&format!("old-{name}"));
        folder::copy_dir(&e.path(), &d);
        let upgrade = Upgrade::Auto; // a fixture of an older format is upgraded at its open
        let open = |pieces| Store::open(&d, Options { upgrade, ..opts(pieces) }).unwrap();
        let ask = |st: &Store, rng: &mut Rng| {
            let spans: Vec<Span> = st.search(&Filter::default(), Sort::Newest, 10_000).unwrap().into_iter().map(|s| st.get_span(&s.trace_id, &s.span_id).unwrap().unwrap()).collect();
            assert!(spans.len() > 3, "{name}: {} spans", spans.len());
            let mut n = 0;
            for i in 0..150 {
                let s = &spans[rng.below(spans.len())];
                let all: Vec<&str> = s.input.split(|c: char| !c.is_ascii_alphanumeric()).chain(s.output.split(|c: char| !c.is_ascii_alphanumeric())).filter(|w| !w.is_empty()).collect();
                let Some(_) = all.first() else { continue };
                let words: Vec<&str> = (0..1 + rng.below(3)).map(|_| all[rng.below(all.len())]).collect();
                let mut f = Filter { text: Some(Text::words(words.join(" "))), ..Default::default() };
                f.kind = (i % 3 == 0).then(|| s.kind.clone());
                f.trace_id = (i % 7 == 0).then(|| s.trace_id.clone());
                f.user_id = if i % 5 == 0 { s.user_id.clone() } else { None };
                f.from = (i % 4 == 0).then(|| s.started_at - rng.below(1_000_000) as i64);
                f.to = (i % 8 == 0).then(|| s.started_at + rng.below(1_000_000) as i64);
                let rows = |st: &Store| (st.count(&f).unwrap(), st.search(&f, Sort::Oldest, 10_000).unwrap().into_iter().map(|s| (s.trace_id, s.span_id)).collect::<Vec<_>>());
                let mine = rows(st);
                assert_eq!(mine.0 as usize, mine.1.len(), "{name} {f:?}");
                let was = testing::one_pass(st, false);
                assert_eq!(rows(st), mine, "{name}, the query of before: {f:?}");
                testing::one_pass(st, was);
                let was = testing::scan_search(st, true);
                assert_eq!(rows(st), mine, "{name}, the scan: {f:?}");
                testing::scan_search(st, was);
                n += mine.1.len();
            }
            assert!(testing::word_counts(st)[3] > 0, "{name}: no pass ran");
            n
        };
        let st = open(false);
        found += ask(&st, &mut rng);
        st.close().unwrap();
        let st = open(true);
        st.write((0..3).flat_map(|i| load(&mut rng, &format!("new{i}"), 1_764_000_000_000)).collect::<Vec<_>>()).unwrap();
        st.commit().unwrap();
        found += ask(&st, &mut rng);
        st.close().unwrap();
        assert!(merge(&d) > 1, "{name}: one segment before the merge");
        let st = open(true);
        found += ask(&st, &mut rng);
        st.close().unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }
    println!("{stores} old stores, {found} spans found");
    assert!(stores >= 8 && found > 10_000, "{stores} {found}");
}

fn word(w: &str) -> Filter {
    Filter { text: Some(Text::words(w)), ..Default::default() }
}

/// The count and the spans of a filter, or why it was refused.
fn ask(st: &Store, f: &Filter) -> (std::result::Result<u64, String>, std::result::Result<Vec<String>, String>) {
    (st.count(f).map_err(|e| e.to_string()), st.search(f, Sort::Newest, 10).map(|l| l.into_iter().map(|s| s.span_id).collect()).map_err(|e| e.to_string()))
}

/// A condition next to words keeps its place: what the query of before answers, the pass answers. A key that is not
/// there, or a time range with no span, ends the work before a nested condition is opened, here one that a search
/// refuses (a `contains` whose first piece is the end of more than 16,384 words).
#[test]
fn a_nested_condition_is_opened_after_the_keys_and_the_range() {
    for pieces in [false, true] {
        let d = dir(&format!("nested-{pieces}"));
        let st = Store::open(&d, opts(pieces)).unwrap();
        let mut s = Span::new("a", "s", "llm", 100);
        s.input = (0..17_000).map(|i| format!("k{i}x ")).collect::<String>() + "stop";
        st.write(vec![s]).unwrap();
        st.commit().unwrap();
        let broad = Filter { text: Some(Text::contains("x stop")), ..Default::default() };
        let (mut refused, mut empty) = (0, 0);
        for level in [
            word("stop"),
            word("stop k1x stop"),
            word("nowhere"),
            Filter { trace_id: Some("missing".into()), ..word("stop") },
            Filter { user_id: Some("missing".into()), ..word("stop k1x") },
            Filter { trace_id: Some("a".into()), ..word("stop") },
            Filter { from: Some(101), ..word("stop") },
            Filter { to: Some(100), ..word("stop") },
            Filter { trace_id: Some("a".into()), from: Some(100), to: Some(101), ..word("stop") },
        ] {
            for f in [
                Filter { and: vec![broad.clone()], ..level.clone() },
                Filter { or: Some(vec![word("stop"), broad.clone()]), ..level.clone() },
                Filter { not: Some(Box::new(broad.clone())), ..level.clone() },
                Filter { and: vec![level.clone(), broad.clone()], ..Default::default() },
                Filter { and: vec![broad.clone(), level.clone()], ..Default::default() },
                level.clone(),
            ] {
                testing::one_pass(&st, false);
                let before = ask(&st, &f);
                testing::one_pass(&st, true);
                assert_eq!(ask(&st, &f), before, "pieces {pieces}: {f:?}");
                refused += usize::from(before.0.is_err());
                empty += usize::from(before == (Ok(0), Ok(vec![])));
            }
        }
        assert!(refused > 20 && empty > 20, "{refused} {empty}");
        st.close().unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A search with scores (the store asks for none) gives those of the query of before, to the last bit: the same tree of
/// conditions in a flat level, next to a phrase and next to nested conditions, with keys and with none.
#[test]
fn scores_are_those_of_the_query_of_before() {
    let d = dir("scores");
    let st = Store::open(&d, opts(true)).unwrap();
    let mut rng = Rng(23);
    let mut spans: Vec<Span> = (0..40).flat_map(|i| load(&mut rng, &format!("t{i:03}"), i * HOUR / 4)).collect();
    let mut long = Span::new("t000", "long", "llm", 100);
    long.input = "unique token ".repeat(500);
    spans.extend([long.clone(), Span { span_id: "long2".into(), ..long }]);
    st.write(spans).unwrap();
    st.commit().unwrap();
    let s = internals::searcher(&internals::open_index(testing::live(&d)).unwrap()).unwrap();
    let scores = |f: &Filter, pass| {
        testing::one_pass(&st, pass);
        let w = testing::query(&st, f).unwrap().weight(tantivy::query::EnableScoring::enabled_from_searcher(&s)).unwrap();
        let mut out = vec![];
        for (i, seg) in s.segment_readers().iter().enumerate() {
            w.for_each(seg, &mut |doc, score| out.push((i, doc, score.to_bits()))).unwrap();
        }
        out
    };
    let mut seen = BTreeSet::new();
    for text in ["unique", "many0", "many0 many1 some2", "some1 some1"] {
        for key in [Filter::default(), Filter { trace_id: Some("t000".into()), ..Default::default() }, Filter { kind: Some("llm".into()), from: Some(0), to: Some(6 * HOUR), ..Default::default() }] {
            for nested in [
                Filter::default(),
                Filter { and: vec![word("many1")], ..Default::default() },
                Filter { and: vec![Filter { kind: Some("llm".into()), ..word("many2 many0") }], ..Default::default() },
                Filter { or: Some(vec![word("token"), word("some2")]), ..Default::default() },
                Filter { not: Some(Box::new(word("some3"))), ..Default::default() },
            ] {
                let f = Filter { text: Some(Text::words(text)), and: nested.and, or: nested.or, not: nested.not, ..key.clone() };
                let before = scores(&f, false);
                assert_eq!(scores(&f, true), before, "{f:?}");
                seen.extend(before.into_iter().map(|r| r.2));
            }
        }
    }
    assert!(seen.len() > 20, "{} different scores", seen.len());
    drop(s);
    st.close().unwrap();
    std::fs::remove_dir_all(d).unwrap();
}

/// Copies of one span id with other texts, over the border of a page: the same rows and cursors as the query of before.
/// And a reader of a folder gives the spans of its commit until it is told to look again.
#[test]
fn copies_and_a_reader_of_before() {
    let d = dir("copies");
    let st = Store::open(&d, opts(true)).unwrap();
    let mut rng = Rng(29);
    let mut spans: Vec<Span> = (0..1_100).map(|i| {
        let mut s = Span::new(format!("t{}", i / 16), format!("s{i:04}"), rng.pick(&["llm", "tool"]), i / 3);
        (s.input, s.output) = (message(&mut rng, "in", 8), message(&mut rng, "out", 4));
        s
    }).collect();
    for text in ["many0 zed", "many0 alpha", "many0 delta", "many0 alpha"] {
        spans.push(Span { input: text.into(), ..spans[512].clone() });
    }
    st.write(spans).unwrap();
    st.commit().unwrap();
    let filters = [
        word("many0"),
        Filter { trace_id: Some("t32".into()), ..word("many0") },
        Filter { from: Some(169), to: Some(172), ..word("many0") },
        Filter { not: Some(Box::new(word("some1 many1"))), ..word("many0") },
        Filter { or: Some(vec![word("zed"), word("alpha"), word("some3")]), kind: Some("tool".into()), ..Default::default() },
    ];
    let rows = |st: &Store| {
        let mut all = vec![];
        for f in &filters {
            for (sort, limit) in [(Sort::Newest, 1), (Sort::Oldest, 1), (Sort::Newest, 67)] {
                let mut q = SearchQuery { filter: f.clone(), sort, limit, preview_chars: Some(20), ..Default::default() };
                let mut page = st.search_query(&q).unwrap();
                for _ in 0..30 {
                    all.extend(page.spans.iter().map(|s| format!("{} {} {} {:?}", s.started_at, s.trace_id, s.span_id, s.input_preview)));
                    all.push(format!("{:?}", page.next_cursor));
                    if page.next_cursor.is_none() {
                        break;
                    }
                    q.cursor = page.next_cursor;
                    page = st.search_query(&q).unwrap();
                }
            }
            all.push(format!("{} of {f:?}", st.count(f).unwrap()));
        }
        all
    };
    let both = |st: &Store| {
        testing::one_pass(st, false);
        let before = rows(st);
        testing::one_pass(st, true);
        assert_eq!(rows(st), before);
        before
    };
    let first = both(&st);
    assert!(["zed", "alpha", "delta"].iter().all(|w| first.iter().any(|r| r.contains(w))) && first.len() > 200, "{}", first.len());
    use tantivy::directory::MmapDirectory;
    let live = testing::live(&d);
    let reader = Store::open_on(MmapDirectory::open(&live).unwrap(), MmapDirectory::open(live.join("traces")).unwrap()).unwrap();
    assert_eq!(both(&reader), first);
    st.delete_trace("t32").unwrap();
    st.write(vec![Span { input: "many0 new".into(), ..Span::new("t99", "new", "llm", 9_000) }]).unwrap();
    st.commit().unwrap();
    let second = both(&st);
    assert_ne!(second, first);
    assert_eq!(both(&reader), first, "the commit that it opened");
    reader.refresh().unwrap();
    assert_eq!(both(&reader), second);
    drop(reader);
    st.close().unwrap();
    std::fs::remove_dir_all(d).unwrap();
}
