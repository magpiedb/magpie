//! The word limit of `contains` and `prefix` of several pieces on a store with pieces (ANU-72 gate 5, step 1,
//! D310): the same `InvalidQuery` as a store with pieces off and the SAME segments (the same documents in each
//! segment), and no other.
//!
//! Tantivy's rule (`RegexPhraseWeight::phrase_scorer`, 0.27): for one segment and field, the requirements in the
//! order of their offsets (stable); for each one the DIFFERENT words of the field that its pattern matches; none:
//! no match, and the later ones are not looked at; else they are added to a sum over the requirements (no word is
//! taken out because an earlier requirement had it too), and a sum over 16,384 is the error. On a text with a
//! pointer, the words of the field are its own words AND its words field W: the scan of today's query on the own
//! words, or on each small index, sees less (D310).
//!
//! THE RULE OF THESE TESTS: the store laid out by hand and its control (the same spans, whole texts, the same
//! commits, so the same segments) give the same answer or the same error, by every call, with the scan's small
//! indexes one text each (`testing::scan_batch_bytes`), and with the test switch of the scan too. Each case also
//! says which it must be (an answer or the error): an equal answer is no proof that the rule was asked.

use magpiedb::testing::{HandPiece, HandText};
use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-limit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// The public message of the limit (contains.rs `limit_error`).
const LIMIT: &str = "text: the pieces of a `contains` or `prefix` text match more than 16384 different words in one segment. Make the first or the last piece longer, or search one piece alone";

fn sp(trace: &str, id: &str, at: i64, user: &str, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at, s.user_id) = (input.to_string(), output.to_string(), Some(at + 1), Some(user.to_string()));
    s
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

/// `n` made-up words `<tag><i><end>`, each followed by a space.
fn family(tag: &str, n: usize, end: &str) -> String {
    (0..n).map(|i| format!("{tag}{i}{end} ")).collect()
}

/// A text of one own piece, number `n`.
fn own(n: u64, t: &str) -> HandText {
    HandText { first: n, pieces: vec![HandPiece::Own(t.len())] }
}

/// A text of one pointer, to the piece `n` (the whole text is the bytes of that piece).
fn points(n: u64, t: &str) -> HandText {
    HandText { first: 0, pieces: vec![HandPiece::Pointer(n, t.len())] }
}

/// A layout in the text field `which` (0 input, 1 output), none in the other.
fn at(which: usize, l: HandText) -> [Option<HandText>; 2] {
    let mut out = [None, None];
    out[which] = Some(l);
    out
}

/// Two stores opened with pieces off: [0] gets the layouts by hand, [1] (the control) the whole texts.
fn two(tag: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-hand")), dir(&format!("{tag}-control"))];
    let opts = Options { pieces: false, ..manual() };
    Ok(([Store::open(&dirs[0], opts.clone())?, Store::open(&dirs[1], opts)?], dirs))
}

fn close(stores: [Store; 2], dirs: [std::path::PathBuf; 2]) -> Result<()> {
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// One commit of the spans to both stores, in this order; the first store gets the layouts.
fn put(stores: &[Store; 2], spans: Vec<(Span, [Option<HandText>; 2])>) -> Result<()> {
    testing::BY_HAND.with_borrow_mut(|m| {
        for (s, l) in spans.iter().filter(|x| x.1.iter().any(Option::is_some)) {
            m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back(l.clone());
        }
    });
    stores[0].write(spans.iter().map(|x| x.0.clone()))?;
    stores[0].commit()?;
    stores[1].write(spans.into_iter().map(|x| x.0))?;
    stores[1].commit()?;
    Ok(())
}

/// The span segments of a store: [live, deleted] documents of each, sorted.
fn segments(st: &Store) -> Result<Vec<[u32; 2]>> {
    let mut v: Vec<[u32; 2]> = st.segments()?.iter().filter(|s| s.index == "spans").map(|s| [s.docs, s.deleted_docs]).collect();
    v.sort();
    Ok(v)
}

/// The count of a filter and the spans of its list (the 1,000 newest), or the errors.
fn answer(st: &Store, f: &Filter) -> String {
    let list = st.search(f, Sort::Newest, 1_000).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>());
    format!("{:?} {:?}", st.count(f).map_err(|e| e.to_string()), list.map_err(|e| e.to_string()))
}

/// What a case must give: a count, the error of the limit, or no span because a requirement matches no word of the
/// segment (then, as for the error, no stored text is read).
#[derive(Clone, Copy, Debug)]
enum Want {
    Count(u64),
    Limit,
    Empty,
}

/// The answer of the store laid out by hand (as it searches, and with the test switch of the scan) is the control's,
/// and it is `want`. A refusal, or a requirement with no word, reads no stored text as the store searches: both are
/// known before the scan (with the test switch, a segment with no pointer may be scanned before the one that refuses).
/// The problems, as lines.
fn check(stores: &[Store; 2], f: &Filter, want: Want) -> Vec<String> {
    let mut bad = Vec::new();
    let control = answer(&stores[1], f);
    let ok = match want {
        Want::Count(n) => stores[1].count(f).map_err(|e| e.to_string()) == Ok(n),
        Want::Empty => stores[1].count(f).map_err(|e| e.to_string()) == Ok(0),
        Want::Limit => matches!(stores[1].count(f), Err(Error::InvalidQuery(m)) if m == LIMIT),
    };
    if !ok {
        bad.push(format!("{f:?}: the control gives {control}, not {want:?}"));
    }
    for scan in [false, true] {
        let was = testing::scan_search(&stores[0], scan);
        let read = testing::scan_read(&stores[0]);
        let got = answer(&stores[0], f);
        let read = testing::scan_read(&stores[0])[0] - read[0];
        testing::scan_search(&stores[0], was);
        if got != control {
            bad.push(format!("{f:?} (scan switch {scan}): {got}, the control {control}"));
        }
        if matches!(want, Want::Limit | Want::Empty) && !scan && read > 0 {
            bad.push(format!("{f:?} (scan switch {scan}): {want:?} read {read} stored texts"));
        }
    }
    let threads = testing::count_on_threads(&stores[0], f, 4).map_err(|e| e.to_string());
    if threads != stores[1].count(f).map_err(|e| e.to_string()) {
        bad.push(format!("{f:?} on the search threads: {threads:?}"));
    }
    bad
}

/// The texts of the three owners (the targets point to them). Each: 5,467 words `m<k>b<i>z`, then about 5,461
/// words `k<k>a<i>x`, then a word that starts with `stop`. All three together: 16,381 words that end with `x`
/// (and start with `k`), 16,401 that end with `z` (and start with `m`), and `stopab`, `stopa`, `stop`.
fn owner_texts() -> [String; 3] {
    let xs = [5_461, 5_460, 5_460];
    let ends = ["stopab", "stopa", "stop"];
    std::array::from_fn(|i| {
        let k = i + 1;
        format!("{}{}{}", family(&format!("m{k}b"), 5_467, "z"), family(&format!("k{k}a"), xs[i], "x"), ends[i])
    })
}

