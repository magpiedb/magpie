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

/// A delete by filter runs its query on the writer thread: the same error as the control's (the delete is refused
/// there, and the writer of both stores fails by the same message).
#[test]
fn a_delete_by_filter_gives_the_error_of_the_limit() -> Result<()> {
    let (stores, dirs, _) = fixture("delete", 0)?;
    let gone = DeleteTraces::Filter(TraceFilter { any_span: vec![text(Text::contains("x stop"))], ..Default::default() });
    let got: Vec<String> = stores.iter().map(|st| format!("{:?}", st.delete_traces(&gone))).collect();
    assert_eq!(got[0], got[1]);
    assert!(got[1].contains("more than 16384 different words"), "{}", got[1]);
    for st in stores {
        let _ = st.close(); // a writer that failed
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

/// OPEN, NOT FIXED (F81): a delete by filter is put in the write log BEFORE the writer runs its query. A query that
/// is refused for the word limit then fails the writer (no write is taken after it), and the next open replays the
/// record and is refused by the same error: the store does not open. Pieces off too (the main branch has it). Run
/// with `--ignored`: it fails today.
#[test]
#[ignore]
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

/// Not a test: the cost of the word limit on a real store (gate 5 step 1, F81), a DIRECTION (rough clocks of a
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
        let (on_ms, off_ms) = (ms(&mut || drop(on.count(&f))), ms(&mut || drop(off.count(&f))));
        let row = serde_json::json!({
            "query": format!("{t:?}"), "answer": format!("{a:?}"), "fields_asked": cost[0], "legal": cost[1], "empty": cost[2], "refused": cost[3],
            "limit_ms": v_ms, "count_on_ms": on_ms, "count_off_ms": off_ms,
        });
        println!("{row}");
        rows.push(row);
    }
    if let Ok(out) = std::env::var("LIMIT_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&rows).unwrap())?;
    }
    Ok(())
}
