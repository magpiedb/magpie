//! Reads through owners (ANU-72 build step 3, change 3b-1; docs/DESIGN-PIECES.md 5.1 to 5.3), against stores whose
//! documents are laid out by hand (`testing::BY_HAND`, a test feature that the tests of this crate turn on): texts
//! with pointers to pieces that other spans of the trace and hour own, gaps, stitches, words fields, stored
//! previews. No writer of the product makes a pointer yet (change 3b-2).
//!
//! THE RULE OF THESE TESTS: a control store gets the same spans written as the store writes them (whole texts), and
//! every read of the two is the same. The store that is laid out by hand reads its texts through the resolver of
//! owners (owners.rs); the counts of the resolver (`testing::owner_counts`) say how.

use magpiedb::testing::{HandPiece, HandText};
use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-owners-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, pieces: false, ..Default::default() }
}

/// A piece of a text laid out by hand: its words, and the number of the piece it points to (None: its own).
type Pc<'a> = (Option<u64>, &'a str);

/// A text made of pieces, and its layout: the own pieces take the numbers from `first` on; `end`: its end bytes.
fn lay(first: u64, pieces: &[Pc], end: &str) -> (String, HandText) {
    let mut text = String::new();
    let mut layout = HandText { first, pieces: Vec::new() };
    for (to, words) in pieces {
        text.push_str(words);
        layout.pieces.push(match to {
            None => HandPiece::Own(words.len()),
            Some(n) => HandPiece::Pointer(*n, words.len()),
        });
    }
    text.push_str(end);
    (text, layout)
}

/// A span with texts that may be laid out by hand.
#[derive(Clone)]
struct Hand {
    span: Span,
    layout: [Option<HandText>; 2],
}

fn hand(trace: &str, id: &str, at: i64, input: Option<(String, HandText)>, output: Option<(String, HandText)>) -> Hand {
    let mut span = Span::new(trace, id, "model_generation", at);
    span.ended_at = Some(at + 5);
    let mut layout = [None, None];
    if let Some((t, l)) = input {
        (span.input, layout[0]) = (t, Some(l));
    }
    if let Some((t, l)) = output {
        (span.output, layout[1]) = (t, Some(l));
    }
    Hand { span, layout }
}

/// The same span, with a short text of its own in the field that has no layout (written whole: one value, no piece).
fn with_plain(mut h: Hand, which: usize, text: &str) -> Hand {
    assert!(h.layout[which].is_none());
    *[&mut h.span.input, &mut h.span.output][which] = text.to_string();
    h
}

fn plain(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Hand {
    let mut span = Span::new(trace, id, "tool_call", at);
    (span.input, span.output, span.ended_at) = (input.to_string(), output.to_string(), Some(at + 5));
    Hand { span, layout: [None, None] }
}

/// Writes the spans; with `by_hand`, their documents get the layouts (on this thread, taken by this write).
fn put(st: &Store, spans: &[Hand], by_hand: bool, upsert: bool) -> Result<()> {
    if by_hand {
        testing::BY_HAND.with_borrow_mut(|m| {
            for h in spans.iter().filter(|h| h.layout.iter().any(Option::is_some)) {
                m.entry((h.span.trace_id.clone(), h.span.span_id.clone())).or_default().push_back(h.layout.clone());
            }
        });
    }
    let all: Vec<Span> = spans.iter().map(|h| h.span.clone()).collect();
    match upsert {
        true => st.upsert(all)?,
        false => st.write(all)?,
    };
    assert!(testing::BY_HAND.with_borrow(|m| m.is_empty()), "every layout was taken");
    Ok(())
}

/// A store laid out by hand and its control store (whole texts), each opened with `opts` (`manual`: `Options::pieces` off).
fn two(tag: &str, opts: &Options) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-hand")), dir(&format!("{tag}-control"))];
    Ok(([Store::open(&dirs[0], opts.clone())?, Store::open(&dirs[1], opts.clone())?], dirs))
}

/// The pieces of the fixture. Each ends with a space, so that the words of two pieces stay apart.
const A: &str = "alpha apple anchor ";
const B: &str = "bravo banana bridge ";
const C: &str = "charlie cherry castle ";
const D: &str = "delta date dune ";
const HOUR: i64 = 3_600_000;

/// Words of made-up letters, so that a text is long: `n` words, each with the tag.
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}{i} ")).collect()
}

/// The batches of the fixture: three commits, so owners and pointers are in other segments. Trace t, hour 0:
/// - O owns A B C (input, 100 to 102) and D (output, 103); its input has end bytes;
/// - P: A B (pointers) + an own piece + C (a pointer), end bytes; its output is D only (a text of pointers only);
/// - Q: an own piece, B, an own piece (a gap between two runs of own pieces); a plain short input;
/// - R: A B A from one owner (one owner, a piece twice);
/// - S: an input of its own, and an output that points to the pieces of that input (the span is its own owner);
/// - T: an own piece and a pointer to it, in one text;
/// - L: 190 characters of its own, then A: a pointer that starts inside the first 200 characters (a stored preview);
/// - M: 210 characters of its own, then B: no stored preview, the first 200 characters are its own;
/// - two copies of c (one start, `write` twice): the same own start, then C or B: the copy order needs the whole
///   texts (by its own values the two are the same).
/// Trace t, hour 1: O2 owns E (400), P2 points to it. Trace u, hour 0: U owns F (300), V points to it.
fn fixture() -> Vec<Vec<Hand>> {
    let long190 = words("ll", 60)[..190].to_string() + " ";
    let long210 = words("mm", 60)[..210].to_string() + " ";
    let e = "echo eagle elm ";
    let f = "foxtrot fig fern ";
    vec![
        vec![
            hand("t", "O", 1_000, Some(lay(100, &[(None, A), (None, B), (None, C)], "...\n")), Some(lay(103, &[(None, D)], ""))),
            hand("u", "U", 1_500, Some(lay(300, &[(None, f)], "")), None),
            hand("t", "O2", HOUR + 10, Some(lay(400, &[(None, e)], "")), None),
        ],
        vec![
            hand("t", "P", 2_000, Some(lay(200, &[(Some(100), A), (Some(101), B), (None, "papa pear "), (Some(102), C)], "!!")), Some(lay(201, &[(Some(103), D)], ""))),
            with_plain(hand("t", "Q", 2_100, None, Some(lay(210, &[(None, "quebec quince "), (Some(101), B), (None, "quiet quill ")], ""))), 0, "q in"),
            hand("t", "R", 2_200, Some(lay(220, &[(Some(100), A), (Some(101), B), (Some(100), A)], "")), None),
            hand("u", "V", 2_300, Some(lay(310, &[(None, "victor vine "), (Some(300), f)], "")), None),
            hand("t", "P2", HOUR + 20, None, Some(lay(410, &[(Some(400), e), (None, "papa two ")], ""))),
            plain("t", "plain", 2_400, "a plain input", "a plain output"),
        ],
        vec![
            hand("t", "S", 3_000, Some(lay(230, &[(None, "sierra sun "), (None, "salt sea ")], "")), Some(lay(232, &[(Some(231), "salt sea "), (Some(230), "sierra sun ")], ""))),
            hand("t", "T", 3_100, Some(lay(240, &[(None, "tango tea "), (Some(240), "tango tea ")], "")), None),
            hand("t", "L", 3_200, Some(lay(250, &[(None, &long190), (Some(100), A), (None, "lima ")], "")), None),
            hand("t", "M", 3_300, Some(lay(260, &[(None, &long210), (Some(101), B)], "")), None),
            hand("t", "c", 3_400, Some(lay(270, &[(None, "copy words "), (Some(102), C)], "")), None),
            hand("t", "c", 3_400, Some(lay(280, &[(None, "copy words "), (Some(101), B)], "")), None),
        ],
    ]
}

