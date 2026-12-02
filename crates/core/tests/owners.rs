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
    let d = std::env::temp_dir().join(format!("magpie-owners-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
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

/// A store laid out by hand and its control store (whole texts), each opened with the cut switch off.
fn two(tag: &str, opts: &Options) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-hand")), dir(&format!("{tag}-control"))];
    testing::CUT_TEXTS.set(false);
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
            hand("t", "Q", 2_100, None, Some(lay(210, &[(None, "quebec quince "), (Some(101), B), (None, "quiet quill ")], ""))),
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
/// of another hour of the trace; a pointer whose owner was replaced (its old document is dead and not purged), and
/// after a purge. For `get_span`, `get_trace`, the export, a long preview.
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
    // The owner O is replaced by an upsert with another text: P, Q, R point to pieces of a dead document.
    put(st, &[plain("t", "O", 1_000, "a new input", "a new output")], false, true)?;
    st.commit()?;
    assert!(st.segments()?.iter().any(|s| s.index == "spans" && s.deleted_docs > 0), "the old O is a dead document");
    damaged(st.get_span("t", "P").map(|s| format!("{s:?}")), "a dead owner");
    damaged(st.get_span("t", "R").map(|s| format!("{s:?}")), "a dead owner");
    st.purge_deleted()?;
    damaged(st.get_span("t", "P").map(|s| format!("{s:?}")), "a dead owner after a purge");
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