/// The main layout. Commits 1 to 3: one owner each (trace `t`, user `owner`), its text in the field `1 - which` as
/// one own piece (number k). Commit 4: a plain span first (trace `p`, user `plain`, kind `tool_call`; its field
/// `which` has as its own words 100 of the `x` words of owner 1 and `k9a0x`, which no owner has), a span `ghost`
/// (trace `g`, deleted in commit 5),
/// then the three targets (trace `t`, user `target`): the field `which` of target k is a pointer to piece k,
/// nothing else. So segment 4 has in the field `which` the own words of the plain span, and in W the words of all
/// three owners. Its whole text: 16,382 words that end with `x` (16,381 in W, 100 of them in own words too, and
/// `k9a0x` in own words only), 16,401 with `z`, 3 with `stop`: no small index of one text has them, and no own
/// word list.
fn fixture(tag: &str, which: usize) -> Result<([Store; 2], [std::path::PathBuf; 2], [String; 3])> {
    let (stores, dirs) = two(tag)?;
    let texts = owner_texts();
    for (i, t) in texts.iter().enumerate() {
        let k = i as u64 + 1;
        let mut s = sp("t", &format!("owner{k}"), 1_000 + k as i64, "owner", "hello", "hello");
        [&mut s.input, &mut s.output][1 - which].clone_from(t);
        put(&stores, vec![(s, at(1 - which, own(k, t)))])?;
    }
    let shared: String = format!("plain {}k9a0x", family("k1a", 100, "x"));
    let mut plain = sp("p", "plain", 1_500, "plain", "plain", "plain");
    plain.kind = "tool_call".into();
    [&mut plain.input, &mut plain.output][which].clone_from(&shared);
    let mut spans = vec![(plain, [None, None]), (sp("g", "ghost", 1_600, "ghost", "ghost", "ghost"), [None, None])];
    for (i, t) in texts.iter().enumerate() {
        let k = i as u64 + 1;
        let mut s = sp("t", &format!("target{k}"), 2_000 + k as i64, "target", "bye", "bye");
        [&mut s.input, &mut s.output][which].clone_from(t);
        spans.push((s, at(which, points(k, t))));
    }
    put(&stores, spans)?;
    for st in &stores {
        st.delete_trace("g")?;
        st.commit()?;
    }
    // The same segments in both stores: the error domain is a segment (D310).
    let segs = segments(&stores[0])?;
    assert_eq!(segs, segments(&stores[1])?);
    assert_eq!(segs, vec![[1, 0], [1, 0], [1, 0], [4, 1]], "three owners alone, then the plain span, the ghost (dead) and the targets");
    // The targets have no own word in the field: every word of their text is in W.
    let rows = testing::pieces_of(&stores[0])?;
    for k in 1..=3 {
        let r = rows.iter().find(|r| r.span_id == format!("target{k}")).expect("a target");
        assert!(r.texts[which].has_recipe && r.texts[which].own.is_empty() && r.texts[which].words.len() > 10_000, "target{k}: {} words in W", r.texts[which].words.len());
    }
    // One text in each small index of the scan: each is under the limit.
    testing::scan_batch_bytes(&stores[0], 1);
    Ok((stores, dirs, texts))
}

/// The limit counts the words of the WHOLE text of a field of a segment: own words and W, each word once in one
/// requirement, every requirement again. A text with a pointer whose words are only in W (the owners in other
/// segments and in the other text field), the overflow spread over the scan's small indexes, each of them legal.
/// For a pointer in the input and in the output.
#[test]
fn the_limit_counts_the_whole_text_of_a_segment() -> Result<()> {
    for which in [0, 1] {
        let (stores, dirs, _) = fixture(&format!("whole{which}"), which)?;
        let cases: Vec<(Text, Want)> = vec![
            // 16,382 + 1, 16,382 + 2, 16,382 + 3: the plain span's 100 `x` words are in its own words AND in W,
            // counted once; its `k9a0x` is in its own words only, counted
            (Text::contains("x stopab"), Want::Count(2)),
            (Text::contains("x stopa"), Want::Count(4)),
            (Text::contains("x stop"), Want::Limit),
            // two expansions, each legal, the same 16,382 words in both: the sum is over
            (Text::contains("x k"), Want::Limit),
            // an exact word between them counts at each place: 16,382 + 1 + 1 + 1
            (Text::contains("x stop stopab"), Want::Count(0)),
            (Text::contains("x stop stop stopab"), Want::Limit),
            // `prefix`: an exact first word, a broad last one (16,401)
            (Text::prefix("stopab m"), Want::Limit),
            (Text::prefix("stopab k1a"), Want::Count(0)),
            // an empty requirement first, in the middle: no error, though a later one alone is over
            (Text::contains("qqq m"), Want::Empty),
            (Text::contains("stop qqq m"), Want::Empty),
            // over at the first requirement, an empty one after it: the error
            (Text::contains("z qqq"), Want::Limit),
            // two words at one position (a JSON escape): as written first (`nstop`, none), then `stop`: empty
            // before the third requirement could take the sum over
            (Text::contains("x \\nstop"), Want::Empty),
            // one piece: no limit
            (Text::contains("x"), Want::Count(7)),
            (Text::prefix("m"), Want::Count(6)),
        ];
        let bad: Vec<String> = cases.into_iter().flat_map(|(t, want)| check(&stores, &text(t), want)).collect();
        assert!(bad.is_empty(), "pointer in field {which}:\n{}", bad.join("\n"));
        close(stores, dirs)?;
    }
    Ok(())
}

/// The limit is asked only where the query asks the text: a segment whose other conditions end the search before the
/// text (Tantivy creates the scorers of an AND in order and stops at an empty one) gives no error, and one where the
/// text is reached gives it, also when no span matches at the end. Segment 4 is over the limit for `x stop`.
#[test]
fn the_limit_is_asked_where_the_text_is_reached() -> Result<()> {
    let (stores, dirs, _) = fixture("reach", 0)?;
    let t = || Some(Text::contains("x stop"));
    let cases: Vec<(Filter, Want)> = vec![
        // a key that segment 4 does not have: its text is never asked; the owners match
        (Filter { user_id: Some("owner".into()), text: t(), ..Default::default() }, Want::Count(3)),
        // a key whose only span in segment 4 is dead: its list is not empty, so the text is asked
        (Filter { user_id: Some("ghost".into()), text: t(), ..Default::default() }, Want::Limit),
        // two keys of segment 4 on different spans (the plain span first): no span has both, the text is asked
        (Filter { kind: Some("tool_call".into()), user_id: Some("target".into()), text: t(), ..Default::default() }, Want::Limit),
        // a time range with no span of segment 4 in it: the text is never asked there
        (Filter { user_id: Some("target".into()), from: Some(0), to: Some(10), text: t(), ..Default::default() }, Want::Count(0)),
        // or, not, and: each child is asked
        (Filter { or: Some(vec![Filter { user_id: Some("owner".into()), ..Default::default() }, text(Text::contains("x stop"))]), ..Default::default() }, Want::Limit),
        (Filter { user_id: Some("target".into()), not: Some(Box::new(text(Text::contains("x stop")))), ..Default::default() }, Want::Limit),
        (Filter { user_id: Some("target".into()), and: vec![text(Text::contains("x stop"))], ..Default::default() }, Want::Limit),
        (Filter { user_id: Some("owner".into()), and: vec![text(Text::contains("x stop"))], ..Default::default() }, Want::Count(3)),
    ];
    let bad: Vec<String> = cases.into_iter().flat_map(|(f, want)| check(&stores, &f, want)).collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    close(stores, dirs)
}

/// Every call that takes a text condition gives the control's error, with its whole message: count, lists (newest,
/// oldest, pages), sums, trace queries (any span, root), the export, the search threads. Then the targets are
/// deleted: their W is still in the word list of segment 4 (as their words are in the control's), so the limit is
/// still over there, though no span with a pointer is alive.
#[test]
fn every_call_gives_the_error_of_the_limit() -> Result<()> {
    let (stores, dirs, _) = fixture("calls", 1)?;
    let f = text(Text::contains("x stop"));
    let calls = |st: &Store| -> Vec<std::result::Result<String, String>> {
        let e = |r: Result<String>| r.map_err(|e| format!("{e:?}"));
        let mut out = vec![e(st.count(&f).map(|n| n.to_string()))];
        for sort in [Sort::Newest, Sort::Oldest] {
            out.push(e(st.search(&f, sort, 2).map(|v| format!("{} spans", v.len()))));
            out.push(e(st.search_query(&SearchQuery { filter: f.clone(), limit: 2, sort, preview_chars: Some(40), ..Default::default() }).map(|p| format!("{:?}", p.spans.len()))));
        }
        let sums = AggregateQuery { filter: f.clone(), group_by: GroupBy::Field(StrField::Kind), metrics: vec![Metric::TotalTokens], ..Default::default() };
        out.push(e(st.aggregate_query(&sums).map(|r| format!("{} rows", r.len()))));
        for filter in [TraceFilter { any_span: vec![f.clone()], ..Default::default() }, TraceFilter { root: Some(f.clone()), ..Default::default() }] {
            out.push(e(st.find_traces(&TraceQuery { filter, limit: 10, ..Default::default() }).map(|r| format!("{} traces", r.traces.len()))));
        }
        out.push(e(st.export(&ExportQuery { filter: f.clone() }).and_then(|x| x.collect::<Result<String>>()).map(|s| format!("{} bytes", s.len()))));
        out.push(e(testing::count_on_threads(st, &f, 4).map(|n| n.to_string())));
        out
    };
    let (got, want) = (calls(&stores[0]), calls(&stores[1]));
    assert_eq!(got, want);
    // Refused, but the two lists of the oldest spans: they take the segments from the oldest time on and stop when
    // they have their 2 spans (D36), in the owners' segments: segment 4 is not asked, with pieces off too.
    let limit = Err(format!("{:?}", Error::InvalidQuery(LIMIT.into())));
    let oldest = [3, 4];
    for (i, w) in want.iter().enumerate() {
        assert!((*w == limit) != oldest.contains(&i), "call {i} of the control: {w:?}");
    }
    // The targets and their owners deleted: segment 4 keeps the dead targets (the plain span is alive).
    for st in &stores {
        st.delete_trace("t")?;
        st.commit()?;
    }
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    assert_eq!(segments(&stores[0])?, vec![[1, 4]], "the owners' segments are gone, segment 4 has the dead targets");
    let bad = check(&stores, &f, Want::Limit);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    close(stores, dirs)
}