/// The lines of an export, sorted: copies with one start come in no promised order (D144).
fn lines(e: Export) -> Result<String> {
    let text: String = e.collect::<Result<_>>()?;
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    Ok(lines.join("\n"))
}

/// Every read that gives a text, each with a name: the export (all, and by trace; its lines sorted), `get_trace`,
/// `get_span`, pages with previews of several lengths, traces with previews.
fn reads(st: &Store) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let export = lines(st.export(&ExportQuery::default())?)?;
    let spans: Vec<Span> = export.lines().map(|l| serde_json::from_str(l).expect("an export line is a span")).collect();
    out.push(("export".into(), export));
    let mut traces: Vec<&str> = spans.iter().map(|s| s.trace_id.as_str()).collect();
    traces.sort_unstable();
    traces.dedup();
    for t in &traces {
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t)?)));
        let by_trace = ExportQuery { filter: Filter { trace_id: Some(t.to_string()), ..Default::default() } };
        out.push((format!("export of {t}"), lines(st.export(&by_trace)?)?));
        let one_hour = ExportQuery { filter: Filter { trace_id: Some(t.to_string()), from: Some(HOUR), ..Default::default() } };
        out.push((format!("export of {t} from hour 1"), lines(st.export(&one_hour)?)?));
    }
    for s in &spans {
        out.push((format!("get_span {} {}", s.trace_id, s.span_id), format!("{:?}", st.get_span(&s.trace_id, &s.span_id)?)));
    }
    for n in [0, 1, 5, 40, 190, 199, KEPT_PREVIEW_CHARS, KEPT_PREVIEW_CHARS + 1, 215, 1000] {
        for sort in [Sort::Oldest, Sort::Newest] {
            let page = st.search_query(&SearchQuery { limit: 1000, sort, preview_chars: Some(n), ..Default::default() })?;
            out.push((format!("search_query with {n} characters, {sort:?}"), format!("{page:?}")));
        }
        out.push((format!("find_traces with {n} characters"), format!("{:?}", st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(n), ..Default::default() })?)));
    }
    Ok(out)
}

/// Stops at the first read that differs, and shows a few bytes of it.
fn same_reads(when: &str, got: &[(String, String)], want: &[(String, String)]) {
    assert_eq!(got.iter().map(|r| &r.0).collect::<Vec<_>>(), want.iter().map(|r| &r.0).collect::<Vec<_>>(), "{when}: the reads");
    for ((name, a), (_, b)) in got.iter().zip(want) {
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(80)..(at + 80).min(t.len())]).to_string();
            panic!("{when}: `{name}` differs at byte {at} ({} and {} bytes): {:?} and {:?}", a.len(), b.len(), show(a), show(b));
        }
    }
}

/// The fixture in both stores, with a commit after each batch.
fn fill(stores: &[Store; 2]) -> Result<()> {
    for batch in fixture() {
        put(&stores[0], &batch, true, false)?;
        put(&stores[1], &batch, false, false)?;
        for st in stores {
            st.commit()?;
        }
    }
    Ok(())
}

/// The store laid out by hand has what the fixture says: pointers, a recipe only for a text with a pointer, a gap,
/// words of W, stitches, stored previews. Read from the index (`testing::pieces_of`), not from the writer.
#[test]
fn the_hand_writer_lays_out_what_it_is_given() -> Result<()> {
    let (stores, dirs) = two("layout", &manual())?;
    fill(&stores)?;
    let pieces = testing::pieces_of(&stores[0])?;
    let of = |id: &str| pieces.iter().find(|p| p.span_id == id).unwrap_or_else(|| panic!("no span {id}")).clone();
    let (o, p, q) = (of("O"), of("P"), of("Q"));
    assert_eq!((o.texts[0].own.clone(), o.texts[0].has_recipe, o.texts[0].end.as_str(), o.texts[1].own.clone()), (vec![100, 101, 102], false, "...\n", vec![103]));
    assert_eq!((p.pointers.clone(), p.texts[0].own.clone(), p.texts[0].recipe.clone(), p.texts[1].recipe.clone(), p.texts[1].values.clone()), (vec![100, 101, 102, 103], vec![200], vec![100, 101, 200, 102], vec![103], vec![]));
    assert_eq!(p.texts[0].values, vec![10], "one own piece: one value, no gap");
    assert_eq!((q.texts[1].values.clone(), q.texts[1].ends.iter().map(|e| e.1).collect::<Vec<_>>()), (vec![14, 0, 12], vec![true, false]), "a gap between two runs of own pieces");
    assert_eq!(p.texts[0].words, vec!["alpha", "anchor", "apple", "bravo", "banana", "bridge", "castle", "charlie", "cherry"].into_iter().map(String::from).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>());
    assert!(!p.texts[0].stitches.is_empty() && p.texts[0].preview.as_deref().is_some_and(|v| v.starts_with("alpha apple")), "{:?}", p.texts[0]);
    assert!(of("M").texts[0].preview.is_none() && of("L").texts[0].preview.is_some(), "a stored preview only when a pointer starts inside the first 200 characters");
    assert!(pieces.iter().all(|s| s.texts.iter().all(|t| t.has_recipe == (t.recipe != t.own))), "a recipe only for a text with a pointer");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// Every read call gives the whole texts: the store laid out by hand against its control store, after the
/// commits, and after a reopen (a read-only open too). The counts of the resolver: something was put together.
#[test]
fn every_read_gives_the_whole_texts() -> Result<()> {
    let (stores, dirs) = two("reads", &manual())?;
    fill(&stores)?;
    let want = reads(&stores[1])?;
    same_reads("after the commits", &reads(&stores[0])?, &want);
    let c = testing::owner_counts(&stores[0]);
    assert!(c[5] > 0 && c[3] > 0 && c[0] > 0, "the resolver put texts together: {c:?}");
    assert_eq!(testing::owner_counts(&stores[1]), [0; 6], "a store with no pointer makes no resolver");
    let [hand, control] = stores;
    hand.close()?;
    control.close()?;
    let read_only = Store::open(&dirs[0], Options { read_only: true, ..manual() })?;
    same_reads("a read-only open", &reads(&read_only)?, &want);
    drop(read_only);
    let hand = Store::open(&dirs[0], manual())?;
    same_reads("after a reopen", &reads(&hand)?, &want);
    hand.close()?;
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// A damaged store gives an ERROR, never a short text: a pointer to a piece that no span owns; a pointer to a piece
/// of another hour of the trace; a pointer to a piece of a document that is dead and not purged, and after a purge.
/// For `get_span`, `get_trace`, the export, a long preview.
#[test]
fn a_pointer_with_no_owner_is_an_error() -> Result<()> {
    let (stores, dirs) = two("damaged", &manual())?;
    fill(&stores)?;
    let st = &stores[0];
    put(
        st,
        &[
            hand("t", "nobody", 4_000, Some(lay(500, &[(None, "november "), (Some(999), "nothing here ")], "")), None),
            hand("t", "other-hour", 4_100, Some(lay(510, &[(Some(400), "echo eagle elm ")], "")), None),
            hand("u", "other-trace", 4_200, Some(lay(520, &[(Some(100), A)], "")), None),
        ],
        true,
        false,
    )?;
    st.commit()?;
    let damaged = |what: Result<String>, case: &str| match what {
        Ok(text) => panic!("{case}: a text with a piece that has no live owner was read: {text:?}"),
        Err(e) => assert!(e.to_string().contains("the store is damaged") && e.to_string().contains("has no live owner"), "{case}: {e}"),
    };
    for (trace, id) in [("t", "nobody"), ("t", "other-hour"), ("u", "other-trace")] {
        damaged(st.get_span(trace, id).map(|s| format!("{s:?}")), id);
        damaged(st.get_trace(trace).map(|s| format!("{s:?}")), id);
        let only = ExportQuery { filter: Filter { trace_id: Some(trace.into()), ..Default::default() } };
        damaged(st.export(&only).and_then(|e| e.collect::<Result<String>>()), id);
        let page = SearchQuery { filter: Filter { trace_id: Some(trace.into()), ..Default::default() }, limit: 100, preview_chars: Some(1000), ..Default::default() };
        damaged(st.search_query(&page).map(|p| format!("{p:?}")), id);
    }
    // A dead owner. Since change 3b-2 the writer protects a piece that a span points to: an `upsert` of its owner
    // makes the hour dirty, and the rebuild writes the pointers whole (row 2 of 3.7). So the damage is made as only a
    // writer by hand can: a span that owns a piece nobody points to is replaced (nothing to protect: no rebuild), and
    // in the same commit a span points to that piece of the now dead document. A store of its own with two commits
    // (two segments do not merge alone), so that the dead document stays until the purge.
    let d3 = dir("damaged-dead");
    let st3 = Store::open(&d3, manual())?;
    let fillers: Vec<Hand> = (0..5).map(|i| plain("t", &format!("f{i}"), 4_000 + i, "filler", "filler")).collect();
    put(&st3, &[vec![hand("t", "lonely", 4_300, Some(lay(600, &[(None, "lonely words here ")], "")), None)], fillers].concat(), true, false)?;
    st3.commit()?;
    put(&st3, &[plain("t", "lonely", 4_300, "a new input", "a new output")], false, true)?;
    put(&st3, &[hand("t", "late", 4_400, Some(lay(610, &[(Some(600), "lonely words here "), (None, "and more ")], "")), None)], true, false)?;
    st3.commit()?;
    assert!(st3.segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs > 0), "the old lonely is a dead document");
    assert_eq!(testing::rebuild_counts(&st3)[1], 0, "nothing pointed to the replaced text: no rebuild");
    damaged(st3.get_span("t", "late").map(|s| format!("{s:?}")), "a dead owner");
    damaged(st3.get_trace("t").map(|s| format!("{s:?}")), "a dead owner");
    st3.purge_deleted()?;
    damaged(st3.get_span("t", "late").map(|s| format!("{s:?}")), "a dead owner after a purge");
    st3.close()?;
    std::fs::remove_dir_all(&d3)?;
    let [a, b] = stores;
    a.close()?;
    b.close()?;
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// V7: one pointer run crosses many owners. A owns piece 1, B owns piece 2, P has the run [1, 2] (one value of
/// `r_in`), and P is first in the index. A cache of a few bytes: two owner documents are asked for and two are
/// read, and the text is right.
#[test]
fn one_pointer_run_crosses_many_owners() -> Result<()> {
    let (stores, dirs) = two("run", &manual())?;
    let spans = [
        hand("t", "P", 3_000, Some(lay(10, &[(Some(1), A), (Some(2), B)], "")), None),
        hand("t", "A", 1_000, Some(lay(1, &[(None, A)], "")), None),
        hand("t", "B", 2_000, Some(lay(2, &[(None, B)], "")), None),
    ];
    for (st, by_hand) in stores.iter().zip([true, false]) {
        put(st, &spans, by_hand, false)?;
        st.commit()?;
    }
    let p = testing::pieces_of(&stores[0])?.into_iter().find(|p| p.span_id == "P").expect("P");
    assert_eq!(p.texts[0].recipe, vec![1, 2]);
    testing::OWNER_CACHE.set(Some(4));
    let before = testing::owner_counts(&stores[0]);
    let got = stores[0].get_span("t", "P")?;
    testing::OWNER_CACHE.set(None);
    let c = testing::owner_counts(&stores[0]);
    assert_eq!(got, stores[1].get_span("t", "P")?);
    assert_eq!(got.map(|s| s.input), Some(format!("{A}{B}")));
    // [column visits, pointer pieces, owners asked for, owners read, bytes, texts]
    assert_eq!(std::array::from_fn::<u64, 6, _>(|i| c[i] - before[i]), [3, 2, 2, 2, (A.len() + B.len()) as u64, 1]);
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// N6: one text repeats pieces of one owner, [A, B, A], and the cache is smaller than one piece: one owner document
/// is read, and the text is right. The same with the default cache. And `get_span` of a span whose input and output
/// both point into one owner reads it once.
#[test]
fn one_text_repeats_one_owner_beyond_cache() -> Result<()> {
    let (stores, dirs) = two("repeat", &manual())?;
    fill(&stores)?;
    for cache in [Some(1), None] {
        testing::OWNER_CACHE.set(cache);
        for (id, read) in [("R", 1), ("P", 1)] {
            let before = testing::owner_counts(&stores[0]);
            let got = stores[0].get_span("t", id)?;
            let c = testing::owner_counts(&stores[0]);
            assert_eq!(got, stores[1].get_span("t", id)?, "{id}, cache {cache:?}");
            assert_eq!(c[3] - before[3], read, "{id}, cache {cache:?}: owner documents read");
        }
    }
    testing::OWNER_CACHE.set(None);
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The map of a trace and hour is made once for a resolver: `get_span` of a span with a pointer in both texts
/// visits the columns of each live document of its trace and hour once, and of no other (5.1). In the fixture,
/// trace t has 11 live documents in hour 0 and 2 in hour 1.
#[test]
fn the_columns_of_a_trace_hour_are_visited_once() -> Result<()> {
    let (stores, dirs) = two("visits", &manual())?;
    fill(&stores)?;
    for (id, visits) in [("P", 11), ("P2", 2), ("S", 0), ("T", 0), ("O", 0), ("plain", 0)] {
        let before = testing::owner_counts(&stores[0]);
        stores[0].get_span("t", id)?;
        assert_eq!(testing::owner_counts(&stores[0])[0] - before[0], visits, "{id}");
    }
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- the scan search over spans with a pointer

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

/// The answers of a query on the store laid out by hand, with the scan switch off (the scan answers the spans with
/// a pointer) and on (it answers every span with a recipe), must be the control's.
fn same_answers(hand: &Store, control: &Store, f: &Filter) -> std::result::Result<u64, String> {
    let want = control.count(f).map_err(|e| e.to_string());
    for on in [false, true] {
        testing::scan_search(hand, on);
        let got = hand.count(f).map_err(|e| e.to_string());
        testing::scan_search(hand, false);
        assert_eq!(got, want, "switch {on}: {f:?}");
    }
    want
}

/// The review's case with pointers: `refund policy` is the end of a piece of one owner and the start of a piece of
/// another, and P is made of the two pointers only. Found by `contains("fund pol")` and by `prefix("ref")`, not by
/// `prefix("fund")`. A span whose words field is empty (its own text has every word of its pointer piece) is still
/// a candidate of the scan. The answers of every call with a text condition are the control's.
#[test]
fn pointer_only_refund_policy() -> Result<()> {
    let (stores, dirs) = two("refund", &manual())?;
    let spans = vec![
        hand("t", "O1", 1_000, Some(lay(1, &[(None, "we read the refund ")], "")), None),
        hand("t", "O2", 1_100, Some(lay(2, &[(None, "policy of the shop ")], "")), None),
        hand("t", "P", 1_200, Some(lay(10, &[(Some(1), "we read the refund "), (Some(2), "policy of the shop ")], "")), None),
        hand("t", "P2", 1_300, None, Some(lay(20, &[(Some(2), "policy of the shop "), (Some(1), "we read the refund ")], ""))),
        // its own text has every word of the pointer piece: its words field is empty
        hand("t", "W", 1_400, Some(lay(30, &[(None, "the refund we read "), (Some(1), "we read the refund ")], "")), None),
        plain("t", "other", 1_500, "the refunded policies", "refund"),
    ];
    for (st, by_hand) in stores.iter().zip([true, false]) {
        put(st, &spans, by_hand, false)?;
        st.commit()?;
    }
    let w = testing::pieces_of(&stores[0])?.into_iter().find(|p| p.span_id == "W").expect("W");
    assert!(w.texts[0].words.is_empty() && w.texts[0].has_recipe, "W has a pointer and an empty words field: {:?}", w.texts[0]);
    let count = |t: Text| same_answers(&stores[0], &stores[1], &text(t)).unwrap();
    assert_eq!(count(Text::contains("fund pol")), 1, "P");
    assert_eq!(count(Text::prefix("ref")), 5, "every span with a word that starts with ref");
    assert_eq!(count(Text::prefix("fund")), 0);
    assert_eq!(count(Text::phrase("refund policy")), 1);
    assert_eq!(count(Text::phrase("read the refund")), 4, "O1, P, P2, W (in its pointer piece only)");
    assert_eq!(count(Text::phrase("shop we read")), 1, "P2, over the seam of two pointers");
    assert_eq!(count(Text::words("policy refund")), 2, "P, P2");
    let read = testing::scan_read(&stores[0]);
    assert!(read[0] > 0, "the scan read the texts with a pointer");
    // every call with a text condition
    let f = text(Text::contains("fund pol"));
    let calls = |st: &Store| -> Result<Vec<String>> {
        Ok(vec![
            format!("{:?}", st.search_query(&SearchQuery { filter: f.clone(), limit: 10, preview_chars: Some(300), ..Default::default() })?),
            format!("{:?}", st.find_traces(&TraceQuery { filter: TraceFilter { any_span: vec![f.clone()], ..Default::default() }, limit: 10, ..Default::default() })?),
            lines(st.export(&ExportQuery { filter: f.clone() })?)?,
        ])
    };
    assert_eq!(calls(&stores[0])?, calls(&stores[1])?);
    assert_eq!(testing::scan_turns(&stores[0])[1], 0, "no scan waited: nothing else ran");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The tokenizer gives two words at one position for a word after a JSON escape (`\nRefund`: `nrefund` and
/// `refund`). A query with such an escape asks for both at that place. With the escape in a pointer piece, and over
/// the seam of two pointers: the answers of the store laid out by hand are the control's, by both modes.
#[test]
fn escape_variants_at_one_position() -> Result<()> {
    let (stores, dirs) = two("escape", &manual())?;
    let (a, b) = (r#"{"a":"x\nRefund "#, r#"policy\n été","b":"\nwordAb"} "#);
    let spans = vec![
        hand("t", "O", 1_000, Some(lay(1, &[(None, a), (None, b)], "")), None),
        hand("t", "P", 1_100, Some(lay(10, &[(None, "the start "), (Some(1), a), (Some(2), b)], "")), None),
        hand("t", "Q", 1_200, None, Some(lay(20, &[(Some(2), b), (None, r#"x\tRefund "#)], ""))),
    ];
    for (st, by_hand) in stores.iter().zip([true, false]) {
        put(st, &spans, by_hand, false)?;
        st.commit()?;
    }
    let queries = [
        Text::phrase(r"x\nRefund policy"),
        Text::phrase(r#""a":"x\nRefund policy\\n été""#),
        Text::phrase("x refund policy"),
        Text::phrase("x nrefund policy"),
        Text::phrase(r"the\nRefund policy"),
        Text::phrase(r"start a x\nRefund"),
        Text::contains(r"x\nRefund pol"),
        Text::contains(r"\nRefund policy\\n é"),
        Text::prefix(r"x\nRef"),
        Text::prefix(r"a x\nRefund policy n ét"),
        Text::words(r"\nRefund été \nwordAb"),
        Text::phrase(r"n t n nwordAb"),
        Text::prefix(r"\tRefund"),
        Text::phrase(r"b nwordAb x\tRefund"),
    ];
    let mut found = 0;
    for t in queries {
        found += same_answers(&stores[0], &stores[1], &text(t.clone())).map_err(|e| Error::InvalidQuery(format!("{t:?}: {e}")))?;
    }
    assert!(found > 10, "{found}");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// A text of exactly `bytes` bytes of made-up words, ending with a space.
fn sized(tag: &str, bytes: usize) -> String {
    let mut t = words(tag, bytes);
    t.truncate(bytes - 1);
    t + " "
}

/// 6.7 points 5 to 7 with pointers, for the streaming scan (gate 6): a scan holds the scan lock of the store for a
/// RUN of texts, and lets it go when the run has read the limit of text bytes (`testing::scan_batch_bytes`; one
/// text at least, a text is never cut). With a limit of 300 bytes, texts of 120, 100, 400, 90 and 90 bytes put
/// together from owners: the runs [120, 100, 400] and [90, 90], so two turns of the lock for each part of the query;
/// with the test switch the owner (650 bytes) is read too, a run alone: three turns. Never two runs in work in the
/// store, and every answer is the control's.
#[test]
fn scan_runs_are_closed_by_text_bytes() -> Result<()> {
    let (stores, dirs) = two("batches", &manual())?;
    let sizes = [120usize, 100, 400, 90, 90];
    let own: Vec<String> = sizes.iter().enumerate().map(|(i, b)| sized(&format!("o{i}x"), b - 30)).collect();
    let mut spans = vec![hand("t", "O", 1_000, Some(lay(1, &own.iter().map(|t| (None, t.as_str())).collect::<Vec<_>>(), "")), None)];
    for (i, b) in sizes.iter().enumerate() {
        let mine = sized(&format!("p{i}x"), 30);
        let (t, l) = lay(100 + i as u64 * 10, &[(Some(1 + i as u64), own[i].as_str()), (None, mine.as_str())], "");
        assert_eq!(t.len(), *b);
        spans.push(hand("t", &format!("P{i}"), 2_000 + i as i64, Some((t, l)), None));
    }
    for (st, by_hand) in stores.iter().zip([true, false]) {
        put(st, &spans, by_hand, false)?;
        st.commit()?;
    }
    testing::scan_batch_bytes(&stores[0], 300);
    // The fast search (gate 4) has no room: every segment with a pointer falls back to the scan.
    testing::state_budget(&stores[0], 1);
    for on in [false, true] {
        testing::scan_search(&stores[0], on);
        for (t, n) in [(Text::words("p2x0"), 1), (Text::prefix("o4x"), 2), (Text::words("o0x1 p0x0"), 1)] {
            let (turns, read) = (testing::scan_turns(&stores[0])[2], testing::scan_read(&stores[0]));
            assert_eq!(stores[0].count(&text(t.clone()))?, n, "{t:?}");
            assert_eq!(stores[1].count(&text(t.clone()))?, n, "{t:?}: the control");
            let parts = if matches!(&t, Text::Words(w) if w.contains(' ')) { 2 } else { 1 };
            // With the switch on, every text with a piece is read: the owner (650 bytes, a run alone) too.
            let (runs, texts, bytes) = if on { (3, 6, 650 + 800) } else { (2, 5, 800) };
            assert_eq!(testing::scan_turns(&stores[0])[2] - turns, runs * parts, "switch {on}, {t:?}: the runs of the scan");
            let now = testing::scan_read(&stores[0]);
            assert_eq!([now[0] - read[0], now[1] - read[1]], [texts * parts, bytes * parts], "switch {on}, {t:?}: [texts, bytes] read");
        }
    }
    testing::scan_search(&stores[0], false);
    let turns = testing::scan_turns(&stores[0]);
    assert!(turns[0] == 1 && turns[1] == 0 && turns[2] >= 12, "one run in work at a time, no wait: {turns:?}");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// V5 of change 3b-1, for the streaming scan (gate 6): a trace and hour with 2,000 owners. One scan, nothing else
/// running: it takes the scan lock at once (no turn waited), makes ONE map of the owners of the trace and hour from
/// the columns of its 2,001 spans, and ends with the control's answer (a map with no room in the workspace, and a
/// workspace under pressure: `tests/gate6_scan.rs`). Then a query on an old searcher over a commit, with a cache of
/// the resolver of owners.rs (which reads the lines of an export) smaller than its map of owners (1 KB): an export
/// with a text condition made before a commit and read after it gives the lines of the commit it was made on.
#[test]
fn a_scan_of_a_trace_with_many_owners() -> Result<()> {
    let (stores, dirs) = two("workspace", &manual())?;
    let mut spans: Vec<Hand> = (0..2_000u64).map(|i| hand("t", &format!("O{i}"), 1_000 + i as i64, Some(lay(1 + i, &[(None, &format!("own{i} words "))], "")), None)).collect();
    spans.push(hand("t", "X", 5_000, Some(lay(9_000, &[(Some(2_000), "own1999 words "), (Some(8), "own7 words "), (None, "the end ")], "")), None));
    for (st, by_hand) in stores.iter().zip([true, false]) {
        put(st, &spans, by_hand, false)?;
        st.commit()?;
    }
    testing::OWNER_CACHE.set(Some(1 << 10));
    // The fast search (gate 4) has no room: the segment falls back to the scan.
    testing::state_budget(&stores[0], 1);
    let f = text(Text::phrase("words own7 words the"));
    let ws = testing::scan_workspace(&stores[0]);
    let before = ws.counts();
    assert_eq!(stores[0].count(&f)?, 1);
    assert_eq!(stores[1].count(&f)?, 1);
    let name = |n: &str| magpiedb::scan_stream::NAMES.iter().position(|x| *x == n).unwrap();
    let did = |n: &str| ws.counts()[name(n)] - before[name(n)];
    assert_eq!((did("texts read as a stream"), did("maps of a trace and hour made"), did("maps with no room (owners found by a walk)")), (1, 1, 0), "one text with a pointer, one map");
    assert_eq!(did("column visits for maps and walks"), 2_001, "the map visited the columns of every span of the hour once");
    assert_eq!((ws.used(), testing::scan_turns(&stores[0])[1]), (0, 0), "the scan gave its bytes back, and did not wait");
    // an export made on the commit before, read after another commit
    let export = stores[0].export(&ExportQuery { filter: f.clone() })?;
    put(&stores[0], &[plain("t", "late", 6_000, "words own7 words the late one", "")], false, false)?;
    stores[0].commit()?;
    assert_eq!(lines(export)?, lines(stores[1].export(&ExportQuery { filter: f.clone() })?)?);
    assert_eq!(stores[0].count(&f)?, 2, "the new commit has the late span");
    testing::OWNER_CACHE.set(None);
    assert_eq!(testing::scan_turns(&stores[0])[1], 0);
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// 6.7 point 7: one query that falls back to the scan in several segments at once (the segments spread over the
/// threads of a pool, as the search threads do). Each worker takes the scan lock for its own batches, one batch at
/// a time: the query ends, its answers are the control's, and never two batches are in work in the store. (No cells
/// of a reader budget before gate 4: what such a query holds is its scorers.)
#[test]
fn parallel_segment_fallback_releases_query_leases() -> Result<()> {
    let (stores, dirs) = two("parallel", &manual())?;
    for part in 0..6u64 {
        let at = 1_000 + part as i64 * 100;
        let mut spans: Vec<Hand> = (0..4u64).map(|i| hand(&format!("t{part}"), &format!("O{i}"), at + i as i64, Some(lay(part * 1_000 + i, &[(None, &format!("piece{i} of part{part} "))], "")), None)).collect();
        for k in 0..20u64 {
            let (a, b) = (k % 4, (k + 1) % 4);
            let (pa, pb) = (format!("piece{a} of part{part} "), format!("piece{b} of part{part} "));
            spans.push(hand(&format!("t{part}"), &format!("P{k}"), at + 10 + k as i64, Some(lay(part * 1_000 + 100 + k * 10, &[(Some(part * 1_000 + a), &pa), (None, "and then "), (Some(part * 1_000 + b), &pb)], "")), None));
        }
        for (st, by_hand) in stores.iter().zip([true, false]) {
            put(st, &spans, by_hand, false)?;
            st.commit()?;
        }
    }
    let segments = stores[0].segments()?.iter().filter(|s| s.index == "spans").count();
    assert!(segments >= 2, "{segments} segments");
    // The fast search (gate 4) has no room: every segment falls back to the scan (its form with cells of the fast
    // search: tests/fast.rs).
    testing::state_budget(&stores[0], 1);
    let before = testing::scan_turns(&stores[0]);
    for t in [Text::phrase("of part3 and then piece2"), Text::words("piece1 then"), Text::contains("ece3 of par"), Text::prefix("part5 and")] {
        let f = text(t.clone());
        assert_eq!(testing::count_on_threads(&stores[0], &f, 4)?, stores[1].count(&f)?, "{t:?}");
    }
    let turns = testing::scan_turns(&stores[0]);
    assert!(turns[0] == 1 && turns[2] - before[2] >= 4 * segments as u64, "one batch in work at a time: {turns:?} ({segments} segments)");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// 6.7 point 6: the scan lock is first come, first served. A holds the lock with its batch (a test hold); B comes
/// and waits; then C comes and waits. When A lets go, B scans before C.
#[test]
fn a_waiting_scan_gets_its_turn() -> Result<()> {
    let (stores, dirs) = two("turn", &manual())?;
    let spans = vec![
        hand("t", "O", 1_000, Some(lay(1, &[(None, "owner words here ")], "")), None),
        hand("t", "P", 1_100, Some(lay(10, &[(Some(1), "owner words here "), (None, "and more ")], "")), None),
    ];
    put(&stores[0], &spans, true, false)?;
    stores[0].commit()?;
    // The fast search (gate 4) has no room: the segment falls back to the scan.
    testing::state_budget(&stores[0], 1);
    let st = std::sync::Arc::new(stores);
    let hold = std::sync::Arc::new(testing::Hold::default());
    struct LetGo(std::sync::Arc<testing::Hold>);
    impl Drop for LetGo {
        fn drop(&mut self) {
            self.0.release.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _guard = LetGo(hold.clone());
    testing::scan_log(&st[0], true);
    testing::scan_hold(&st[0], hold.clone());
    let f = text(Text::phrase("here and more"));
    let start = |name: &str| {
        let (st, f) = (st.clone(), f.clone());
        std::thread::Builder::new().name(name.into()).spawn(move || st[0].count(&f).unwrap()).unwrap()
    };
    let wait = |what: &dyn Fn() -> bool| {
        let t = std::time::Instant::now();
        while !what() {
            assert!(t.elapsed() < std::time::Duration::from_secs(60), "the test waited for one minute");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    let a = start("A");
    wait(&|| hold.waiting.load(std::sync::atomic::Ordering::Relaxed));
    let b = start("B");
    wait(&|| testing::scan_turns(&st[0])[1] == 1);
    let c = start("C");
    wait(&|| testing::scan_turns(&st[0])[1] == 2);
    hold.release.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!([a.join().unwrap(), b.join().unwrap(), c.join().unwrap()], [1, 1, 1]);
    assert_eq!(testing::scan_log(&st[0], false), ["A", "B", "C"], "the order of the turns");
    let [hand_store, control] = std::sync::Arc::into_inner(st).expect("the threads are done");
    hand_store.close()?;
    control.close()?;
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- a rebuild of an hour with pointers

#[path = "shared/documents.rs"]
mod documents;

/// A forced rebuild (`testing::DIRTY`) of trace hours laid out by hand with pointers writes every text whole: the
/// documents of the store are then the control's, value for value (`documents::same_documents`), and every read is
/// the control's. The owner O is replaced in the commit of the rebuild: the copies of the spans that point to it
/// read it from the last commit, where it is still live (5.2: also an owner that is not a final document).
#[test]
fn a_rebuild_of_an_hour_with_pointers_writes_whole_texts() -> Result<()> {
    let dirs = [dir("rebuild-hand"), dir("rebuild-control")];
    testing::DIRTY.set(1); // the store keeps references: a rebuild reads its pending spans back
    let hand_store = Store::open(&dirs[0], manual())?;
    testing::DIRTY.set(0);
    testing::dirty(&hand_store, 0);
    let stores = [hand_store, Store::open(&dirs[1], manual())?];
    fill(&stores)?;
    assert!(testing::pieces_of(&stores[0])?.iter().any(|p| !p.pointers.is_empty()), "pointers before the rebuild");
    testing::read_back(&stores[0])?; // the writer has every batch: the hook starts with the next span
    testing::dirty(&stores[0], 1);
    let again = [plain("t", "O", 1_000, "a new input of O", "a new output of O"), plain("t", "late", HOUR + 30, "late in hour 1", ""), plain("u", "late", 2_500, "late in u", "")];
    put(&stores[0], &again, false, true)?;
    put(&stores[1], &again, false, true)?;
    for st in &stores {
        st.commit()?;
    }
    let rebuilt = testing::rebuild_counts(&stores[0]);
    assert_eq!(rebuilt[1], 3, "trace hours rebuilt: {rebuilt:?}");
    let [same, whole] = documents::same_documents(&stores[0], &stores[1], true).map_err(Error::InvalidQuery)?;
    assert!(same > 10 && whole == 0, "documents compared as they are: {same}, in their whole form: {whole}");
    assert!(testing::owner_counts(&stores[0])[3] > 0, "the rebuild read owners: {:?}", testing::owner_counts(&stores[0]));
    assert!(testing::pieces_of(&stores[0])?.iter().all(|p| p.pointers.is_empty() && p.texts.iter().all(|t| t.own.is_empty() && !t.has_recipe)), "a rebuilt hour has no piece");
    same_reads("after the rebuild", &reads(&stores[0])?, &reads(&stores[1])?);
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// The review of 3b-1 (P2): a text with pointers next to a short text of the same document that is written whole
/// (one value, and no piece number). Both directions: a pointer input with a plain output, a pointer output with a
/// plain input; and an owner whose other text is plain. Every read is the control's.
#[test]
fn a_pointer_text_next_to_a_plain_text() -> Result<()> {
    let (stores, dirs) = two("mixed", &manual())?;
    let spans = vec![
        with_plain(hand("t", "owner", 1_000, Some(lay(1, &[(None, A), (None, B)], "")), None), 1, "the owner's plain output"),
        with_plain(hand("t", "pointer-in", 1_100, Some(lay(10, &[(Some(1), A), (Some(2), B)], "")), None), 1, "plain output"),
        with_plain(hand("t", "pointer-out", 1_200, None, Some(lay(20, &[(Some(2), B), (None, "own words ")], ""))), 0, "plain input"),
    ];
    for (st, by_hand) in stores.iter().zip([true, false]) {
        put(st, &spans, by_hand, false)?;
        st.commit()?;
    }
    same_reads("a pointer text next to a plain text", &reads(&stores[0])?, &reads(&stores[1])?);
    for f in [text(Text::words("plain")), text(Text::phrase("anchor bravo")), text(Text::words("owner's"))] {
        assert_eq!(stores[0].count(&f)?, stores[1].count(&f)?, "{f:?}");
    }
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// `get_trace` of every trace of a store against its control, with two counts that the index says too
/// (`testing::pieces_of`): the pieces that it took from another document of the trace (`testing::owner_counts`), and the
/// spans that waited for an owner that comes after them (`testing::TRACE_WAITED`). No owner is read a second time.
fn trace_reads(when: &str, st: &Store, control: &Store) -> Result<Vec<(String, u64, u64)>> {
    let pieces = testing::pieces_of(st)?;
    let mut traces: Vec<String> = pieces.iter().map(|p| p.trace_id.clone()).collect();
    traces.sort_unstable();
    traces.dedup();
    let mut out = Vec::new();
    for t in traces {
        let of: Vec<_> = pieces.iter().filter(|p| p.trace_id == t).collect();
        let (mut pointers, mut waits, mut before) = (0, 0, std::collections::BTreeSet::new());
        for p in &of {
            let own: Vec<u64> = p.texts.iter().flat_map(|x| x.own.clone()).collect();
            let taken: Vec<_> = p.texts.iter().flat_map(|x| x.recipe.clone()).filter(|n| !own.contains(n)).map(|n| (p.started_at.div_euclid(HOUR), n)).collect();
            (pointers, waits) = (pointers + taken.len() as u64, waits + u64::from(taken.iter().any(|n| !before.contains(n))));
            before.extend(own.into_iter().map(|n| (p.started_at.div_euclid(HOUR), n)));
        }
        testing::TRACE_WAITED.set(0);
        let counts = testing::owner_counts(st);
        let (got, whole) = (st.get_trace(&t)?, control.get_trace(&t)?);
        let done: [u64; 6] = std::array::from_fn(|i| testing::owner_counts(st)[i] - counts[i]);
        same_reads(when, &[(format!("get_trace {t}"), format!("{got:?}"))], &[(format!("get_trace {t}"), format!("{whole:?}"))]);
        assert_eq!((done[1], testing::TRACE_WAITED.get(), done[3]), (pointers, waits, 0), "{when}: the pieces taken for trace {t}, the spans that waited, the owners read again");
        out.push((t, pointers, waits));
    }
    Ok(out)
}

/// The span segments of a closed store as ONE segment: the segment with the earliest span first, or last (a merge of
/// the store takes its segments in any order).
fn one_segment(dir: &std::path::Path, earliest_first: bool) -> Result<()> {
    let _lock = internals::writer_lock(dir)?;
    let index = internals::open_index(dir)?;
    let mut ids = Vec::new();
    for seg in magpiedb::internals::searcher(&index)?.segment_readers() {
        ids.push((seg.fast_fields().i64("started_at")?.min_value(), seg.segment_id()));
    }
    ids.sort_unstable();
    if !earliest_first {
        ids.reverse();
    }
    assert!(ids.len() > 1, "one segment before the merge: the test says nothing");
    let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 64 << 20)?;
    w.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
    w.merge(&ids.iter().map(|x| x.1).collect::<Vec<_>>()).wait()?;
    w.wait_merging_threads()?;
    Ok(())
}

/// `get_trace` takes each piece out of the text of its owner in the answer. The fixture: pointers inside one
/// text (T), between the input and the output of one span (S), several owners, two hours, two copies of one span. As it
/// was committed, and as one segment in both orders: with the last segment first each owner of another segment comes
/// after its user.
#[test]
fn get_trace_takes_pieces_from_the_answer() -> Result<()> {
    for order in [None, Some(true), Some(false)] {
        let (stores, dirs) = two("needed", &manual())?;
        fill(&stores)?;
        let [hand, control] = stores;
        hand.close()?;
        if let Some(earliest_first) = order {
            one_segment(&dirs[0], earliest_first)?;
        }
        let hand = Store::open(&dirs[0], manual())?;
        let spans = testing::pieces_of(&hand)?;
        let at = |id: &str| spans.iter().position(|p| p.span_id == id).unwrap();
        assert!(order.is_none_or(|o| o == (at("O") < at("P"))), "the order of the documents, {order:?}");
        // Trace t: P takes four pieces, R three, Q, P2, L, M and each copy of c one (S and T point to themselves only).
        // Trace u: V one. With the owners last, each of these spans waits.
        let got = trace_reads(&format!("{order:?}"), &hand, &control)?;
        if let Some(earliest_first) = order {
            let waits = if earliest_first { [0, 0] } else { [8, 1] };
            assert_eq!(got, [("t".to_string(), 13, waits[0]), ("u".to_string(), 1, waits[1])], "{order:?}");
        }
        same_reads(&format!("{order:?}"), &reads(&hand)?, &reads(&control)?);
        hand.close()?;
        control.close()?;
        for d in dirs {
            std::fs::remove_dir_all(d)?;
        }
    }
    Ok(())
}

/// The shapes that the fixture has not: every piece of the trace is one that another span needs; one piece number in
/// two hours of a trace, with other bytes (no writer makes it: a piece belongs to its trace AND hour); a span whose
/// owners lie on both sides of it. In both orders of the segments.
#[test]
fn get_trace_finds_each_piece_in_its_hour_and_every_owner() -> Result<()> {
    for earliest_first in [true, false] {
        let (stores, dirs) = two("shapes", &manual())?;
        let batches = [
            vec![
                hand("all", "o1", 1_000, Some(lay(1, &[(None, A), (None, B)], "")), None),
                hand("all", "o2", 1_001, None, Some(lay(3, &[(None, C)], "!"))),
                hand("hours", "x0", 1_002, Some(lay(700, &[(None, A)], "")), None),
                hand("hours", "y1", HOUR + 5, Some(lay(710, &[(Some(700), B), (None, "in hour one ")], "")), None),
                hand("sides", "before", 1_003, Some(lay(20, &[(None, A)], "")), None),
            ],
            vec![hand("sides", "user", 1_500, Some(lay(30, &[(Some(20), A), (None, "between "), (Some(40), D)], "")), None)],
            vec![
                hand("all", "u1", 2_000, Some(lay(10, &[(Some(1), A), (Some(2), B)], "")), Some(lay(11, &[(Some(3), C)], "!"))),
                hand("all", "u2", 2_001, Some(lay(12, &[(Some(3), C), (Some(1), A)], "")), None),
                hand("hours", "y0", 2_002, Some(lay(720, &[(None, "in hour zero "), (Some(700), A)], "")), None),
                hand("hours", "x1", HOUR + 1, Some(lay(700, &[(None, B)], "")), None),
                hand("sides", "after", 2_003, Some(lay(40, &[(None, D)], "")), None),
            ],
        ];
        for batch in &batches {
            for (st, by_hand) in stores.iter().zip([true, false]) {
                put(st, batch, by_hand, false)?;
                st.commit()?;
            }
        }
        let [hand, control] = stores;
        hand.close()?;
        one_segment(&dirs[0], earliest_first)?;
        let hand = Store::open(&dirs[0], manual())?;
        let got = trace_reads(&format!("earliest first: {earliest_first}"), &hand, &control)?;
        let waits = if earliest_first { [0, 1, 1] } else { [2, 1, 1] };
        assert_eq!(got, [("all".to_string(), 5, waits[0]), ("hours".to_string(), 2, waits[1]), ("sides".to_string(), 2, waits[2])], "earliest first: {earliest_first}");
        hand.close()?;
        control.close()?;
        for d in dirs {
            std::fs::remove_dir_all(d)?;
        }
    }
    Ok(())
}

/// A text of an answer has no spare room (D611): a text of several own pieces, of pointers, of both, with end bytes,
/// from `get_trace` and from `get_span`; and a text of one value, as before.
#[test]
fn a_text_of_an_answer_has_exactly_its_length() -> Result<()> {
    let (stores, dirs) = two("room", &manual())?;
    fill(&stores)?;
    let mut texts = 0;
    for st in &stores {
        for t in ["t", "u"] {
            let spans = st.get_trace(t)?;
            let one_by_one = spans.iter().map(|s| Ok(st.get_span(t, &s.span_id)?.expect("a span of the trace"))).collect::<Result<Vec<_>>>()?;
            for s in spans.iter().chain(&one_by_one) {
                for x in [&s.input, &s.output] {
                    assert_eq!(x.capacity(), x.len(), "span {} of trace {t}: {x:?}", s.span_id);
                    texts += usize::from(!x.is_empty());
                }
            }
        }
    }
    assert!(texts > 50, "{texts} texts");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// A trace with several damages gives ONE error, and which one does not depend on when a document is put together: the
/// damages that show when a document is read come first (a document with fewer values than own pieces, events that are
/// no JSON), in the order of the documents; then those of the documents with a pointer, in their order. The documents
/// are made by hand: no writer makes them.
#[test]
fn a_damaged_trace_gives_the_same_error_as_before() -> Result<()> {
    #[derive(Default, Clone, Copy)]
    struct Doc {
        own: &'static [u64],
        values: &'static [&'static str],
        recipe: &'static [u64],
        events: Option<&'static str>,
    }
    let owner = Doc { own: &[1], values: &["owned words "], ..Default::default() };
    let pointer = Doc { own: &[5], values: &["more words "], recipe: &[1, 5], ..Default::default() };
    let events = Doc { events: Some("{ no JSON"), ..pointer };
    let no_owner = Doc { recipe: &[99], ..Default::default() };
    let lost_value = Doc { values: &["a value with no number "], recipe: &[1], ..Default::default() };
    let fewer = Doc { own: &[7, 8], values: &["one value "], ..Default::default() };
    let plain_events = Doc { values: &["plain "], events: Some("{ no JSON"), ..Default::default() };
    let (cannot, owns, nobody, no_piece) = (["the stored events of span \"", "\" of trace \"d\" cannot be read"], "owns 2 pieces of its input and has 1 values", "piece 99 of the input", "has a recipe and no own piece, and 1 values");
    let events_of = |i: usize| format!("{}s{i}{}", cannot[0], cannot[1]);
    let cases: [(&str, &[Doc], String); 9] = [
        ("a pointer document with damaged events", &[owner, events], events_of(1)),
        ("and a missing owner after it", &[owner, events, no_owner], events_of(1)),
        ("a missing owner before it", &[owner, no_owner, events], nobody.into()),
        ("fewer values than own pieces after it", &[owner, events, fewer], owns.into()),
        ("a plain document with damaged events after it", &[owner, events, plain_events], events_of(2)),
        ("a value with no number, then fewer values", &[owner, lost_value, fewer], owns.into()),
        ("a value with no number, then a missing owner", &[owner, lost_value, no_owner], no_piece.into()),
        ("a missing owner, then a value with no number, the owner last", &[no_owner, lost_value, pointer, owner], nobody.into()),
        ("damaged events before the owner, then a missing owner", &[events, owner, no_owner], events_of(0)),
    ];
    for (i, (case, docs, want)) in cases.into_iter().enumerate() {
        let d = dir(&format!("errors-{i}"));
        let st = Store::open(&d, manual())?;
        put(&st, &[plain("other", "x", 1_000, "words", "words")], false, false)?;
        st.close()?;
        {
            let _lock = internals::writer_lock(&d)?;
            let index = internals::open_index(&d)?;
            let schema = index.schema();
            let field = |name: &str| schema.get_field(name).unwrap();
            let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 64 << 20)?;
            for (k, x) in docs.iter().enumerate() {
                let mut doc = tantivy::TantivyDocument::default();
                doc.add_text(field("trace_id"), "d");
                doc.add_text(field("span_id"), format!("s{k}"));
                doc.add_i64(field("started_at"), 1_000);
                x.values.iter().for_each(|v| doc.add_text(field("input"), v));
                x.events.iter().for_each(|v| doc.add_text(field("events"), v));
                // One run of one number each: the number above 8 bits of a count less one (`cut::runs`).
                x.own.iter().for_each(|n| doc.add_u64(field("p_in"), n << 8));
                x.recipe.iter().for_each(|n| doc.add_u64(field("r_in"), n << 8));
                w.add_document(doc)?;
            }
            let payload = index.load_metas()?.payload.expect("a commit of the store");
            let mut commit = w.prepare_commit()?;
            commit.set_payload(&payload);
            commit.commit()?;
            w.wait_merging_threads()?;
        }
        let st = Store::open(&d, Options { read_only: true, ..manual() })?;
        match st.get_trace("d") {
            Ok(spans) => panic!("{case}: the damaged trace was read: {spans:?}"),
            Err(e) => assert!(e.to_string().contains(&want), "{case}: {e}; expected {want:?}"),
        }
        drop(st);
        std::fs::remove_dir_all(&d)?;
    }
    Ok(())
}

/// `get_trace` while its spans are replaced and the dead documents are purged: each answer is one commit's, whole. The
/// call reads the snapshot that it took at its start.
#[test]
fn get_trace_during_a_purge_gives_one_commit() -> Result<()> {
    const ROUNDS: usize = 25;
    let d = dir("during-purge");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let round = |r: usize| -> Vec<Span> {
        let text = words(&format!("round{r}x"), 400);
        (0..6)
            .map(|i| {
                let mut s = Span::new("t", format!("s{i}"), "model_generation", 1_000 + i as i64);
                s.input = if i % 2 == 0 { text.clone() } else { format!("{text}{}", words(&format!("own{r}y{i}z"), 100)) };
                s
            })
            .collect()
    };
    st.upsert(round(0))?;
    st.commit()?;
    assert!(testing::pieces_of(&st)?.iter().any(|p| !p.pointers.is_empty()), "no pointer: the test says nothing");
    let (stop, reads) = (std::sync::atomic::AtomicBool::new(false), std::sync::atomic::AtomicUsize::new(0));
    std::thread::scope(|s| -> Result<()> {
        let reader = s.spawn(|| -> Result<()> {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let got = st.get_trace("t")?;
                let r: usize = got[0].input.strip_prefix("round").and_then(|t| t.split('x').next()).and_then(|n| n.parse().ok()).expect("the round of the first span");
                assert!(got == round(r), "an answer that is not round {r}");
                reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(())
        });
        let write = || -> Result<()> {
            for r in 1..=ROUNDS {
                st.upsert(round(r))?;
                st.commit()?;
                st.purge_deleted()?;
                let seen = reads.load(std::sync::atomic::Ordering::Relaxed);
                while reads.load(std::sync::atomic::Ordering::Relaxed) == seen && !reader.is_finished() {
                    std::thread::yield_now();
                }
            }
            Ok(())
        };
        let wrote = write();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        reader.join().expect("the reader")?;
        wrote
    })?;
    assert!(reads.into_inner() >= ROUNDS);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}