/// A delete by filter gives the error of the limit, the same as the control's. Here the last commit already has the
/// segment that is over the limit, so the delete is refused at the call (D322: `Store::delete_traces` runs the joins
/// of the filter first), nothing goes into the write log, and the writer of neither store fails: both close clean.
#[test]
fn a_delete_by_filter_gives_the_error_of_the_limit() -> Result<()> {
    let (stores, dirs, _) = fixture("delete", 0)?;
    let gone = DeleteTraces::Filter(TraceFilter { any_span: vec![text(Text::contains("x stop"))], ..Default::default() });
    let got: Vec<String> = stores.iter().map(|st| format!("{:?}", st.delete_traces(&gone))).collect();
    assert_eq!(got[0], got[1]);
    assert_eq!(got[1], format!("{:?}", Err::<DeleteReport, _>(Error::InvalidQuery(LIMIT.into()))));
    close(stores, dirs)
}

/// The word limit of a text with pointers (D320, D321) and a delete that is refused at its turn (D322) agree. The
/// three owners are in commits; the plain span and the three targets are accepted and in NO commit when the delete
/// is called. The check at the call sees the owners alone, each under the limit (and the filter matches them: the
/// delete would take trace `t`). At its turn the writer commits the targets first: their segment is over the limit,
/// in the store laid out by hand ONLY by the count on own words and W (its own words alone have 101 words that
/// end with `x`), in the control by Tantivy. Both give the caller the same error of the limit, nothing is deleted,
/// the writer of neither fails, both take a write and a commit after it, close clean and open again.
#[test]
fn a_delete_that_the_limit_refuses_at_its_turn_is_an_answer_in_both_stores() -> Result<()> {
    let which = 0;
    let (stores, dirs) = two("delete-turn")?;
    let texts = owner_texts();
    for (i, t) in texts.iter().enumerate() {
        let k = i as u64 + 1;
        let mut s = sp("t", &format!("owner{k}"), 1_000 + k as i64, "owner", "hello", "hello");
        [&mut s.input, &mut s.output][1 - which].clone_from(t);
        put(&stores, vec![(s, at(1 - which, own(k, t)))])?;
    }
    testing::scan_batch_bytes(&stores[0], 1);
    let mut plain = sp("p", "plain", 1_500, "plain", "plain", "plain");
    plain.kind = "tool_call".into();
    [&mut plain.input, &mut plain.output][which].clone_from(&format!("plain {}k9a0x", family("k1a", 100, "x")));
    let mut spans = vec![(plain, [None, None])];
    for (i, t) in texts.iter().enumerate() {
        let k = i as u64 + 1;
        let mut s = sp("t", &format!("target{k}"), 2_000 + k as i64, "target", "bye", "bye");
        [&mut s.input, &mut s.output][which].clone_from(t);
        spans.push((s, at(which, points(k, t))));
    }
    // As `put`, with no commit.
    testing::BY_HAND.with_borrow_mut(|m| {
        for (s, l) in spans.iter().filter(|x| x.1.iter().any(Option::is_some)) {
            m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back(l.clone());
        }
    });
    for st in &stores {
        st.write(spans.iter().map(|x| x.0.clone()))?;
    }
    let gone = DeleteTraces::Filter(TraceFilter { any_span: vec![text(Text::contains("x stop"))], ..Default::default() });
    let got: Vec<String> = stores.iter().map(|st| format!("{:?}", st.delete_traces(&gone))).collect();
    assert_eq!(got[0], got[1]);
    assert_eq!(got[1], format!("{:?}", Err::<DeleteReport, _>(Error::InvalidQuery(LIMIT.into()))));
    // The writes before the delete are in a commit of both stores, in the same segments, and nothing went.
    let segs = segments(&stores[0])?;
    assert_eq!(segs, segments(&stores[1])?);
    assert_eq!(segs, vec![[1, 0], [1, 0], [1, 0], [4, 0]], "three owners alone, then the plain span and the targets");
    // The refusal of the store laid out by hand is the count's: the targets have no own word, all their words are in W.
    let rows = testing::pieces_of(&stores[0])?;
    for k in 1..=3 {
        let r = rows.iter().find(|r| r.span_id == format!("target{k}")).expect("a target");
        assert!(r.texts[which].has_recipe && r.texts[which].own.is_empty() && r.texts[which].words.len() > 10_000, "target{k}: {} words in W", r.texts[which].words.len());
    }
    for (i, st) in stores.iter().enumerate() {
        assert_eq!((st.span_count(), st.trace_count()), (7, 2), "store {i}: the refused delete took something");
        st.write(vec![sp("after", "s", 3_000, "u", "hello", "bye")])?;
        st.commit()?;
        assert_eq!((st.span_count(), st.trace_count()), (8, 3), "store {i}: a write after the refused delete");
    }
    for st in stores {
        st.close()?;
    }
    for (i, d) in dirs.iter().enumerate() {
        let st = Store::open(d, Options { pieces: false, ..manual() })?;
        assert_eq!((st.span_count(), st.trace_count()), (8, 3), "store {i}: after the open");
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// An owner whose own text would be over the limit is no reason for an error of a span that points to a small piece
/// of it: the limit is the target's (segment and field), and a key keeps the owner's segment out of the query. Two
/// text fields each under the limit are not added together.
#[test]
fn the_limit_is_the_targets_alone() -> Result<()> {
    let (stores, dirs) = two("targets")?;
    // The owner (segment 1, output): a small first piece, then 17,000 `x` words.
    let small = "a1x a2x stop ".to_string();
    let big = family("k", 17_000, "x");
    let mut o = sp("t", "owner", 1_000, "owner", "hello", &format!("{small}{big}"));
    o.output = format!("{small}{big}");
    put(&stores, vec![(o, [None, Some(HandText { first: 1, pieces: vec![HandPiece::Own(small.len()), HandPiece::Own(big.len())] })])])?;
    // Two owners of 10,000 `x` words each (segments 2 and 3), in the output.
    let halves = [family("ha", 10_000, "x") + "stop", family("hb", 10_000, "x") + "stop"];
    for (i, h) in halves.iter().enumerate() {
        put(&stores, vec![(sp("t", &format!("half{i}"), 1_100 + i as i64, "owner", "hello", h), [None, Some(own(10 + i as u64, h))])])?;
    }
    // Segment 4: a target that points to the small piece, and one whose input points to one half and whose
    // output to the other.
    let both = sp("t", "both", 2_001, "target", &halves[0], &halves[1]);
    put(&stores, vec![(sp("t", "small", 2_000, "target", &small, "bye"), at(0, points(1, &small))), (both, [Some(points(10, &halves[0])), Some(points(11, &halves[1]))])])?;
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    let t = || Some(Text::contains("x stop"));
    let cases: Vec<(Filter, Want)> = vec![
        // the owner's segment alone is over the limit
        (Filter { user_id: Some("owner".into()), text: t(), ..Default::default() }, Want::Limit),
        // the targets: the small one and `both`, whose two fields are each under the limit
        (Filter { user_id: Some("target".into()), text: t(), ..Default::default() }, Want::Count(2)),
    ];
    let bad: Vec<String> = cases.into_iter().flat_map(|(f, want)| check(&stores, &f, want)).collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // The targets are answered with no stored text read (D456): the owner's text is over the limit, which is no
    // error of the targets, and its matches are still found for the span that points to its small piece (B), from
    // its own word list with no limit (the room of the call is the bound).
    let f = Filter { user_id: Some("target".into()), text: t(), ..Default::default() };
    let read = testing::scan_read(&stores[0])[0];
    testing::walks(&stores[0]);
    assert_eq!(stores[0].count(&f)?, 2);
    let w = testing::walks(&stores[0]);
    assert_eq!((testing::scan_read(&stores[0])[0] - read, w[10], w[17]), (0, 0, 1), "no stored text read, no field fell back to the scan, the owner over the limit matched once for B: {w:?}");
    close(stores, dirs)
}

/// The real writer (pieces on) against a control with pieces off, the same commits: three spans whose input is the
/// output of an earlier span of the trace (each in a segment of its own) and one more word. Their inputs are
/// pointers (W) but for their last pieces; together they are over the limit in their segment.
#[test]
fn the_real_writer_keeps_the_limit() -> Result<()> {
    let dirs = [dir("real-pieces"), dir("real-control")];
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
    let outs: Vec<String> = (0..3).map(|k| family(&format!("k{k}a"), 6_000, "x")).collect();
    for (k, o) in outs.iter().enumerate() {
        let s = sp("t", &format!("owner{k}"), 1_000 + k as i64, "owner", "hello", o);
        for st in &stores {
            st.write(vec![s.clone()])?;
            st.commit()?;
        }
    }
    let targets: Vec<Span> = outs.iter().enumerate().map(|(k, o)| sp("t", &format!("target{k}"), 2_000 + k as i64, "target", &format!("{o}stop"), "bye")).collect();
    for st in &stores {
        st.write(targets.clone())?;
        st.commit()?;
    }
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    let rows = testing::pieces_of(&stores[0])?;
    let in_w: usize = rows.iter().filter(|r| r.span_id.starts_with("target")).map(|r| r.texts[0].words.len()).sum();
    assert!(in_w > 16_384, "the targets' words in W: {in_w}");
    testing::scan_batch_bytes(&stores[0], 1);
    let mut bad = check(&stores, &text(Text::contains("x stop")), Want::Limit);
    bad.extend(check(&stores, &text(Text::contains("k0a5999x stop")), Want::Count(1)));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// Why the promise is "the same segments" and no more (D320, F38): two stores with pieces OFF get the same spans,
/// one in one commit (one segment over the limit), the other in three (three segments, each under it). One refuses,
/// the other answers. A store with pieces gives what pieces off gives with ITS segments, either way.
#[test]
fn the_limit_depends_on_the_segments() -> Result<()> {
    let spans: Vec<Span> = (0..3).map(|k| sp(&format!("t{k}"), "s", 1_000 + k, "u", &format!("{}stop", family(&format!("k{k}a"), 6_000, "x")), "bye")).collect();
    let f = text(Text::contains("x stop"));
    let mut got = Vec::new();
    for (tag, pieces, commits) in [("one-off", false, 1), ("three-off", false, 3), ("one-on", true, 1), ("three-on", true, 3)] {
        let d = dir(tag);
        let st = Store::open(&d, Options { pieces, ..manual() })?;
        for part in spans.chunks(3 / commits) {
            st.write(part.to_vec())?;
            st.commit()?;
        }
        assert_eq!(segments(&st)?.len(), commits, "{tag}");
        got.push(st.count(&f).map_err(|e| e.to_string()));
        st.close()?;
        std::fs::remove_dir_all(d)?;
    }
    let limit = Err(Error::InvalidQuery(LIMIT.into()).to_string());
    assert_eq!(got, vec![limit.clone(), Ok(3), limit, Ok(3)]);
    Ok(())
}

/// Two stores that load the same chats in groups, one with pieces and one without (D646): a group ends by what its
/// documents hold, so the two have other segments, and with them other refusals. NOTHING ELSE differs: whenever both
/// answer, the answer is the same, and the only error is the one of the limit. With the same segments (no groups) the
/// two refuse the same texts too.
#[test]
fn stores_with_other_segments_differ_in_the_refusal_alone() -> Result<()> {
    // Chats of 6 steps, each with the steps before it. A message has 1,000 words of its own that end with "w", 700 with
    // "x", 200 with "y" and 50 with "z", the word "stop" after one of each, and 60 KB of words that all have. With pieces
    // these 60 KB are in a chat once for each message, and a group holds about 7 chats; without them about 3 (21,000
    // words that end with "w", 14,700 with "x").
    let all = "the words that all have ".repeat(2500);
    let message = |t: usize, k: usize| format!("{}stop {}stop {}stop {}stop {all}", family(&format!("t{t}k{k}d"), 1000, "w"), family(&format!("t{t}k{k}a"), 700, "x"), family(&format!("t{t}k{k}b"), 200, "y"), family(&format!("t{t}k{k}c"), 50, "z"));
    let spans: Vec<Span> = (0..16)
        .flat_map(|t| (0..6).map(move |k| (t, k)))
        .map(|(t, k)| sp(&format!("t{t}"), &format!("s{k}"), 1_000 + (t * 10 + k) as i64, "u", &(0..=k).map(|k| message(t, k)).collect::<String>(), &message(t, k + 1)))
        .collect();
    let groups = testing::BulkLimits { workers: 2, text_bytes: 1 << 30, held_bytes: 7 << 20, heap_bytes: 64 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 0, fail_group: 0 };
    let (mut both, mut one, mut none) = (0, 0, 0);
    for limits in [Some(groups), None] {
        let dirs = [dir("other-on"), dir("other-off")];
        let stores = [true, false].map(|pieces| {
            testing::BULK.set(limits);
            let st = Store::open(&dirs[usize::from(!pieces)], Options { pieces, load_memory_bytes: Some(0), ..manual() }).unwrap();
            testing::BULK.set(None);
            for part in spans.chunks(9) {
                st.write(part.to_vec()).unwrap();
            }
            st.commit().unwrap();
            st
        });
        assert_eq!(segments(&stores[0])? == segments(&stores[1])?, limits.is_none(), "{:?} {:?}", segments(&stores[0])?, segments(&stores[1])?);
        let mut texts = vec![Text::contains("2x t3k1a3x"), Text::prefix("t5k2b7y t5k2b8y t5k2b"), Text::contains("399x stop t2"), Text::phrase("t1k1c49z stop")];
        for end in ["w", "x", "y", "z", "9w", "9x", "9y", "9z", "99x"] {
            texts.push(Text::contains(format!("{end} stop")));
            texts.push(Text::contains(format!("{end} stop t1")));
        }
        for t in texts {
            let f = text(t);
            let [on, off] = [0, 1].map(|i| stores[i].count(&f).map_err(|e| e.to_string()));
            let limit = Err(Error::InvalidQuery(LIMIT.into()).to_string());
            match (on.is_ok(), off.is_ok()) {
                (true, true) => {
                    assert_eq!(answer(&stores[0], &f), answer(&stores[1], &f), "{f:?}");
                    both += usize::from(limits.is_some() && on != Ok(0));
                }
                (false, false) => {
                    assert!(on == limit && off == limit, "{f:?}: {on:?} {off:?}");
                    none += usize::from(limits.is_some());
                }
                _ => {
                    assert!(limits.is_some(), "the same segments and other refusals, {f:?}: {on:?} {off:?}");
                    assert!(on == limit || off == limit, "{f:?}: {on:?} {off:?}");
                    one += 1;
                }
            }
        }
        close(stores, dirs)?;
    }
    assert!(both > 3 && one > 0 && none > 0, "both answer {both}, one answers {one}, none answers {none}");
    Ok(())
}

/// The reproduction of D322 (F81), fixed by D-322a to D-322e (F97): a delete by filter was put in the write log
/// BEFORE the writer ran its query. A query that is refused for the word limit then failed the writer (no write was
/// taken after it), and the next open replayed the record and was refused by the same error: the store did not open.
/// Pieces off too. It was ignored here until the fix came to this branch; the other cases (a refusal at the turn,
/// at a replay, a kill between the log and the turn) are in `tests/refused_delete.rs`.
#[test]
fn a_refused_delete_by_filter_leaves_a_store_that_opens() -> Result<()> {
    let d = dir("refused-delete");
    let opts = Options { pieces: false, durability: Durability::Disk, ..manual() };
    let st = Store::open(&d, opts.clone())?;
    st.write(vec![sp("t", "s", 1_000, "u", &format!("{}stop", family("k", 17_000, "x")), "bye")])?;
    st.commit()?;
    let gone = DeleteTraces::Filter(TraceFilter { any_span: vec![text(Text::contains("x stop"))], ..Default::default() });
    assert!(matches!(st.delete_traces(&gone), Err(Error::InvalidQuery(_))));
    let after = st.write(vec![sp("t2", "s", 2_000, "u", "hello", "bye")]).and_then(|_| st.commit());
    let _ = st.close();
    let reopened = Store::open(&d, opts).map(|st| st.span_count());
    std::fs::remove_dir_all(&d)?;
    assert!(after.is_ok() && reopened.is_ok(), "a write after the refused delete: {after:?}; the open after it: {reopened:?}");
    Ok(())
}

/// Not a test: the cost of the word limit and of the walks on a real store (gate 5 steps 1 and 2, F81), a DIRECTION (rough clocks of a
/// machine that may be busy). For each query: its count on the store with pieces and on the same data with pieces
/// off (the same answer or the same error), the median of 7 counts of each, and the median of 7 times of the
/// limit alone on every segment and text field with a recipe (`testing::limit_cost`). The queries are made-up
/// pieces of English, not texts of the data.
///
/// `LIMIT_ON=<store, pieces on> LIMIT_OFF=<store of the same data, pieces off> [LIMIT_OUT=<file>] cargo test --release
///  -p magpiedb --test limit validator_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn validator_cost() -> Result<()> {
    let open = |v: &str| Store::open(std::env::var(v).unwrap_or_else(|_| panic!("{v}=<store>")), Options { read_only: true, ..Default::default() });
    let (on, off) = (open("LIMIT_ON")?, open("LIMIT_OFF")?);
    let queries = [
        Text::contains("ion of"),
        Text::contains("ing to"),
        Text::contains("tion of the"),
        Text::contains("e a"),
        Text::contains("rror: no"),
        Text::prefix("the s"),
        Text::prefix("in the c"),
        Text::prefix("def get_"),
        Text::prefix("return self"),
        Text::prefix("if the value is not"),
        Text::prefix("of the first and the last of the"),
        Text::prefix("one of the first and the last of the s"),
    ];
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let ms = |f: &mut dyn FnMut()| median((0..7).map(|_| (std::time::Instant::now(), f()).0.elapsed().as_secs_f64() * 1e3).collect());
    let mut rows = Vec::new();
    for t in queries {
        let f = text(t.clone());
        let (a, b) = (on.count(&f).map_err(|e| e.to_string()), off.count(&f).map_err(|e| e.to_string()));
        assert_eq!(a, b, "{t:?}: pieces on and off");
        let cost = testing::limit_cost(&on, &t)?;
        let v_ms = median((0..7).map(|_| testing::limit_cost(&on, &t).map_or(f64::NAN, |c| c[4] as f64 / 1e6)).collect());
        // One count of each store with its walks (gate 5 step 2: `testing::walks`, by `WALK_NAMES`) and the stored
        // texts the scan read.
        let (_, _, read) = (testing::walks(&on), testing::walks(&off), testing::scan_read(&on)[0]);
        let _ = on.count(&f);
        let (walks_on, read) = (testing::walks(&on), testing::scan_read(&on)[0] - read);
        let _ = off.count(&f);
        let walks_off = testing::walks(&off);
        let (on_ms, off_ms) = (ms(&mut || drop(on.count(&f))), ms(&mut || drop(off.count(&f))));
        let row = serde_json::json!({
            "query": format!("{t:?}"), "answer": format!("{a:?}"), "fields_asked": cost[0], "legal": cost[1], "empty": cost[2], "refused": cost[3],
            "limit_ms": v_ms, "count_on_ms": on_ms, "count_off_ms": off_ms,
            "walks_on": walks_on, "walks_off": walks_off, "texts_read_on": read,
        });
        println!("{row}");
        rows.push(row);
    }
    if let Ok(out) = std::env::var("LIMIT_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&rows).unwrap())?;
    }
    Ok(())
}

/// Each reached segment and text field walks its own word list ONCE for each pattern of a `contains` or `prefix` of
/// several pieces (gate 5 steps 2 and 3, D323): where the field has a recipe, or its spans own pieces (an owner field
/// of B), its cell counts it (with W where it has one) and keeps the own words it meets, and the own text is matched
/// from them once in the call; elsewhere today's query walks it. Never both. W is NOT walked (D712, F213): the count
/// tests the kept list of the words that only W has. A store with pieces off never counts:
/// Tantivy alone walks, as on main (`testing::walks`: [own walks of the count, W walks of the count, own walks of
/// today's query, patterns that came again, kept words that did not fit, own answers from the kept words next to a
/// scan, .., 9: fields answered fast, 14: cells made, 16: owner fields with no recipe answered from their cell, 18:
/// counts with the kept words of W]).
#[test]
fn a_contains_walks_each_word_list_once() -> Result<()> {
    let (stores, dirs, _) = fixture("walks", 0)?;
    // 4 segments, 2 text fields: 8 fields reached by a text with no other condition; segment 4's input has a
    // recipe (the targets). Two patterns, each a requirement.
    // The cells: segment 4's input (a recipe, and W) and the output of each owner (own pieces, no recipe, no W). The
    // count of a cell stops at a pattern with no word: `stopab.*` and `.*k1a5x` have none in owners 2 and 3 (the
    // first: 2 walks each; `stopab` and `.*k1a5x` as a FIRST pattern: 1 walk each). Owner 1's output is answered from
    // its cell; the 4 other fields (`hello`, `bye`: no piece) by today's query, 2 walks each.
    for ((t, want), own) in [(Text::contains("x stopab"), 2), (Text::prefix("stopab k1a"), 0), (Text::contains("k1a5x k1a6"), 3)].into_iter().zip([8, 6, 6]) {
        let f = text(t.clone());
        for (i, st) in stores.iter().enumerate() {
            testing::walks(st);
            assert_eq!(st.count(&f)?, want, "{t:?} store {i}");
            let w = testing::walks(st);
            match i {
                // the store with pointers: 4 cells (only segment 4's input has W: its kept words are tested for each
                // of the 2 patterns, with no walk of W), 4 fields by today's query; segment 4's input answered by
                // the fast search, owner 1's output from its cell; no scan
                0 => assert_eq!((&w[..6], w[18], w[9], w[10], w[14], w[16]), (&[own, 0, 8, 0, 0, 0][..], 2, 1, 0, 4, 1), "{t:?}: every own word list walked once for each pattern, W never"),
                // pieces off: no count, today's query walks the 8 fields
                _ => assert_eq!(w[..6], [0, 0, 16, 0, 0, 0], "{t:?}: the control"),
            }
        }
    }
    // A key that segment 4 lacks: its text is not reached there, and nothing is counted.
    let f = Filter { user_id: Some("owner".into()), text: Some(Text::contains("x stopab")), ..Default::default() };
    testing::walks(&stores[0]);
    assert_eq!(stores[0].count(&f)?, 1, "owner 1");
    // The three owners' segments are reached: their outputs by their cells (2 walks each), their inputs by today's
    // query. Segment 4 is not reached: its word lists are not walked (its cell is not made).
    let w = testing::walks(&stores[0]);
    assert_eq!((&w[..6], w[14]), (&[6, 0, 6, 0, 0, 0][..], 3), "three segments reached; segment 4's lists not walked");
    // The scan switch: every field is counted, none walked by today's query. The count stops at a pattern with no
    // word: `.*x` has none in the 4 fields of `hello`, `bye` and `plain` (1 walk each), `stopab.*` none in owners 2
    // and 3 (2 walks each); owner 1's output and segment 4's input are legal (2 each) and answered from the words
    // (the cell's A, next to the scan of the candidates: the reference takes nothing of B and C).
    testing::scan_search(&stores[0], true);
    testing::walks(&stores[0]);
    assert_eq!(stores[0].count(&text(Text::contains("x stopab")))?, 2);
    let w = testing::walks(&stores[0]);
    assert_eq!((&w[..6], w[18]), (&[12, 0, 0, 0, 0, 2][..], 2), "W has words only in segment 4's input: its kept words, no walk");
    testing::scan_search(&stores[0], false);
    // No room for the kept words: the count goes on, and today's query answers the own text (it walks again,
    // counted). The answer is the same.
    let was = testing::search_budget(&stores[0], 64);
    testing::walks(&stores[0]);
    assert_eq!(stores[0].count(&text(Text::contains("x stopab")))?, 2);
    let w = testing::walks(&stores[0]);
    // 4 cells counted (8 own walks) and kept nothing; today's query then walks owner 1's output and segment 4's input
    // again (owners 2 and 3 have no word for `stopab.*`: no answer, no second walk), and the 4 fields with no piece.
    assert_eq!((w[0], w[2], w[4], w[5]), (8, 12, 4, 0), "{w:?}");
    testing::search_budget(&stores[0], was);
    // The targets deleted: segment 4's input keeps its recipe and has no live text with a pointer (no candidate);
    // its own text is still answered from the kept words. The owners' segments are gone (all their spans deleted).
    for st in &stores {
        st.delete_trace("t")?;
        st.commit()?;
    }
    testing::walks(&stores[0]);
    assert_eq!(stores[0].count(&text(Text::contains("x stopab")))?, 0);
    let w = testing::walks(&stores[0]);
    assert_eq!((&w[..6], w[18], w[9]), (&[2, 0, 2, 0, 0, 0][..], 2, 1), "one segment: its input by its cell (answered fast), its output by today's query");
    close(stores, dirs)
}

/// The kept list of the words that only W has (D712) is made by a stream of the whole of W. A pattern whose pieces
/// all have a start (a `prefix`) never makes it (D717): its count walks the words of W with each start, as before
/// D712. A piece that is open on its left (a `contains`) makes the list, and a `prefix` after it takes it.
/// (count, walks of W, counts with the kept list; `words`: the kept lists that are alive.)
#[test]
fn a_prefix_makes_no_kept_list_of_w() -> Result<()> {
    let (stores, dirs, _) = fixture("cold", 0)?;
    let st = &stores[0];
    let words = || testing::state_parts(st).iter().filter(|p| p.0 == "words").count();
    assert_eq!(words(), 0, "the list of the parts starts here");
    let count = |t: Text| -> Result<(u64, u64, u64)> {
        testing::walks(st);
        let n = st.count(&text(t))?;
        let w = testing::walks(st);
        Ok((n, w[1], w[18]))
    };
    // The first text search of the store. Only segment 4's input has W: walked for each of the two patterns.
    assert_eq!(count(Text::prefix("stopab k1a"))?, (0, 2, 0), "a `prefix` first: W walked by its starts");
    assert_eq!(words(), 0, "a `prefix` made the kept list of W");
    assert_eq!(count(Text::contains("x stopab"))?, (2, 0, 2), "a piece that is open on its left: the kept list");
    assert_eq!(words(), 1);
    assert_eq!(count(Text::prefix("stopab k1a"))?, (0, 0, 2), "the list is there: the `prefix` takes it");
    close(stores, dirs)
}

/// D320 (as revised after the reviews of 733a698 and 7c048d4): the scorer of a text condition holds deleted
/// documents that Tantivy's lists keep (pieces off) and a store with pieces cannot (a deleted text with a pointer is
/// not put together: its owners may be gone). Where Tantivy's Boolean tree decides to go on by such documents (an AND
/// after a condition that only deleted documents match, a NOT around one), the two modes may reach different later
/// conditions, so a refusal of the word limit may differ, in EITHER direction, until a merge drops the deleted
/// documents. The policy, checked for each case: a refusal is the public message of the limit; an answer of either
/// mode is the answer over the live documents (`live`); where both answer, they are equal. The problems, as lines.
fn policy(name: &str, on: &std::result::Result<u64, String>, off: &std::result::Result<u64, String>, live: u64) -> Vec<String> {
    let limit = Err(format!("invalid query: {LIMIT}"));
    let mut bad = Vec::new();
    for (mode, x) in [("pieces on", on), ("pieces off", off)] {
        match x {
            Err(_) if *x != limit => bad.push(format!("{name}: {mode} gives another error: {x:?}")),
            Ok(n) if *n != live => bad.push(format!("{name}: {mode} answers {n}, the live documents {live}")),
            _ => {}
        }
    }
    if on.is_ok() && off.is_ok() && on != off {
        bad.push(format!("{name}: both answer, {on:?} and {off:?}"));
    }
    bad
}

/// The review of 733a698 (finding 1, its hand layout): the owners and the targets deleted, the plain span alive.
/// A (`k2a5459x stopa`) is matched by the deleted target 2 only, through its pointer; B (`x stop`) is over the limit
/// in segment 4. Pieces off reaches B through A's deleted match and refuses; the store with pieces does not reach
/// it, and its answer is the live one (the plain span). A deleted match in an OWN text (the plain span deleted, A2
/// `lain k1a0`) keeps the control's way: both refuse.
#[test]
fn deleted_matches_and_the_refusal() -> Result<()> {
    let (stores, dirs, _) = fixture("deleted", 0)?;
    for st in &stores {
        st.delete_trace("t")?;
        st.commit()?;
    }
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    let (a, b) = (text(Text::contains("k2a5459x stopa")), text(Text::contains("x stop")));
    let and = Filter { and: vec![a.clone(), b.clone()], ..Default::default() };
    let cases = [
        ("alone", a.clone(), Ok(0), Ok(0), 0),
        ("and", and.clone(), Ok(0), Err(()), 0),
        ("or", Filter { or: Some(vec![a.clone(), b.clone()]), ..Default::default() }, Err(()), Err(()), 0),
        ("not-and", Filter { not: Some(Box::new(and.clone())), ..Default::default() }, Ok(1), Err(()), 1),
    ];
    let mut bad = Vec::new();
    let run = |f: &Filter| -> [std::result::Result<u64, String>; 2] { std::array::from_fn(|i| stores[i].count(f).map_err(|e| e.to_string())) };
    for (name, f, want_on, want_off, live) in cases {
        let [on, off] = run(&f);
        bad.extend(policy(name, &on, &off, live));
        if on.as_ref().map_err(|_| ()) != want_on.as_ref().map_err(|_: &()| ()).map(|n: &u64| n) || off.is_ok() != want_off.is_ok() {
            bad.push(format!("{name}: {on:?} {off:?}, want {want_on:?} {want_off:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    close(stores, dirs)?;
    // A deleted match in an OWN text (the plain span deleted, the targets alive): the own answer keeps deleted
    // documents, as Tantivy's lists do, so both reach B and refuse.
    let (stores, dirs, _) = fixture("deleted-own", 0)?;
    for st in &stores {
        st.delete_trace("p")?;
        st.commit()?;
    }
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    let own_and = Filter { and: vec![text(Text::contains("lain k1a0")), b.clone()], ..Default::default() };
    let [on, off]: [std::result::Result<u64, String>; 2] = std::array::from_fn(|i| stores[i].count(&own_and).map_err(|e| e.to_string()));
    let mut bad = policy("own-and", &on, &off, 0);
    if on.is_ok() || off.is_ok() {
        bad.push(format!("own-and: both must refuse: {on:?} {off:?}"));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    close(stores, dirs)
}

/// The review of 733a698 (finding 1, the real writer): three owners in three commits, then three targets that
/// repeat their outputs (pointers) and a survivor in one commit; trace `t` deleted. `NOT(A AND B)` with A of two
/// pointer-only words of target 1 and B over the limit: by count, sums and a delete by filter, pieces off refuses
/// and the store with pieces answers the live answer (the survivor), as D320 says.
#[test]
fn deleted_pointer_matches_by_the_real_writer() -> Result<()> {
    let dirs = [dir("deleted-real-on"), dir("deleted-real-off")];
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
    let outs: Vec<String> = (0..3).map(|k| family(&format!("k{k}a"), 6_000, "x")).collect();
    for (k, o) in outs.iter().enumerate() {
        for st in &stores {
            st.write(vec![sp("t", &format!("owner{k}"), 1_000 + k as i64, "owner", "hello", o)])?;
            st.commit()?;
        }
    }
    let mut targets: Vec<Span> = outs.iter().enumerate().map(|(k, o)| sp("t", &format!("target{k}"), 2_000 + k as i64, "target", &format!("{o}stop"), "bye")).collect();
    targets.push(sp("survivor", "plain", 2_010, "plain", "unrelated", "bye"));
    for st in &stores {
        st.write(targets.clone())?;
        st.commit()?;
    }
    let rows = testing::pieces_of(&stores[0])?;
    let w = &rows.iter().find(|s| s.span_id == "target1").expect("target 1").texts[0].words;
    let k = (0..5_999).find(|k| w.contains(&format!("k1a{k}x")) && w.contains(&format!("k1a{}x", k + 1))).expect("two pointer-only words that follow each other");
    let needle = format!("k1a{k}x k1a{}x", k + 1);
    for st in &stores {
        st.delete_trace("t")?;
        st.commit()?;
    }
    assert_eq!(segments(&stores[0])?, vec![[1, 3]]);
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    let f = Filter { not: Some(Box::new(Filter { and: vec![text(Text::contains(&needle)), text(Text::contains("x stop"))], ..Default::default() })), ..Default::default() };
    let count: Vec<_> = stores.iter().map(|st| st.count(&f).map_err(|e| e.to_string())).collect();
    let sums: Vec<_> = stores
        .iter()
        .map(|st| st.aggregate_query(&AggregateQuery { filter: f.clone(), group_by: GroupBy::Field(StrField::Kind), metrics: vec![Metric::TotalTokens], ..Default::default() }).map(|r| r.len() as u64).map_err(|e| e.to_string()))
        .collect();
    let del = DeleteTraces::Filter(TraceFilter { any_span: vec![f.clone()], ..Default::default() });
    // The control's refused delete fails its writer (D322, OPEN): it is the last call on that store.
    let deleted: Vec<_> = stores.iter().map(|st| st.delete_traces(&del).map(|r| r.traces_deleted as u64).map_err(|e| e.to_string())).collect();
    let left = stores[0].count(&Filter::default());
    let mut bad = Vec::new();
    bad.extend(policy("count", &count[0], &count[1], 1));
    bad.extend(policy("sums (groups)", &sums[0], &sums[1], 1));
    bad.extend(policy("delete (traces)", &deleted[0], &deleted[1], 1));
    if count[1].is_ok() || sums[1].is_ok() || deleted[1].is_ok() {
        bad.push(format!("pieces off must refuse all three: {count:?} {sums:?} {deleted:?}"));
    }
    if left.as_ref().ok() != Some(&0) {
        bad.push(format!("the survivor deleted, nothing live is left: {left:?}"));
    }
    for st in stores {
        let _ = st.close();
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    Ok(())
}

/// A review of bae66db7. An empty answer of a phrase in a text field was Tantivy's `EmptyScorer`. Tantivy takes that
/// one out of the OR of the two text fields, so the scorer of the other field stood alone: Tantivy's own phrase
/// scorer where that field has no piece. Asked for a row with all the words and no phrase, it names the next row (a
/// lower bound); a union names the next match, or the end. So an AND went on to a later condition over the word
/// limit, and the store with pieces refused a query that pieces off answers, with no delete (D718: the answer of a
/// field is never `EmptyScorer`).
#[test]
fn an_empty_phrase_answer_reaches_no_later_condition() -> Result<()> {
    let dirs = [dir("empty-phrase-on"), dir("empty-phrase-off")];
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
    let outs: Vec<String> = (0..3).map(|k| family(&format!("k{k}a"), 6_000, "x")).collect();
    for (k, o) in outs.iter().enumerate() {
        for st in &stores {
            st.write(vec![sp("t", &format!("owner{k}"), 1_000 + k as i64, "owner", "hello", o)])?;
            st.commit()?;
        }
    }
    // One segment. The targets: their inputs are pointers (a recipe; 18,000 words that end with `x`: `x stop` is
    // over the limit there). `first` has the phrase in its output. `second` has both words in its output, apart,
    // and in its input, turned: the input has the words and no phrase.
    let mut spans: Vec<Span> = outs.iter().enumerate().map(|(k, o)| sp("t", &format!("target{k}"), 2_000 + k as i64, "target", &format!("{o}stop"), "bye")).collect();
    spans.push(sp("u", "first", 2_010, "plain", "unrelated", "alpha beta"));
    spans.push(sp("v", "second", 2_011, "picked", "beta alpha", "beta gap alpha"));
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
    }
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    let (phrase, over) = (text(Text::phrase("alpha beta")), text(Text::contains("x stop")));
    let picked = Filter { user_id: Some("picked".into()), ..Default::default() };
    let cases = [
        ("key, and[phrase, over]", Filter { user_id: Some("picked".into()), and: vec![phrase.clone(), over.clone()], ..Default::default() }),
        ("key, phrase, and[over]", Filter { user_id: Some("picked".into()), text: Some(Text::phrase("alpha beta")), and: vec![over.clone()], ..Default::default() }),
        ("and[key, phrase, over]", Filter { and: vec![picked.clone(), phrase.clone(), over.clone()], ..Default::default() }),
    ];
    let (mut bad, mut answered) = (Vec::new(), 0);
    for (name, f) in cases {
        let [on, off]: [std::result::Result<u64, String>; 2] = std::array::from_fn(|i| stores[i].count(&f).map_err(|e| e.to_string()));
        bad.extend(policy(name, &on, &off, 0));
        if off.is_ok() {
            answered += 1;
            if on.is_err() {
                bad.push(format!("{name}: pieces off answers {off:?}, the store with pieces refuses"));
            }
        }
    }
    assert_eq!(stores[0].count(&phrase)?, 1, "the phrase alone");
    assert!(stores.iter().all(|st| st.count(&over).is_err()), "`x stop` alone is over the limit in both");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(answered > 0, "no case that pieces off answers: the test shows nothing");
    Ok(())
}

/// A KNOWN LIMIT, held here so that a change of it is seen (F215, ANU-81; the same on main before the phrase work).
/// With no delete, an AND of a key, a phrase and a `contains` over the word limit: pieces off refuses, and the store
/// with pieces answers 0, in two cases. (1) No input of the segment has a word of the phrase: with pieces off
/// Tantivy gives no scorer for the input, the phrase scorer of the output stands alone and names a lower bound for
/// the row of the key, so the AND goes on to the `contains`. (2) The phrase has a match in the input. The store with
/// pieces answers each field with a list or bits, which name the next match.
#[test]
fn a_refusal_that_only_pieces_off_gives_with_no_delete() -> Result<()> {
    // 8,193 words that start and end with `x`: `x x` counts each for both of its pieces, 16,386 words.
    let body = family("x", 8_193, "x");
    let cases = [
        ("no word of the phrase in an input", [(body.clone(), "left right"), (body.clone(), "left away right")]),
        ("a match of the phrase in an input", [(format!("left right {body}"), ""), (format!("left away right {body}"), "")]),
    ];
    let mut bad = Vec::new();
    for (i, (name, texts)) in cases.into_iter().enumerate() {
        let dirs = [dir(&format!("off-only-{i}-on")), dir(&format!("off-only-{i}-off"))];
        let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
        let spans: Vec<Span> = texts.iter().zip(["skip", "select"]).enumerate().map(|(k, ((input, output), user))| sp("t", user, 1_000 + k as i64, user, input, output)).collect();
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
        assert!(testing::pieces_of(&stores[0])?.iter().any(|r| r.texts[0].has_recipe), "{name}: the second input points to the first");
        let f = Filter { user_id: Some("select".into()), text: Some(Text::contains("x x")), and: vec![text(Text::phrase("left right"))], ..Default::default() };
        let [on, off]: [std::result::Result<u64, String>; 2] = std::array::from_fn(|i| stores[i].count(&f).map_err(|e| e.to_string()));
        bad.extend(policy(name, &on, &off, 0));
        if on != Ok(0) || off.is_ok() {
            bad.push(format!("{name}: pieces on {on:?}, pieces off {off:?}; the known limit is Ok(0) and a refusal"));
        }
        for st in stores {
            st.close()?;
        }
        for d in dirs {
            std::fs::remove_dir_all(d)?;
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    Ok(())
}

/// The review of 7c048d4 (lead 1): D320's "never refuses where pieces off answers" does not hold through NOT. A
/// deleted text with a pointer is in A with pieces off (Tantivy's lists keep it) and out of A with pieces on (the
/// scan reads live texts only), so `NOT(A)` has it with pieces on only, and an AND after it reaches B there. Layout:
/// an owner whose output has 16,400 words that end with `x` (segment 1); the plain span P (its input has A and
/// `stop`) and the target T (its input points to the owner's piece) in segment 2; trace `t` deleted (the owner's
/// segment goes, T stays as a deleted document of segment 2). With `NOT(A)` first, pieces off finds no document for
/// it in segment 2 and stops; pieces on reaches B (`x stop`, over the limit on own words and W) and refuses. Every
/// answer (count, list, sums, a delete by filter) is the live answer in both modes.
#[test]
fn not_through_deleted_pointer_matches() -> Result<()> {
    let (stores, dirs) = two("not")?;
    let owner = family("k1a", 16_400, "x");
    put(&stores, vec![(sp("t", "owner", 1_000, "owner", "hello", &owner), at(1, own(1, &owner)))])?;
    let p = sp("p", "plain", 2_000, "plain", "zeta k1a0x k1a1x stop", "bye");
    let t = sp("t", "target", 2_001, "target", &owner, "bye");
    put(&stores, vec![(p, [None, None]), (t, at(0, points(1, &owner)))])?;
    for st in &stores {
        st.delete_trace("t")?;
        st.commit()?;
    }
    assert_eq!(segments(&stores[0])?, vec![[1, 1]], "one segment: the plain span alive, the target deleted");
    assert_eq!(segments(&stores[0])?, segments(&stores[1])?);
    let a = text(Text::contains("1a0x k1a1"));
    let not_a = Filter { not: Some(Box::new(a.clone())), ..Default::default() };
    let (b, legal) = (text(Text::contains("x stop")), text(Text::contains("eta k1a0")));
    let and = |x: &Filter, y: &Filter| Filter { and: vec![x.clone(), y.clone()], ..Default::default() };
    let count = |f: &Filter| -> [std::result::Result<u64, String>; 2] { std::array::from_fn(|i| stores[i].count(f).map_err(|e| e.to_string())) };
    let mut bad = Vec::new();
    // The refusal: NOT(A) first, then B. Pieces on refuses, pieces off answers 0 (the live answer is 0: P has A).
    let [on, off] = count(&and(&not_a, &b));
    bad.extend(policy("not(a) and b", &on, &off, 0));
    if !(on.is_err() && off == Ok(0)) {
        bad.push(format!("not(a) and b: expected pieces on to refuse and pieces off to answer 0: {on:?} {off:?}"));
    }
    // B first: both reach it and refuse.
    let [on, off] = count(&and(&b, &not_a));
    if on.is_ok() || off.is_ok() {
        bad.push(format!("b and not(a): both must refuse: {on:?} {off:?}"));
    }
    // Answers, by every call, with a legal B: the live answer in both modes (the deleted T is never an answer).
    for (name, f, live) in [("not(a)", not_a.clone(), 0u64), ("not(a) and legal", and(&not_a, &legal), 0), ("legal and not(a)", and(&legal, &not_a), 0), ("not(legal)", Filter { not: Some(Box::new(legal.clone())), ..Default::default() }, 0), ("a", a.clone(), 1)] {
        let [on, off] = count(&f);
        let lists: Vec<_> = stores.iter().map(|st| st.search(&f, Sort::Newest, 100).map(|v| v.len() as u64).map_err(|e| e.to_string())).collect();
        let sums: Vec<_> = stores
            .iter()
            .map(|st| st.aggregate_query(&AggregateQuery { filter: f.clone(), group_by: GroupBy::Field(StrField::Kind), metrics: vec![Metric::TotalTokens], ..Default::default() }).map(|r| r.len() as u64).map_err(|e| e.to_string()))
            .collect();
        for (what, x, y, want) in [("count", &on, &off, live), ("list", &lists[0], &lists[1], live), ("sums (groups)", &sums[0], &sums[1], u64::from(live > 0))] {
            if *x != Ok(want) || *y != Ok(want) {
                bad.push(format!("{name}, {what}: {x:?} with pieces, {y:?} without, the live answer {want}"));
            }
        }
    }
    // A delete by filter of NOT(A) AND legal: no live span matches, nothing is deleted in either mode.
    let del = DeleteTraces::Filter(TraceFilter { any_span: vec![and(&not_a, &legal)], ..Default::default() });
    let deleted: Vec<_> = stores.iter().map(|st| st.delete_traces(&del).map(|r| r.traces_deleted as u64).map_err(|e| e.to_string())).collect();
    if deleted != vec![Ok(0), Ok(0)] {
        bad.push(format!("delete by filter: {deleted:?}"));
    }
    close(stores, dirs)?;
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    Ok(())
}


/// D324's cap and lowercasing (fixed 2026-12-05): a word is cut at 256 bytes BEFORE it is lowercased, and `Ⱥ` (2
/// bytes) lowercases to `ⱥ` (3; our tokenizer folds `İ` to `i` first, so not `İ`): a word of 127 `Ⱥ` and one letter is
/// 255 bytes when cut and 382 in the word list. A
/// segment whose own words of the input are that one word: a `contains` that may start anywhere walks all its 382
/// letters. It must answer as pieces off (the cap was 256 letters a word: the walk stopped with an error).
#[test]
fn the_cap_never_stops_a_long_lowercased_word() -> Result<()> {
    let (stores, dirs) = two("cap-lower")?;
    let owner = family("k1a", 20, "x");
    put(&stores, vec![(sp("t", "owner", 1_000, "owner", "hello", &owner), at(1, own(1, &owner)))])?;
    let long = format!("{}a", "\u{23a}".repeat(127));
    assert_eq!((long.len(), long.to_lowercase().len()), (255, 382));
    let target = format!("{owner}{long}");
    let layout = HandText { first: 10, pieces: vec![HandPiece::Pointer(1, owner.len()), HandPiece::Own(long.len())] };
    put(&stores, vec![(sp("t", "target", 2_000, "target", &target, "bye"), at(0, layout))])?;
    let rows = testing::letters(&stores[0])?;
    assert!(rows.iter().any(|r| r[4] == 1 && r[2] == 382), "a field with a recipe whose own list is the one long word: {rows:?}");
    let mut bad = Vec::new();
    for t in [Text::contains("ab cd"), Text::contains("x \u{23a}\u{23a}"), Text::prefix(&format!("k1a19x {}", "\u{23a}".repeat(3)))] {
        let f = text(t.clone());
        let got: Vec<_> = stores.iter().map(|s| answer(s, &f)).collect();
        if got[0] != got[1] {
            bad.push(format!("{t:?}: {} with pieces, {} without", got[0], got[1]));
        }
    }
    close(stores, dirs)?;
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    Ok(())
}

/// The review of 7c048d4 (lead 3): the own answer from the kept words (a field with a recipe and no live text with a
/// pointer: the targets deleted) stays counted while its scorer lives.
#[test]
fn the_own_answer_keeps_its_reservation_while_its_scorer_lives() -> Result<()> {
    let (stores, dirs, _) = fixture("held", 0)?;
    for st in &stores {
        st.delete_trace("t")?;
        st.commit()?;
    }
    let f = text(Text::contains("k1a5x k1a6"));
    let want = stores[1].count(&f)?;
    assert_eq!((stores[0].count(&f)?, want), (1, 1), "the plain span");
    let hold = std::sync::Arc::new(testing::Hold::default());
    testing::fast_hold(&stores[0], hold.clone());
    let st = std::sync::Arc::new(stores);
    let (st2, f2) = (st.clone(), f.clone());
    let t = std::thread::spawn(move || st2[0].count(&f2).unwrap());
    let start = std::time::Instant::now();
    while !hold.waiting.load(std::sync::atomic::Ordering::Relaxed) {
        assert!(start.elapsed() < std::time::Duration::from_secs(60), "the scorer of the own answer was never held");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let held = testing::state_used(&st[0]);
    hold.release.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(t.join().unwrap(), want);
    let after = testing::state_used(&st[0]);
    assert!(held >= after + 64, "the own answer is not counted while its scorer lives: {held} bytes held, {after} after");
    let stores = std::sync::Arc::try_unwrap(st).unwrap_or_else(|_| panic!("one owner"));
    close(stores, dirs)
}
