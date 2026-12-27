//! The pointer writer (ANU-72 build step 3, change 3b-2; docs/DESIGN-PIECES.md 3.4 to 3.7, 5.3, 12.2): a store with
//! `Options::pieces` keeps a piece that an earlier span of its trace and hour holds once, as a pointer.
//!
//! THE RULE OF THESE TESTS: a control store gets the same calls with `pieces` off, and every read of the two is the
//! same; after every commit the invariants hold on what the index says (`shared/invariants.rs`).

use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;

/// A new folder. And every store that this thread opens cuts every long text, also one that nothing repeats: these tests
/// are about what comes after the cut (which texts are cut: `src/seen.rs`, `tests/repeated.rs`).
fn dir(tag: &str) -> std::path::PathBuf {
    testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-pointers-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// A store with pieces and its control store with none.
fn two(tag: &str, opts: &Options) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    Ok(([Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts.clone() })?], dirs))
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

/// Made-up words: `n` words with the tag, so that the cutter finds many places to cut (crates/core/docs/agent-pieces.md).
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// A chat: each call sends the whole history (every input and output before it) and a new message, and answers.
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let ask = words(&format!("{trace}q{i}"), size);
            let input = format!("{history}{ask}");
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            sp(trace, &format!("c{i:02}"), at + i as i64, &input, &answer)
        })
        .collect()
}

/// The lines of an export, sorted: copies with one start come in no promised order (D144).
fn lines(e: Export) -> Result<String> {
    let text: String = e.collect::<Result<_>>()?;
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    Ok(lines.join("\n"))
}

/// Every read that gives a text or answers a text condition, each with a name.
fn reads(st: &Store, finds: &[Text]) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let export = lines(st.export(&ExportQuery::default())?)?;
    let spans: Vec<Span> = export.lines().map(|l| serde_json::from_str(l).expect("an export line is a span")).collect();
    out.push(("export".into(), export));
    let mut traces: Vec<&str> = spans.iter().map(|s| s.trace_id.as_str()).collect();
    traces.sort_unstable();
    traces.dedup();
    for t in &traces {
        out.push((format!("get_trace {t}"), format!("{:?}", st.get_trace(t)?)));
    }
    for s in &spans {
        out.push((format!("get_span {} {}", s.trace_id, s.span_id), format!("{:?}", st.get_span(&s.trace_id, &s.span_id)?)));
    }
    for n in [1, 150, KEPT_PREVIEW_CHARS, KEPT_PREVIEW_CHARS + 1, 2000] {
        let page = st.search_query(&SearchQuery { limit: 1000, sort: Sort::Newest, preview_chars: Some(n), ..Default::default() })?;
        out.push((format!("search_query with {n} characters"), format!("{page:?}")));
        out.push((format!("find_traces with {n} characters"), format!("{:?}", st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(n), ..Default::default() })?)));
    }
    for t in finds {
        let f = Filter { text: Some(t.clone()), ..Default::default() };
        out.push((format!("count {t:?}"), format!("{:?}", st.count(&f).map_err(|e| e.to_string()))));
        out.push((format!("page {t:?}"), format!("{:?}", st.search_query(&SearchQuery { filter: f.clone(), limit: 1000, preview_chars: Some(300), ..Default::default() }).map_err(|e| e.to_string()))));
        out.push((format!("traces {t:?}"), format!("{:?}", st.find_traces(&TraceQuery { filter: TraceFilter { any_span: vec![f.clone()], ..Default::default() }, limit: 1000, ..Default::default() }).map_err(|e| e.to_string()))));
    }
    Ok(out)
}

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

fn finds() -> Vec<Text> {
    vec![
        Text::words("t0q0w3"),
        Text::phrase("t0q0w5 t0q0w6 t0q0w7"),
        Text::phrase("t1a2w49 t1q3w0"), // over a seam: the end of an answer and the next question
        Text::contains("1a2w4"),
        Text::prefix("t2q4"),
        Text::words("t1a0w10 t1q5w2"),
        Text::phrase("no such words"),
    ]
}

/// A chat whose calls each send their whole history: the pieces of the history are pointers. Every read is the
/// control's; the invariants hold; there are pointers, stitches and stored previews. After a reopen too (a trace
/// that is not in the cache writes whole texts: it does not share).
#[test]
fn a_chat_reads_back_and_holds_the_invariants() -> Result<()> {
    let (stores, dirs) = two("chat", &manual())?;
    for t in 0..3 {
        let spans = chat(&format!("t{t}"), t * 1000, 8, 50);
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let seen = invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    assert!(seen[1] > 10 && seen[2] > 50 && seen[4] > 10, "texts with a pointer, pointer pieces, stitches: {seen:?}");
    assert!(invariants::check(&stores[1]).map_err(Error::InvalidQuery)?[1] == 0, "the control has no pointer");
    same_reads("after the commits", &reads(&stores[0], &finds())?, &reads(&stores[1], &finds())?);
    let c = testing::piece_counts(&stores[0]);
    assert!(c[3] > 50 && c[10] == 0, "pointer pieces, texts written whole because the trace does not share: {c:?}");
    // After a reopen the traces are not in the cache: new writes of them are whole.
    let [a, b] = stores;
    a.close()?;
    b.close()?;
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], manual())?];
    let more = chat("t1", 1000, 10, 50).split_off(8);
    for st in &stores {
        st.write(more.clone())?;
        st.commit()?;
    }
    invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    same_reads("after a reopen", &reads(&stores[0], &finds())?, &reads(&stores[1], &finds())?);
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[10], c[24]), (0, 1), "after a reopen the old trace loads its table (gate 3d): no text written whole: {c:?}");
    close(stores, dirs)
}

/// The review of 3b-1 (P2): a text with pointers next to a short text that is written whole in the same document
/// (one value, no piece). Both directions: a pointer input with a plain output, a pointer output with a plain
/// input; and an owner whose other text is plain. Every read is the control's: `get_span`, `get_trace`, the export,
/// previews, and a search that the scan answers.
#[test]
fn a_pointer_text_next_to_a_plain_text() -> Result<()> {
    let (stores, dirs) = two("mixed", &manual())?;
    let long = words("mx", 80);
    let spans = vec![
        sp("t", "owner", 1_000, &long, "a short plain answer"),
        sp("t", "pointer-in", 1_100, &long, "plain output"),
        sp("t", "pointer-out", 1_200, "plain input", &long),
        sp("t", "both", 1_300, &long, &format!("{long}{}", words("tail", 40))),
    ];
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
    }
    let seen = invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    assert!(seen[1] >= 3, "texts with a pointer: {seen:?}");
    let finds = [Text::phrase("mxw10 mxw11"), Text::words("plain"), Text::phrase("short plain answer"), Text::prefix("tailw3")];
    same_reads("a pointer text next to a plain text", &reads(&stores[0], &finds)?, &reads(&stores[1], &finds)?);
    close(stores, dirs)
}

const MAX_PIECE: u64 = 1 << 56;
const HOUR: i64 = 3_600_000;

/// `next_piece` of the last commit of both indexes of a store: [spans, traces].
fn next_piece(d: &std::path::Path) -> [u64; 2] {
    [magpiedb::testing::live(&d).join("meta.json"), magpiedb::testing::live(&d).join("traces").join("meta.json")].map(|meta| {
        let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(meta).unwrap()).unwrap();
        let payload: serde_json::Value = serde_json::from_str(meta["payload"].as_str().expect("a commit of ours")).unwrap();
        payload["next_piece"].as_u64().expect("next_piece is in the payload")
    })
}

/// The pieces fields of one live span (the first with this id).
fn piece_row(st: &Store, trace: &str, id: &str) -> Result<testing::SpanPieces> {
    Ok(testing::pieces_of(st)?.into_iter().find(|p| p.trace_id == trace && p.span_id == id).unwrap_or_else(|| panic!("no span {id} of {trace}")))
}

/// A text with no piece: written whole (one value or none).
fn whole(p: &testing::SpanPieces) -> bool {
    p.texts.iter().all(|t| t.own.is_empty() && !t.has_recipe)
}

/// Writes the same spans to both stores and commits; `upsert` or `write`.
fn both(stores: &[Store; 2], spans: &[Span], upsert: bool) -> Result<()> {
    for st in stores {
        match upsert {
            true => st.upsert(spans.to_vec())?,
            false => st.write(spans.to_vec())?,
        };
        st.commit()?;
    }
    Ok(())
}

/// The store with pieces holds the invariants, and every read and the searches are the control's.
fn check(stores: &[Store; 2], when: &str, finds: &[Text]) -> Result<invariants::Seen> {
    let seen = invariants::check(&stores[0]).map_err(|e| Error::InvalidQuery(format!("{when}: {e}")))?;
    same_reads(when, &reads(&stores[0], finds)?, &reads(&stores[1], finds)?);
    Ok(seen)
}

/// R4: the numbers run out. One under 2^56 (a test hook): a span whose text needs two numbers is written whole, and the
/// counter in the commit is 2^56. After a reopen, a span that needs one number is written whole too, and the counter
/// stays.
#[test]
fn exhaustion_survives_a_reopen() -> Result<()> {
    let d = dir("exhausted");
    testing::NEXT_PIECE.set(MAX_PIECE - 1);
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    testing::NEXT_PIECE.set(0);
    let two = words("a", 400);
    assert!(internals::Cutter::new(internals::TARGET).cut(&two).pieces.len() >= 2);
    st.write(vec![sp("t", "a", 1, &two, "")])?;
    st.commit()?;
    assert_eq!(next_piece(&d), [MAX_PIECE; 2], "the counter moves to 2^56");
    assert!(whole(&piece_row(&st, "t", "a")?) && testing::piece_counts(&st)[14] == 1, "written whole");
    assert_eq!(st.get_span("t", "a")?.map(|s| s.input), Some(two.clone()));
    st.close()?;
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    let one = words("b", 60);
    assert_eq!(internals::Cutter::new(internals::TARGET).cut(&one).pieces.len(), 1);
    st.write(vec![sp("u", "b", 2, &one, "")])?;
    st.commit()?;
    assert_eq!(next_piece(&d), [MAX_PIECE; 2], "after a reopen: no piece, the counter stays");
    assert!(whole(&piece_row(&st, "u", "b")?) && testing::piece_counts(&st)[14] == 1);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// V3: the numbers run out just when an owner with a pointed input is written again with the same input and a new
/// output. The kept text is in reach (gate 3c): the new output needs one number and two are left, but the guard of
/// the numbers counts every piece of the span BEFORE anything of it is kept (3.5, step 1): the option acts as off,
/// no text is kept, row 1 finds the input POINTED: the hour is rebuilt, and the span that points is written whole.
/// `get_span`, the export, every search kind, a purge: the control's.
#[test]
fn kept_owner_at_piece_number_exhaustion() -> Result<()> {
    let dirs = [dir("v3-pieces"), dir("v3-control")];
    let input = words("own", 1500);
    let p_text = format!("{input}{}", words("p", 40));
    let pieces = |t: &str| internals::Cutter::new(internals::TARGET).cut(t).pieces.len() as u64;
    // O and P fit under 2^56 (the guard counts every piece of a span; P takes numbers for its own pieces only); the
    // numbers left after them are enough for the new output of O (one piece), not for its input and output.
    let new = words("new", 60);
    let room = pieces(&input) + pieces(&p_text);
    assert_eq!(pieces(&new), 1);
    testing::NEXT_PIECE.set(MAX_PIECE - room);
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], manual())?];
    testing::NEXT_PIECE.set(0);
    both(&stores, &[sp("t", "O", 1_000, &input, "short"), sp("t", "P", 1_100, &p_text, "")], false)?;
    assert!(piece_row(&stores[0], "t", "P")?.pointers.len() >= 2, "P points to the input of O");
    let left = MAX_PIECE - next_piece(&dirs[0])[0];
    assert!(left >= pieces(&new) && left < pieces(&input) + pieces(&new), "a kept input would be in reach: {left} numbers left");
    both(&stores, &[sp("t", "O", 1_000, &input, &new)], true)?;
    let c = testing::piece_counts(&stores[0]);
    // the counter moved to 2^56; nothing was kept; the old input was POINTED (row 1): its hour is dirty, so the new
    // texts of O went to the dirty hour (the rebuild writes them whole)
    assert!(next_piece(&dirs[0])[0] == MAX_PIECE && c[20] == 0 && c[16] == 1 && c[19] == 2, "the numbers ran out, no text kept, a hard case of row 1: {c:?}");
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1, "the hour was rebuilt");
    let finds = vec![Text::phrase("ownw3 ownw4 ownw5"), Text::contains("wnw29"), Text::prefix("neww29"), Text::words("pw3 ownw2")];
    check(&stores, "after the numbers ran out", &finds)?;
    for st in &stores {
        st.purge_deleted()?;
    }
    check(&stores, "after a purge", &finds)?;
    close(stores, dirs)
}

/// V6: a trace with an owner and a pointer in hour 0 grows over the trace cache with spans in hour 1: it leaves the
/// cache, and its next writes are whole (no piece column). Hour 0 reads and searches right. An `upsert` of the owner
/// is a hard case of row 2 (a pointer term in its own run): hour 0 is rebuilt, once.
#[test]
fn crossing_trace_cache_limit() -> Result<()> {
    let opts = Options { trace_cache_spans: 4, ..manual() };
    let (stores, dirs) = two("cache", &opts)?;
    let input = words("own", 1500);
    both(&stores, &[sp("t", "O", 1_000, &input, ""), sp("t", "P", 1_100, &format!("{input}{}", words("p", 40)), "")], false)?;
    assert!(!piece_row(&stores[0], "t", "P")?.pointers.is_empty());
    both(&stores, &(0..3).map(|i| sp("t", &format!("h{i}"), HOUR + i, &words(&format!("h{i}"), 200), "")).collect::<Vec<_>>(), false)?;
    // the trace has 5 spans: over the cache of 4, it left the cache at the end of that commit
    both(&stores, &[sp("t", "X", HOUR + 10, &input, "")], false)?;
    assert!(whole(&piece_row(&stores[0], "t", "X")?), "a trace that left the cache writes whole texts");
    assert_eq!(testing::piece_counts(&stores[0])[10], 1);
    let finds = vec![Text::phrase("ownw3 ownw4"), Text::words("pw7"), Text::prefix("h2w1")];
    check(&stores, "after the trace left the cache", &finds)?;
    both(&stores, &[sp("t", "O", 1_000, "a new input", "")], true)?;
    assert_eq!((testing::piece_counts(&stores[0])[17], testing::rebuild_counts(&stores[0])[1]), (1, 1), "row 2, one rebuild");
    check(&stores, "after the upsert of the owner", &finds)?;
    close(stores, dirs)
}

/// V6, and gate 3d: a trace that left the cache and is over the weighted cache does not share: two new spans with one
/// long text are two whole texts, no pointer; the same after a reopen (its load is refused: over the cache). After a
/// drop that makes it small again it fits: it loads its table and shares again (before gate 3d it never did).
#[test]
fn uncached_plain_trace_shares_again_only_when_it_fits() -> Result<()> {
    let opts = Options { trace_cache_spans: 4, ..manual() };
    let (stores, dirs) = two("plain-trace", &opts)?;
    both(&stores, &(0..6).map(|i| sp("t", &format!("s{i}"), i, &words(&format!("s{i}"), 100), "")).collect::<Vec<_>>(), false)?;
    let same = words("same", 300);
    let pair = |round: i64| [sp("t", &format!("a{round}"), HOUR + round, &same, ""), sp("t", &format!("b{round}"), HOUR + 10 + round, &same, "")];
    let no_pointer = |st: &Store, when: &str| assert!(testing::pieces_of(st).unwrap().iter().all(|p| p.pointers.is_empty()), "{when}: no pointer");
    both(&stores, &pair(0), false)?;
    no_pointer(&stores[0], "the trace left the cache");
    assert_eq!(testing::piece_counts(&stores[0])[10], 2, "two whole texts");
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], opts.clone())?];
    both(&stores, &pair(1), false)?;
    no_pointer(&stores[0], "after a reopen");
    assert_eq!(testing::piece_counts(&stores[0])[10], 2, "after a reopen: two whole texts");
    assert!(testing::piece_counts(&stores[0])[25] >= 1, "the load was refused: over the weighted cache");
    // a drop of hour 0: the trace has 4 spans left, under the cache: it loads its table and shares again
    for st in &stores {
        st.drop_before(HOUR)?;
    }
    both(&stores, &pair(2), false)?;
    let c = testing::piece_counts(&stores[0]);
    assert!(c[24] >= 1 && c[10] == 2, "after a drop the trace fits: loaded, no new text whole: {c:?}");
    assert!(piece_row(&stores[0], "t", "b2")?.pointers.len() >= 1, "after a drop: b2 points to a2");
    check(&stores, "a trace that shares again", &[Text::phrase("samew3 samew4"), Text::words("samew9")])?;
    close(stores, dirs)
}

/// A hard update makes an hour PLAIN; then many times: a copy of an id (`write`), a commit, an `upsert` of it, and new
/// spans with repeated text. "Trace hours rebuilt" stays at 1, and no document of the hour has a piece.
#[test]
fn plain_is_the_end() -> Result<()> {
    let (stores, dirs) = two("plain-end", &manual())?;
    let a = words("a", 1500);
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &format!("{a}{}", words("p", 30)), "")], false)?;
    both(&stores, &[sp("t", "O", 1_000, &words("changed", 300), "")], true)?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1, "the hard update rebuilt the hour");
    for round in 0..5 {
        let b = words(&format!("b{round}"), 300);
        both(&stores, &[sp("t", "c", 2_000, &b, ""), sp("t", &format!("n{round}"), 2_100 + round, &format!("{a}{b}"), "")], false)?;
        both(&stores, &[sp("t", "c", 2_000, &words(&format!("c{round}"), 300), "")], true)?;
    }
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1, "a PLAIN hour is not rebuilt again");
    assert!(testing::pieces_of(&stores[0])?.iter().filter(|p| p.started_at < HOUR).all(whole), "no document of the hour has a piece");
    assert!(testing::piece_counts(&stores[0])[12] >= 10, "texts written whole because the hour is PLAIN");
    check(&stores, "a PLAIN hour", &[Text::phrase("aw3 aw4"), Text::words("c4w9"), Text::prefix("b2w2")])?;
    close(stores, dirs)
}

/// A small table limit (a test hook: 6 entries): an owner and a pointer, then more pieces until the table stops
/// learning. The owner again, unchanged and then changed: its pieces are POINTED (a hard case: one rebuild). A span
/// from after the stop place, replaced: its numbers are at or above the stop place, known to have no pointer: no
/// rebuild. I1 and the exact text of the pointer span.
#[test]
fn an_upsert_after_the_table_is_full() -> Result<()> {
    testing::TABLE_LIMIT.set(6);
    let (stores, dirs) = two("table-full", &manual())?;
    testing::TABLE_LIMIT.set(0);
    let a = words("a", 1500);
    let p = format!("{a}{}", words("p", 30));
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &p, "")], false)?;
    both(&stores, &(0..4).map(|i| sp("t", &format!("f{i}"), 1_200 + i, &words(&format!("f{i}"), 300), "")).collect::<Vec<_>>(), false)?;
    assert!(testing::piece_counts(&stores[0])[9] > 0, "the table stopped learning");
    both(&stores, &[sp("t", "O", 1_000, &a, "")], true)?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1, "the owner again, unchanged: its pieces are POINTED");
    // after the rebuild the hour is PLAIN: a span after the stop place goes to another hour
    both(&stores, &[sp("t", "S", HOUR + 1, &words("s", 300), "")], false)?;
    assert!(!piece_row(&stores[0], "t", "S")?.texts[0].own.is_empty(), "S has own pieces, after the stop place");
    both(&stores, &[sp("t", "S", HOUR + 1, &words("s2", 300), "")], true)?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1, "a span after the stop place: no rebuild");
    assert_eq!(stores[0].get_span("t", "P")?.map(|s| s.input), Some(p));
    check(&stores, "a full table", &[Text::phrase("aw2 aw3"), Text::words("f3w5"), Text::prefix("s2w1")])?;
    close(stores, dirs)
}

/// One batch with more new pieces than the table limit (6): the table stops inside the batch. Then pointers to a
/// piece from before the stop place, and upserts: of a span from before the stop place that nothing points to (no
/// rebuild), of one from after it (no rebuild), of the owner of a pointed piece (a rebuild).
#[test]
fn one_batch_over_the_table_limit() -> Result<()> {
    testing::TABLE_LIMIT.set(6);
    let (stores, dirs) = two("batch-over", &manual())?;
    testing::TABLE_LIMIT.set(0);
    let texts: Vec<String> = (0..6).map(|i| words(&format!("x{i}"), 300)).collect();
    both(&stores, &texts.iter().enumerate().map(|(i, t)| sp("t", &format!("s{i}"), 1_000 + i as i64, t, "")).collect::<Vec<_>>(), false)?;
    assert!(testing::piece_counts(&stores[0])[9] > 0, "the table stopped inside the batch");
    both(&stores, &[sp("t", "P", 2_000, &texts[0], "")], false)?;
    assert!(!piece_row(&stores[0], "t", "P")?.pointers.is_empty(), "a pointer to a piece from before the stop place");
    both(&stores, &[sp("t", "s1", 1_001, "s1 again", ""), sp("t", "s5", 1_005, "s5 again", "")], true)?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 0, "before and after the stop place, nothing points: no rebuild");
    both(&stores, &[sp("t", "s0", 1_000, "s0 again", "")], true)?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1, "the owner of a pointed piece: a rebuild");
    check(&stores, "one batch over the limit", &[Text::phrase("x0w3 x0w4"), Text::words("x5w9")])?;
    close(stores, dirs)
}

/// An own-only text in a new order: A has the blocks X Y Z; it is written again as Z X Y (before gate 3c every replaced
/// text gets new numbers; nothing points to it: no rebuild); then a span names the pieces of A (pointers); phrases
/// over the borders of the blocks are found. I3 at once.
#[test]
fn an_own_only_text_in_a_new_order() -> Result<()> {
    let (stores, dirs) = two("new-order", &manual())?;
    let (x, y, z) = (words("x", 500), words("y", 500), words("z", 500));
    both(&stores, &[sp("t", "A", 1_000, &format!("{x}{y}{z}"), "")], false)?;
    both(&stores, &[sp("t", "A", 1_000, &format!("{z}{x}{y}"), "")], true)?;
    both(&stores, &[sp("t", "B", 1_100, &format!("{x}{y}"), ""), sp("t", "C", 1_200, &format!("{y}{z}{x}"), "")], false)?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 0);
    let seen = check(&stores, "a text in a new order", &[Text::phrase("zw499 xw0"), Text::phrase("xw498 xw499 yw0 yw1"), Text::phrase("yw499 zw0"), Text::phrase("zw499 xw0 xw1")])?;
    assert!(seen[2] > 0 && seen[4] > 0, "pointers and stitches: {seen:?}");
    close(stores, dirs)
}

/// A long run of own pieces (more than 256: two runs in the column) and a dead run with a larger start; a pointer to
/// the end of the long run, in another segment.
#[test]
fn a_long_live_run_and_a_dead_run_with_a_larger_start() -> Result<()> {
    let (stores, dirs) = two("long-run", &manual())?;
    let long = words("l", 60_000);
    let n = internals::Cutter::new(internals::TARGET).cut(&long).pieces.len();
    assert!(n > 256, "{n} pieces");
    both(&stores, &[sp("t", "L", 1_000, &long, ""), sp("t", "D", 1_100, &words("d", 400), "")], false)?;
    both(&stores, &[sp("t", "D", 1_100, "now short", "")], true)?;
    let tail = &long[long.len() - 3_000..];
    let tail = &tail[tail.find(' ').unwrap() + 1..];
    both(&stores, &[sp("t", "P", 1_200, tail, "")], false)?;
    assert!(!piece_row(&stores[0], "t", "P")?.pointers.is_empty(), "P points to the end of the long run");
    check(&stores, "a long run", &[Text::phrase("lw59998 lw59999"), Text::words("lw59990")])?;
    close(stores, dirs)
}

/// 3.3: an equal hash is not an equal piece. A test hook gives two unequal pieces of one length one hash. In one batch
/// the bytes are compared: two pieces (the second is own, counted). Over two batches the hash is trusted: the second
/// span points to the first piece, and reads ITS bytes (identity by chance, written down here). Unequal lengths: two
/// pieces. The same for the hash of a text (gate 3c): two unequal texts whose pieces have one hash have one hash. In
/// one batch the old text is in memory and compared: not kept (counted), the owner's hour is a hard case. Over two
/// batches the hash is trusted: the text is kept, and the span that points to it reads the bytes that came (written
/// down here). Unequal lengths: two texts.
#[test]
fn an_equal_hash_is_not_an_equal_piece() -> Result<()> {
    fn hook(b: &[u8]) -> Option<u128> {
        b.starts_with(b"COLLIDE").then_some(7)
    }
    let one = |c: &str, n: usize| format!("COLLIDE{}", c.repeat(n)); // one word too long to index: one piece
    let (t1, t2, t3) = (one("a", 293), one("b", 293), one("c", 400));
    testing::PIECE_HASH.set(Some(hook));
    let d = dir("equal-hash");
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    testing::PIECE_HASH.set(None);
    st.write(vec![sp("t", "x", 1, &t1, ""), sp("t", "y", 2, &t2, ""), sp("t", "z", 3, &t3, "")])?;
    st.commit()?;
    assert_eq!(testing::piece_counts(&st)[5], 1, "one batch: the bytes differ, the second piece is own");
    assert!(testing::pieces_of(&st)?.iter().all(|p| p.pointers.is_empty()), "no pointer in one batch; unequal lengths are two pieces");
    assert_eq!((st.get_span("t", "x")?.unwrap().input, st.get_span("t", "y")?.unwrap().input), (t1.clone(), t2.clone()));
    let t4 = one("d", 293);
    st.write(vec![sp("t", "w", 4, &t4, "")])?; // another batch: the hash is trusted
    st.commit()?;
    assert_eq!(piece_row(&st, "t", "w")?.pointers.len(), 1, "over two batches: a pointer");
    assert_eq!(st.get_span("t", "w")?.unwrap().input, t1, "identity by chance: the span reads the bytes of the first piece");
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    // The hash of a text: t1 and t2 are one piece each, with one hash: one hash of the text.
    testing::PIECE_HASH.set(Some(hook));
    let st = Store::open(&d, Options { pieces: true, ..manual() })?;
    testing::PIECE_HASH.set(None);
    st.upsert(vec![sp("u", "O", 1, &t1, ""), sp("u", "P", 2, &t1, ""), sp("u", "O", 1, &t2, "one batch")])?;
    st.commit()?;
    let c = testing::piece_counts(&st);
    assert_eq!((c[20], c[22], c[16], testing::rebuild_counts(&st)[1]), (0, 1, 1, 1), "one batch: the old text is compared: not kept, a hard case: {c:?}");
    assert_eq!((st.get_span("u", "O")?.unwrap().input, st.get_span("u", "P")?.unwrap().input), (t2.clone(), t1.clone()));
    st.upsert(vec![sp("v", "O", 1, &t1, ""), sp("v", "P", 2, &t1, "")])?;
    st.commit()?;
    st.upsert(vec![sp("v", "O", 1, &t2, "two batches")])?;
    st.commit()?;
    assert_eq!(testing::piece_counts(&st)[20], 1, "over two batches the hash of the text is trusted: kept");
    assert_eq!((st.get_span("v", "O")?.unwrap().input, st.get_span("v", "P")?.unwrap().input), (t2.clone(), t2.clone()), "identity by chance: the span that points reads the bytes that came");
    st.upsert(vec![sp("v", "O", 1, &t3, "unequal lengths")])?;
    st.commit()?;
    let c = testing::piece_counts(&st);
    assert_eq!((c[20], c[22], c[16]), (1, 1, 2), "unequal lengths: another hash, not kept, a hard case: {c:?}");
    assert_eq!(st.get_span("v", "O")?.unwrap().input, t3);
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// A store whose counter starts above u32::MAX: writes, reads, every search kind.
#[test]
fn piece_numbers_above_u32() -> Result<()> {
    let dirs = [dir("u32-pieces"), dir("u32-control")];
    testing::NEXT_PIECE.set(u32::MAX as u64 - 3);
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], manual())?];
    testing::NEXT_PIECE.set(0);
    for t in 0..2 {
        both(&stores, &chat(&format!("t{t}"), t * 1000, 6, 60), false)?;
    }
    assert!(testing::pieces_of(&stores[0])?.iter().flat_map(|p| p.texts.iter().flat_map(|t| t.own.iter())).all(|n| *n >= u32::MAX as u64 - 3));
    let seen = check(&stores, "numbers above u32", &[Text::phrase("t0a2w59 t0q3w0"), Text::contains("1a2w4"), Text::prefix("t1q4"), Text::words("t0q0w3")])?;
    assert!(seen[2] > 10, "{seen:?}");
    close(stores, dirs)
}

/// Two copies of one span id (`write` twice, one text): the second points to the pieces of the first (POINTED). An
/// `upsert` of the id checks both copies: a rebuild. The documents, the sums and the reads are the control's.
#[test]
fn two_copies_of_one_span_id_and_an_upsert() -> Result<()> {
    let (stores, dirs) = two("copies", &manual())?;
    let a = words("a", 300);
    both(&stores, &[sp("t", "s", 1_000, &a, "")], false)?;
    both(&stores, &[sp("t", "s", 1_000, &a, "")], false)?;
    assert!(testing::pieces_of(&stores[0])?.iter().any(|p| !p.pointers.is_empty()), "the second copy points to the first");
    check(&stores, "two copies", &[Text::phrase("aw2 aw3")])?;
    both(&stores, &[sp("t", "s", 1_000, &words("b", 300), "")], true)?;
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1);
    check(&stores, "after the upsert", &[Text::phrase("aw2 aw3"), Text::phrase("bw2 bw3")])?;
    close(stores, dirs)
}

/// The parent pattern (4.3, gate 3c): a parent written at its start, children that point to its input, the parent
/// written again at its end with the same input and an output: its input keeps its part (3.6), no hard case, no
/// rebuild, and the children still point to it. Then each child is written again at its end with the same input (a
/// text with pointers, W and stitches: all of it made again) and its answer: kept too. Before gate 3c the first
/// update was a hard case of row 1, one rebuild, and the hour was PLAIN.
#[test]
fn the_parent_pattern() -> Result<()> {
    let (stores, dirs) = two("parent", &manual())?;
    let task = words("task", 400);
    let child = |i: usize| format!("{task}{}", words(&format!("c{i}"), 50));
    both(&stores, &[sp("t", "root", 1_000, &task, "")], true)?;
    both(&stores, &(0..3).map(|i| sp("t", &format!("child{i}"), 1_100 + i as i64, &child(i), "")).collect::<Vec<_>>(), true)?;
    let input = piece_row(&stores[0], "t", "root")?.texts[0].clone();
    both(&stores, &[sp("t", "root", 1_000, &task, &words("done", 80))], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[20], c[16], c[17], testing::rebuild_counts(&stores[0])[1]), (1, 0, 0, 0), "the input kept: no hard case, no rebuild: {c:?}");
    assert_eq!(piece_row(&stores[0], "t", "root")?.texts[0], input, "the input keeps its part: the same numbers and values");
    let seen = check(&stores, "the parent pattern", &[Text::phrase("taskw3 taskw4"), Text::words("c2w4"), Text::prefix("donew7")])?;
    assert!(seen[1] >= 3, "the children still point to the input of the root: {seen:?}");
    // The children at their end: the same input (with pointers), an answer.
    let before = testing::pieces_of(&stores[0])?;
    both(&stores, &(0..3).map(|i| sp("t", &format!("child{i}"), 1_100 + i as i64, &child(i), &words(&format!("r{i}"), 60))).collect::<Vec<_>>(), true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[20], c[16], testing::rebuild_counts(&stores[0])[1]), (4, 0, 0), "three inputs with pointers kept: {c:?}");
    for i in 0..3 {
        let id = format!("child{i}");
        let (a, b) = (before.iter().find(|p| p.span_id == id).unwrap(), piece_row(&stores[0], "t", &id)?);
        assert!(b.texts[0].has_recipe && !b.texts[0].own.is_empty() && !b.texts[0].words.is_empty() && !b.texts[0].stitches.is_empty(), "{id}: own pieces, pointers, W, a stitch");
        assert_eq!(a.texts[0], b.texts[0], "{id}: the same part of the document: numbers, recipe, values, W, stitches");
    }
    let seen = check(&stores, "the children at their end", &[Text::phrase("taskw3 taskw4"), Text::phrase("c1w49 taskw0"), Text::words("c2w4 r1w3"), Text::prefix("donew7")])?;
    assert!(seen[1] >= 3 && seen[4] >= 3, "pointers and stitches: {seen:?}");
    close(stores, dirs)
}

/// Every load refused (`testing::LOAD_LIMITS`: a projection of 1 byte) for a store opened in `f`: a trace that was
/// not in the cache then does not share, as before gate 3d.
fn refusing<T>(f: impl FnOnce() -> T) -> T {
    testing::LOAD_LIMITS.set([0, 1, 0, 0]);
    let r = f();
    testing::LOAD_LIMITS.set([0; 4]);
    r
}

/// Row 2 after a reopen (the trace is not in the cache, and its load is refused: a test hook): an `upsert` of a span
/// that owns pieces nothing points to (no rebuild: row 2 proves it), and of one whose piece a span points to (a
/// rebuild).
#[test]
fn row_2_after_a_reopen() -> Result<()> {
    let (stores, dirs) = two("row2", &manual())?;
    let a = words("a", 300);
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &a, ""), sp("t", "L", 1_200, &words("l", 300), "")], false)?;
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    let stores = [refusing(|| Store::open(&dirs[0], Options { pieces: true, ..manual() }))?, Store::open(&dirs[1], manual())?];
    both(&stores, &[sp("t", "L", 1_200, "l again", "")], true)?;
    assert_eq!((testing::piece_counts(&stores[0])[18], testing::rebuild_counts(&stores[0])[1]), (1, 0), "row 2 proved: no rebuild");
    both(&stores, &[sp("t", "O", 1_000, "o again", "")], true)?;
    assert_eq!((testing::piece_counts(&stores[0])[17], testing::rebuild_counts(&stores[0])[1]), (1, 1), "row 2 found the pointer: a rebuild");
    check(&stores, "row 2", &[Text::phrase("aw2 aw3"), Text::words("again")])?;
    close(stores, dirs)
}

/// A store is opened again and every trace is sent again (an import that runs twice): in one batch, in two, and with the
/// spans the other way round; the same texts, and other ones. The old versions all go, so no hour is written twice,
/// nothing is loaded, and no old version is looked up; the new versions share among themselves as in a new trace.
#[test]
fn a_trace_that_is_sent_again_is_written_once() -> Result<()> {
    for (tag, size, parts, turned) in [("same", 50, 1, false), ("other", 60, 1, false), ("two-batches", 60, 2, false), ("turned", 60, 1, true)] {
        let (stores, dirs) = two(&format!("again-{tag}"), &manual())?;
        for t in 0..3 {
            both(&stores, &chat(&format!("t{t}"), t * 1000, 8, 50), false)?;
        }
        let [x, y] = stores;
        x.close()?;
        y.close()?;
        let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], manual())?];
        for st in &stores {
            let mut spans: Vec<Span> = (0..3).flat_map(|t| chat(&format!("t{t}"), t * 1000, 8, size)).collect();
            if turned {
                spans.reverse();
            }
            for part in spans.chunks(spans.len().div_ceil(parts)) {
                st.upsert(part.to_vec())?;
            }
            st.commit()?;
        }
        let (c, r) = (testing::piece_counts(&stores[0]), testing::rebuild_counts(&stores[0]));
        if parts == 1 {
            assert_eq!((c[16], c[17], c[18], c[24], c[27], r[1]), (0, 0, 0, 0, 0, 0), "{tag}: hard cases, old versions looked at, loads, documents read, rebuilds: {c:?}");
        }
        // The line between two batches cuts one trace: at its first batch the spans of the second still point to the old
        // versions, so its hour is written again, whole. The other two traces share.
        assert_eq!(r[1], parts as u64 - 1, "{tag}: rebuilds");
        assert!(c[3] > if parts == 1 { 50 } else { 30 }, "{tag}: the new versions share: {c:?}");
        check(&stores, tag, &finds())?;
        // The next writes of the traces: a new span, and an update of one.
        let more = |t: i64| chat(&format!("t{t}"), t * 1000, 10, size).split_off(7);
        for t in 0..3 {
            both(&stores, &more(t), true)?;
        }
        check(&stores, &format!("{tag}, and more"), &finds())?;
        close(stores, dirs)?;
    }
    Ok(())
}

/// As many writes as a trace has spans look like the trace sent again, and are not: an update of the owner of a text with
/// new spans next to it, while the span that points to the owner stays. The commit finds the pointer and writes the hour
/// again, whole. Then the same with an owner that nothing points to; then the spans that stayed get updates too: the
/// table of the trace does not know their pieces.
#[test]
fn a_trace_that_only_looks_sent_again_keeps_every_text() -> Result<()> {
    let (stores, dirs) = two("looks-again", &manual())?;
    let (a, b) = (words("a", 300), words("b", 300));
    let base = |t: &str| [sp(t, "O", 1_000, &a, ""), sp(t, "P", 1_100, &a, ""), sp(t, "Q", HOUR, &b, ""), sp(t, "R", HOUR + 1, &b, ""), sp(t, "L", 1_200, &words("l", 300), "")];
    for t in ["t", "u", "v"] {
        both(&stores, &base(t), false)?;
    }
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], manual())?];
    let new = |t: &str, tag: &str| (0..6).map(|i| sp(t, &format!("{tag}{i}"), 1_300 + i, &a, "")).collect::<Vec<_>>();
    let rebuilt = || testing::rebuild_counts(&stores[0])[1];
    let finds = [Text::phrase("aw2 aw3"), Text::phrase("bw2 bw3"), Text::phrase("zw2 zw3"), Text::prefix("lw29")];
    let z = words("z", 300);
    // The owner goes, P stays and points to it.
    let mut spans = vec![sp("t", "O", 1_000, &z, "")];
    spans.extend(new("t", "n"));
    both(&stores, &spans, true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[17], c[18], rebuilt()), (0, 1, 0, 1), "P points to the old O: {c:?}");
    check(&stores, "the owner of a text that stays", &finds)?;
    // Nothing points to L: proved, no rebuild.
    let mut spans = vec![sp("u", "L", 1_200, &z, "")];
    spans.extend(new("u", "n"));
    both(&stores, &spans, true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[17], c[18], rebuilt()), (0, 1, 1, 1), "nothing points to L: {c:?}");
    assert!(c[3] > 0, "the new spans of u share: {c:?}");
    check(&stores, "an owner that nothing points to", &finds)?;
    // The traces have tables now, which do not know the pieces of the versions that stayed.
    both(&stores, &[sp("u", "R", HOUR + 1, &z, "")], true)?;
    assert_eq!(rebuilt(), 1, "R only pointed");
    both(&stores, &[sp("u", "Q", HOUR, &b, "a new output"), sp("u", "S", HOUR + 2, &b, "")], true)?;
    assert_eq!(rebuilt(), 1, "nothing points to Q any more");
    both(&stores, &[sp("u", "O", 1_000, &a, "done")], true)?;
    assert_eq!(rebuilt(), 2, "P points to the old O of u");
    check(&stores, "updates of the spans that stayed", &finds)?;
    // A trace that grows by as many NEW spans as it has: it loads, and shares with the spans it had.
    let loads = testing::piece_counts(&stores[0])[24];
    both(&stores, &new("v", "n"), true)?;
    assert_eq!(testing::piece_counts(&stores[0])[24], loads + 1, "a growing trace is not taken for one that is sent again");
    check(&stores, "a trace that grows", &finds)?;
    close(stores, dirs)
}

/// Two upserts of one span in one commit, the hour dirty (planted bug 7 of change 3b-2). The first upsert of the
/// owner O, which P points to, with a changed input, is a hard case of row 1: its hour is dirty, and O's new version is written to the
/// dirty hour (not planned: its piece part is not known). The second upsert of O finds that pending version: it
/// went to a dirty hour, so it is neither row 1 nor row 2: it is NOT looked up in the index as an old committed
/// version (that look finds the version of the last commit, which the first upsert has replaced already). One hard
/// case, no row 2, one rebuild; the texts are right.
#[test]
fn a_pending_version_of_a_dirty_hour_is_not_looked_up() -> Result<()> {
    let (stores, dirs) = two("pending-dirty", &manual())?;
    let a = words("a", 1500);
    let p = format!("{a}{}", words("p", 30));
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &p, "")], false)?;
    let before = testing::piece_counts(&stores[0]);
    // The first upsert changes the input (a text that did not change keeps its part since gate 3c: no hard case).
    for st in &stores {
        st.upsert(vec![sp("t", "O", 1_000, &words("b", 300), "one")])?;
        st.upsert(vec![sp("t", "O", 1_000, &a, "two")])?;
        st.commit()?;
    }
    let after = testing::piece_counts(&stores[0]);
    assert_eq!((after[16] - before[16], after[17] - before[17]), (1, 0), "hard cases of row 1 and of row 2");
    assert_eq!(testing::rebuild_counts(&stores[0])[1], 1, "one rebuild");
    assert_eq!(stores[0].get_span("t", "O")?.map(|s| s.output), Some("two".to_string()));
    assert_eq!(stores[0].get_span("t", "P")?.map(|s| s.input), Some(p));
    check(&stores, "two upserts in a dirty hour", &[Text::phrase("aw2 aw3"), Text::words("two")])?;
    close(stores, dirs)
}

/// An owner that moves to another hour (planted bug 3 of change 3b-2): O, which P points to, is written again with
/// the same text at a start in the hour after, and in a second trace in the hour before. Its old version is lost in
/// its OLD hour: that hour is dirty and rebuilt (P is written whole), not the new one. Once with the trace in the
/// cache (row 1), once after a reopen (row 2, from the index).
#[test]
fn an_owner_moves_to_another_hour() -> Result<()> {
    for reopen in [false, true] {
        let tag = if reopen { "move-hour-reopen" } else { "move-hour" };
        let (stores, dirs) = two(tag, &manual())?;
        let a = words("a", 1500);
        let p = format!("{a}{}", words("p", 30));
        let start = |t: &str| if t == "t" { HOUR + 1_000 } else { HOUR + 5_000 };
        for t in ["t", "u"] {
            both(&stores, &[sp(t, "O", start(t), &a, ""), sp(t, "P", start(t) + 100, &p, "")], false)?;
        }
        assert!(testing::pieces_of(&stores[0])?.iter().any(|x| x.span_id == "P" && !x.pointers.is_empty()), "P points to O");
        let stores = if reopen {
            let [x, y] = stores;
            x.close()?;
            y.close()?;
            [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], manual())?]
        } else {
            stores
        };
        // t: one hour later; u: one hour earlier.
        both(&stores, &[sp("t", "O", 2 * HOUR + 1_000, &a, "later"), sp("u", "O", 5_000, &a, "earlier")], true)?;
        let rows = testing::piece_counts(&stores[0]);
        assert_eq!(rows[16] + rows[17], 2, "{tag}: two hard cases (row 1 or row 2): {rows:?}");
        assert_eq!(testing::rebuild_counts(&stores[0])[1], 2, "{tag}: the two old hours are rebuilt");
        for t in ["t", "u"] {
            assert_eq!(stores[0].get_span(t, "P")?.map(|s| s.input), Some(p.clone()), "{tag}: the text of P of {t}");
        }
        check(&stores, tag, &[Text::phrase("aw2 aw3"), Text::words("later"), Text::prefix("pw2")])?;
        close(stores, dirs)?;
    }
    Ok(())
}

/// The calls of `a_batch_with_a_pointer_another_trace_and_an_owner_update`: the first commit, and the batch. The
/// batch: Q points to O (trace t, hour 0), y is of another trace, then O itself is written again (a hard case of row
/// 1: O is POINTED by P and by Q). `two`: the batch also writes O2 again (pointed by P2, hour 1): two dirty hours.
fn batch_calls(two: bool) -> (Vec<Span>, Vec<Span>) {
    let (a, b) = (words("a", 1500), words("b", 1500));
    let session = |mut s: Span, id: &str| {
        s.session_id = Some(id.into());
        s.input_tokens = 7;
        s
    };
    let first = vec![
        session(sp("t", "O", 1_000, &a, ""), "s1"),
        sp("t", "P", 1_100, &format!("{a}{}", words("p", 30)), ""),
        sp("t", "O2", HOUR + 1_000, &b, ""),
        sp("t", "P2", HOUR + 1_100, &format!("{b}{}", words("q", 30)), ""),
        session(sp("u", "x", 2_000, &words("u", 300), ""), "s2"),
    ];
    let mut batch = vec![
        sp("t", "Q", 1_200, &format!("{a}{}", words("r", 30)), ""),
        session(sp("v", "y", 3_000, &words("v", 300), ""), "s2"),
        session(sp("t", "O", 1_000, &a, "the owner again"), "s1"),
    ];
    if two {
        batch.push(sp("t", "O2", HOUR + 1_000, &b, "the second owner again"));
    }
    (first, batch)
}

/// The child half of `a_batch_with_a_pointer_another_trace_and_an_owner_update`. Does nothing unless that test
/// started it.
#[test]
fn a_batch_with_a_pointer_another_trace_and_an_owner_update_child() -> Result<()> {
    let Ok(dir) = std::env::var("MAGPIE_POINTERS_CHILD_DIR") else { return Ok(()) };
    testing::CUT_ALL.set(true); // as `dir`
    let durability = if std::env::var("MAGPIE_POINTERS_CHILD_DURABILITY").as_deref() == Ok("disk") { Durability::Disk } else { Durability::Os };
    let (first, batch) = batch_calls(std::env::var_os("MAGPIE_POINTERS_CHILD_TWO").is_some());
    let st = Store::open(&dir, Options { pieces: true, durability, ..manual() })?;
    st.write(first)?;
    st.commit()?;
    st.upsert(batch)?;
    testing::ABORT_BETWEEN_COMMITS.store(true, std::sync::atomic::Ordering::Relaxed);
    st.commit()?;
    unreachable!("the commit did not stop the process");
}

/// 12.2: a batch with a pointer, a span of another trace and the update of the owner the pointer names, in one
/// commit that is killed between its two commits (the traces index has it, the span index does not); and again with
/// two dirty hours in the batch. After the reopen (the repair, then the replay of the write log with its rebuild):
/// every read, the sessions and the saved sums are those of a control store that got the same calls with pieces off
/// and no crash; the invariants hold; a read-only open sees the same; `on_commit` gets the next commit point, and
/// its files are there.
#[test]
fn a_batch_with_a_pointer_another_trace_and_an_owner_update() -> Result<()> {
    for (durability, two) in [("os", false), ("disk", false), ("os", true), ("disk", true)] {
        let tag = format!("batch-crash-{durability}-{}", if two { "two" } else { "one" });
        let d = dir(&tag);
        let out = std::process::Command::new(std::env::current_exe()?)
            .args(["a_batch_with_a_pointer_another_trace_and_an_owner_update_child", "--exact", "--test-threads=1", "--nocapture"])
            .env("MAGPIE_POINTERS_CHILD_DIR", &d)
            .env("MAGPIE_POINTERS_CHILD_DURABILITY", durability)
            .envs(two.then_some(("MAGPIE_POINTERS_CHILD_TWO", "1")))
            .output()?;
        assert!(!out.status.success(), "{tag}: the child did not stop: {}", String::from_utf8_lossy(&out.stderr));
        testing::READ_WAIT_MS.store(200, std::sync::atomic::Ordering::Relaxed);
        assert!(Store::open(&d, Options { read_only: true, ..Default::default() }).is_err(), "{tag}: read-only opened a half-done commit");
        let st = Store::open(&d, Options { pieces: true, ..manual() })?;
        assert!(testing::rebuild_counts(&st)[10] >= 1 + two as u64, "{tag}: the replay rebuilt the dirty hours: {:?}", testing::rebuild_counts(&st));
        let c = dir(&format!("{tag}-control"));
        let control = Store::open(&c, manual())?;
        let (first, batch) = batch_calls(two);
        control.write(first)?;
        control.commit()?;
        control.upsert(batch)?;
        control.commit()?;
        let stores = [st, control];
        check(&stores, &tag, &[Text::phrase("aw2 aw3"), Text::words("again"), Text::prefix("rw1"), Text::contains("w29 b")])?;
        let other = |st: &Store| -> Result<String> {
            let sessions = st.find_sessions(&SessionQuery { limit: 100, ..Default::default() })?;
            let sums = st.aggregate(&Filter::default(), GroupBy::Time { bucket_ms: HOUR }, &[Metric::InputTokens, Metric::ErrorCount])?;
            Ok(format!("{sessions:?} {:?} {:?} {sums:?}", st.get_session("s1")?, st.get_session("s2")?))
        };
        assert_eq!(other(&stores[0])?, other(&stores[1])?, "{tag}: the sessions and the saved sums");
        for t in ["t", "u", "v"] {
            assert_eq!(stores[0].get_trace(t)?, stores[1].get_trace(t)?, "{tag}: trace {t}");
        }
        // `on_commit` gives the point of now at once, then the point of each commit: its files are there when the
        // hook runs (a merge may take them away after).
        let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (keep, root) = (got.clone(), magpiedb::testing::live(&d));
        stores[0].on_commit(move |cp| {
            let files = cp.files().unwrap();
            keep.lock().unwrap().push(!files.is_empty() && files.iter().all(|f| root.join(f).exists()));
        })?;
        stores[0].write(vec![sp("w", "z", 4_000, "after the crash", "")])?;
        stores[0].commit()?;
        assert_eq!(*got.lock().unwrap(), [true, true], "{tag}: the commit points after the reopen, and their files");
        let [st, control] = stores;
        let spans = st.span_count();
        st.close()?;
        let ro = Store::open(&d, Options { read_only: true, ..Default::default() })?;
        assert_eq!((ro.span_count(), ro.get_span("t", "Q")?.map(|s| s.input)), (spans, Some(format!("{}{}", words("a", 1500), words("r", 30)))), "{tag}: read-only");
        drop(ro);
        control.close()?;
        std::fs::remove_dir_all(&d)?;
        std::fs::remove_dir_all(&c)?;
    }
    Ok(())
}

/// The pieces of a text by the store's cutter, as their bytes (no end bytes).
fn cut_pieces(t: &str) -> Vec<String> {
    let c = internals::Cutter::new(internals::TARGET).cut(t);
    let mut from = 0;
    c.pieces
        .iter()
        .map(|&(to, _)| {
            let s = t[from..to].to_string();
            from = to;
            s
        })
        .collect()
}

/// Planted bug 17 of change 3b-2: two pieces of two owners whose numbers follow each other are no glued pair. A and
/// B are written in one batch, so B's first piece has the number after A's last; P sends A then B: its recipe has
/// the two numbers next to each other, and the seam between them needs its stitch (I3): the check of GLUED, not the
/// numbers alone. (A ends where the cutter cuts, with no end bytes, so P's pieces are A's and then B's.)
#[test]
fn two_owners_with_numbers_that_follow_each_other() -> Result<()> {
    let long: String = (0..4000).map(|i| format!("gw{} ", i * 7919 % 10007)).collect();
    let (a, b) = (1..cut_pieces(&long).len() - 2)
        .filter_map(|j| {
            let at: usize = cut_pieces(&long)[..j].iter().map(String::len).sum();
            let (a, b) = (long[..at].trim_end().to_string(), long[long[..at].trim_end().len()..].to_string());
            let (pa, pb, pp) = (cut_pieces(&a), cut_pieces(&b), cut_pieces(&format!("{a}{b}")));
            let no_end = internals::Cutter::new(internals::TARGET).cut(&a).end == a.len();
            (no_end && pa.len() >= 2 && pb.len() >= 2 && pp.len() >= pa.len() + pb.len() && pp[..pa.len()] == pa[..] && pp[pa.len()..pa.len() + pb.len()] == pb[..]).then_some((a, b))
        })
        .next()
        .expect("a place where A ends at a cut with no end bytes and B's pieces follow");
    let (stores, dirs) = two("numbers-follow", &manual())?;
    both(&stores, &[sp("t", "A", 1_000, &a, ""), sp("t", "B", 1_100, &b, "")], false)?;
    let (ra, rb) = (piece_row(&stores[0], "t", "A")?, piece_row(&stores[0], "t", "B")?);
    let (last_a, first_b) = (*ra.texts[0].own.last().unwrap(), rb.texts[0].own[0]);
    assert_eq!(first_b, last_a + 1, "B's first piece has the number after A's last");
    both(&stores, &[sp("t", "P", 1_200, &format!("{a}{b}"), "")], false)?;
    let p = piece_row(&stores[0], "t", "P")?;
    assert!(p.texts[0].recipe.windows(2).any(|w| w == [last_a, first_b]), "P's recipe has the two numbers next to each other");
    let seen = check(&stores, "two owners with numbers that follow each other", &[Text::phrase(&format!("{} {}", a.split_whitespace().last().unwrap(), b.split_whitespace().next().unwrap()))])?;
    assert!(seen[4] >= 1, "the seam has its stitch: {seen:?}");
    close(stores, dirs)
}

/// Planted bug 18 of change 3b-2: a text whose first own piece has fewer than 200 characters (3-byte characters)
/// and then a pointer piece: the pointer starts inside the first 200 characters, so the stored preview is there,
/// though the text does not start with a pointer (I-check of the stored preview; a page with previews of 200
/// characters reads no owner).
#[test]
fn a_stored_preview_after_an_own_han_start() -> Result<()> {
    let han = |n: usize, k: usize| -> String { (0..n).map(|i| char::from_u32(0x4E00 + ((i * 37 + k * 101) % 2000) as u32).unwrap()).collect::<String>() };
    // X: an owner text of Han words; P: a Han start of its own, then X. Found by the cutter: P's pieces from X's
    // second piece on are X's, and the first of them starts before character 200 of P.
    let x: String = (0..400).map(|i| format!("{} ", han(5, i))).collect();
    let px = cut_pieces(&x);
    let (start, p) = (1..60)
        .filter_map(|k| {
            let start: String = (0..k).map(|i| format!("{} ", han(3, 1000 + i))).collect();
            let p = format!("{start}{x}");
            let pp = cut_pieces(&p);
            let first = pp.iter().position(|q| px[1..].contains(q))?;
            let chars = pp[..first].concat().chars().count();
            (first >= 1 && chars > 0 && chars < KEPT_PREVIEW_CHARS && !px.contains(&pp[0])).then_some((start, p))
        })
        .next()
        .expect("a Han start after which a piece of X begins before character 200");
    let _ = start;
    let (stores, dirs) = two("han-preview", &manual())?;
    both(&stores, &[sp("t", "X", 1_000, &x, "")], false)?;
    both(&stores, &[sp("t", "P", 1_100, &p, "")], false)?;
    let row = piece_row(&stores[0], "t", "P")?;
    assert!(row.texts[0].has_recipe && !row.texts[0].own.is_empty(), "P has own pieces and a pointer");
    assert!(row.texts[0].preview.is_some(), "a pointer inside the first 200 characters: the stored preview is there");
    let before = testing::owner_counts(&stores[0]);
    let page = stores[0].search_query(&SearchQuery { limit: 10, preview_chars: Some(KEPT_PREVIEW_CHARS), ..Default::default() })?;
    assert!(page.spans.iter().any(|s| s.span_id == "P"));
    assert_eq!(testing::owner_counts(&stores[0])[3] - before[3], 0, "a page with previews of 200 characters reads no owner");
    check(&stores, "a Han start and a pointer", &[Text::words(&han(5, 3))])?;
    close(stores, dirs)
}

/// 3.6 and 4.1: a retry by `upsert` with the same texts keeps both, in a commit of its own and in the batch of the old
/// version (where the old text is in memory and its bytes are compared); a text of pointers only has no own run: it is
/// planned again, to the same part. Then an owner whose output repeats its input (a pointer to the span itself) is
/// written again with a new input and the same output: the output's trial fails (its pointers named the old input,
/// which is lost), so it is planned again; the texts are right.
#[test]
fn a_retry_keeps_every_text() -> Result<()> {
    let (stores, dirs) = two("retry", &manual())?;
    let (a, b) = (words("a", 900), words("b", 900));
    both(&stores, &[sp("t", "O", 1_000, &a, &b), sp("t", "P", 1_100, &format!("{a}{}", words("p", 30)), "")], true)?;
    let before = piece_row(&stores[0], "t", "O")?;
    both(&stores, &[sp("t", "O", 1_000, &a, &b)], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[20], c[16], testing::rebuild_counts(&stores[0])[1]), (2, 0, 0), "both texts kept: {c:?}");
    assert_eq!(piece_row(&stores[0], "t", "O")?.texts, before.texts, "the same part of the document");
    // In one batch with its old version: the old texts are in memory, the bytes are compared.
    for st in &stores {
        st.upsert(vec![sp("t", "Q", 2_000, &format!("{b}{}", words("q", 30)), ""), sp("t", "Q", 2_000, &format!("{b}{}", words("q", 30)), "x")])?;
        st.commit()?;
    }
    assert_eq!(testing::piece_counts(&stores[0])[20], 3, "kept in the batch of its old version");
    check(&stores, "a retry", &[Text::phrase("aw3 aw4"), Text::words("bw800"), Text::prefix("qw2")])?;
    // A pointer to the span itself: the output of S repeats its input.
    let (x, y) = (words("x", 900), words("y", 900));
    both(&stores, &[sp("t", "S", 3_000, &x, &format!("{x}{}", words("s", 40)))], true)?;
    assert!(piece_row(&stores[0], "t", "S")?.texts[1].has_recipe, "the output points to the input of S");
    let failed = testing::piece_counts(&stores[0])[22];
    both(&stores, &[sp("t", "S", 3_000, &y, &format!("{x}{}", words("s", 40)))], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[22] - failed, c[20], c[16]), (1, 3, 0), "the trial of the output failed: its old input is lost; no hard case: {c:?}");
    check(&stores, "a pointer to the span itself", &[Text::phrase("xw3 xw4"), Text::words("yw7 sw3")])?;
    close(stores, dirs)
}

/// 3.6 (the trial leaves no trace, the part of 12.2 `failed_keep_has_no_side_effects` for a span): one kept text and
/// one hard text in one span. O's input is sent again, its output changes and P points to the old output: a hard
/// case of row 1. The hour is dirty, so nothing of the input's trial is put in: no text is kept, the span takes no
/// number (`next_piece` of the commit is the one before), and the rebuild writes the hour whole.
#[test]
fn a_kept_text_next_to_a_hard_text() -> Result<()> {
    let (stores, dirs) = two("kept-and-hard", &manual())?;
    let (a, b) = (words("a", 900), words("b", 900));
    both(&stores, &[sp("t", "O", 1_000, &a, &b), sp("t", "P", 1_100, &format!("{b}{}", words("p", 30)), "")], false)?;
    let next = next_piece(&dirs[0]);
    both(&stores, &[sp("t", "O", 1_000, &a, &words("c", 900))], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[20], c[16], testing::rebuild_counts(&stores[0])[1]), (0, 1, 1), "no text kept, a hard case of row 1, one rebuild: {c:?}");
    assert_eq!(next_piece(&dirs[0]), next, "the span took no number");
    check(&stores, "a kept text next to a hard text", &[Text::phrase("aw3 aw4"), Text::words("cw7"), Text::prefix("pw2")])?;
    close(stores, dirs)
}

/// Planted bug "a text is kept when only its entries agree (no hash of the text)" (gate 3c): two texts that differ in
/// a copy. A and A' each have a first piece under 512 bytes (l0, l0') and a short tail t. O sends A then more (B):
/// its first piece is a copy of l0 (a run of repeats under 512 bytes: own text, F59), the rest is own. O is written
/// again with A' + B: it differs in the copy only, so every entry of the trial agrees (the copy l0' is own at the
/// same place), but the hash of the text differs: NOT kept. Then O with A' + B again: kept. (Nothing points to a
/// copy, so no read shows the bug: the count of texts kept does.)
#[test]
fn a_text_that_differs_in_a_copy_is_not_kept() -> Result<()> {
    // The first piece of a text of made-up words, when it is under 512 bytes.
    let first = |tag: &str| (0..200).map(|k| cut_pieces(&words(&format!("{tag}{k}"), 400))[0].clone()).find(|p| p.len() < 512).expect("a first piece under 512 bytes");
    // A piece ends at the end of a word: the tail starts with a space.
    let (l0, l1, t, more) = (first("l"), first("m"), format!(" {}", words("tail", 12)), words("more", 400));
    let (a, a2) = (format!("{l0}{t}"), format!("{l1}{t}"));
    let (o, o2) = (format!("{a}{more}"), format!("{a2}{more}"));
    let (po, po2) = (cut_pieces(&o), cut_pieces(&o2));
    assert!(cut_pieces(&a)[0] == l0 && cut_pieces(&a2)[0] == l1 && po[0] == l0 && po2[0] == l1 && po[1..] == po2[1..], "the two texts differ in their first piece only");
    let (stores, dirs) = two("copy-differs", &manual())?;
    both(&stores, &[sp("t", "A", 1_000, &a, ""), sp("t", "A2", 1_001, &a2, "")], false)?;
    both(&stores, &[sp("t", "O", 1_100, &o, "")], false)?;
    let c = testing::piece_counts(&stores[0]);
    assert!(c[4] >= 1 && !piece_row(&stores[0], "t", "O")?.texts[0].has_recipe, "O's first piece is a copy: own text, no pointer: {c:?}");
    both(&stores, &[sp("t", "O", 1_100, &o2, "")], true)?;
    assert_eq!(testing::piece_counts(&stores[0])[20], 0, "a text that differs in a copy is not kept");
    check(&stores, "a text that differs in a copy", &[Text::phrase("tailw3 tailw4"), Text::words("morew9")])?;
    both(&stores, &[sp("t", "O", 1_100, &o2, "x")], true)?;
    assert_eq!(testing::piece_counts(&stores[0])[20], 1, "the same text again: kept");
    check(&stores, "the same text again", &[Text::phrase("tailw3 tailw4"), Text::words("morew9")])?;
    close(stores, dirs)
}

/// Planted bug "a text is kept with two live copies" (gate 3c, 3.6: "not one old document"). The span s is written
/// two times (`write`), with A and with D, each its own pieces. An `upsert` of s with A: not kept (the hash of A is
/// the text of one copy: counted), every copy is lost and proved (nothing points to them), A is planned again. A
/// later span with D has no old number of D to point to: the invariants and the texts.
#[test]
fn a_text_is_not_kept_with_two_copies() -> Result<()> {
    let (stores, dirs) = two("two-copies-keep", &manual())?;
    let (a, d) = (words("a", 900), words("d", 900));
    both(&stores, &[sp("t", "s", 1_000, &a, "")], false)?;
    both(&stores, &[sp("t", "s", 1_000, &d, "")], false)?;
    both(&stores, &[sp("t", "s", 1_000, &a, "again")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[20], c[23], c[16], testing::rebuild_counts(&stores[0])[1]), (0, 1, 0, 0), "two copies: not kept, both lost and proved: {c:?}");
    both(&stores, &[sp("t", "X", 1_100, &format!("{d}{}", words("x", 30)), "")], false)?;
    check(&stores, "two copies, then a text of the second", &[Text::phrase("aw3 aw4"), Text::phrase("dw3 dw4"), Text::words("xw7")])?;
    close(stores, dirs)
}

/// Planted bug "a text is kept over an hour line" (gate 3c, 3.6: the pieces are of the old hour). The identity of a
/// piece has its hour, so the hash of a text in another hour differs; a test hook (`testing::PIECE_HASH`) gives
/// every piece a hash of its bytes alone, so the text has one hash in both hours. O, which P points to, is written
/// again with the same input one hour later: not kept, its old hour is a hard case and rebuilt; P reads right.
#[test]
fn a_text_is_not_kept_over_an_hour_line() -> Result<()> {
    fn hook(b: &[u8]) -> Option<u128> {
        // FNV-1a of the bytes, 128 bits: no hour.
        Some(b.iter().fold(0x6c62272e07bb014262b821756295c58d_u128, |h, x| (h ^ *x as u128).wrapping_mul(0x0000000001000000000000000000013B)))
    }
    testing::PIECE_HASH.set(Some(hook));
    let made = two("hour-line", &manual());
    testing::PIECE_HASH.set(None);
    let (stores, dirs) = made?;
    let a = words("a", 900);
    let p = format!("{a}{}", words("p", 30));
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &p, "")], false)?;
    both(&stores, &[sp("t", "O", HOUR + 1_000, &a, "later")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[20], c[16], testing::rebuild_counts(&stores[0])[1]), (0, 1, 1), "another hour: not kept, the old hour rebuilt: {c:?}");
    assert_eq!(stores[0].get_span("t", "P")?.map(|s| s.input), Some(p));
    check(&stores, "over an hour line", &[Text::phrase("aw3 aw4"), Text::words("later"), Text::prefix("pw2")])?;
    close(stores, dirs)
}

/// 3.6, "when it does not apply": a trace that does not share (after a reopen it is not in the cache, and its load is
/// refused: a test hook) writes whole texts, and an `upsert` with the same input keeps nothing (row 2 decides: a pointer
/// in the index, one rebuild).
#[test]
fn a_trace_that_does_not_share_keeps_no_text() -> Result<()> {
    let (stores, dirs) = two("no-share-keep", &manual())?;
    let task = words("task", 400);
    both(&stores, &[sp("t", "root", 1_000, &task, ""), sp("t", "child", 1_100, &format!("{task}{}", words("c", 40)), ""), sp("t", "more", 1_200, "a third span", "")], true)?;
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    let stores = [refusing(|| Store::open(&dirs[0], Options { pieces: true, ..manual() }))?, Store::open(&dirs[1], manual())?];
    both(&stores, &[sp("t", "root", 1_000, &task, &words("done", 80)), sp("t", "late", HOUR + 1, &task, &words("late", 80))], true)?;
    let c = testing::piece_counts(&stores[0]);
    // four whole texts; at the commit row 2 finds the child's pointer to the old root
    assert_eq!((c[20], c[17], c[19], c[10], testing::rebuild_counts(&stores[0])[1]), (0, 1, 0, 4, 1), "not shared: row 2, one rebuild, whole texts: {c:?}");
    both(&stores, &[sp("t", "late", HOUR + 1, &task, &words("late", 80))], true)?;
    assert_eq!((testing::piece_counts(&stores[0])[20], testing::piece_counts(&stores[0])[10]), (0, 6), "the same texts again: whole, nothing kept");
    check(&stores, "a trace that does not share", &[Text::phrase("taskw3 taskw4"), Text::words("donew7"), Text::prefix("latew7")])?;
    close(stores, dirs)
}

/// 3.6: a failed trial loses its old run, and the trial of the other text runs again. S's output repeats its input
/// (pointers to the span itself). In ONE batch S is written again with an input of the same hash but other bytes (a
/// test hook: the hash of a piece is of its bytes in small letters) and the same output. The input's trial fails (the
/// old text is in memory: the bytes are compared); its run is lost; the output's trial, which passed before, now
/// fails too (its pointers named that run): both are planned again. The texts and the invariants hold.
#[test]
fn a_failed_trial_runs_the_other_again() -> Result<()> {
    fn hook(b: &[u8]) -> Option<u128> {
        Some(b.iter().fold(0x6c62272e07bb014262b821756295c58d_u128, |h, x| (h ^ x.to_ascii_lowercase() as u128).wrapping_mul(0x0000000001000000000000000000013B)))
    }
    let x = words("a", 900);
    let x2 = x.replacen("aw1 ", "Aw1 ", 1);
    let out = format!("{x}{}", words("s", 40));
    assert!(x2 != x && cut_pieces(&x2).len() == cut_pieces(&x).len(), "the same cut, other bytes");
    testing::PIECE_HASH.set(Some(hook));
    let made = two("trial-again", &manual());
    testing::PIECE_HASH.set(None);
    let (stores, dirs) = made?;
    both(&stores, &[sp("t", "S", 1_000, &x, &out), sp("t", "S", 1_000, &x2, &out)], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[20], c[22], c[16]), (0, 2, 0), "both trials failed (the output's in the second round), no hard case: {c:?}");
    check(&stores, "a failed trial and the other again", &[Text::phrase("aw2 aw3"), Text::words("Aw1"), Text::prefix("sw3")])?;
    close(stores, dirs)
}

/// D159 with two kept texts (the review of gate 3c, finding 1). A span S whose input points to its own output: input
/// a / output b, then input b + c / output b (the output is kept, the new input points to it: the span itself, no
/// POINTED). Then S again with both texts unchanged: both are kept. A kept text must not see the other kept text of
/// the same span as another span's (its entries said the version before), or POINTED is set and never cleared. Then
/// the output changes with the input kept: nothing points to the old output but S itself: no hard case, no rebuild.
#[test]
fn two_kept_texts_of_one_span_set_no_pointed() -> Result<()> {
    let (stores, dirs) = two("both-kept-self", &manual())?;
    let (a, b) = (words("a", 900), words("b", 900));
    let input = format!("{b}{}", words("c", 60));
    both(&stores, &[sp("t", "S", 1_000, &a, &b)], true)?;
    both(&stores, &[sp("t", "S", 1_000, &input, &b)], true)?;
    assert!(piece_row(&stores[0], "t", "S")?.texts[0].has_recipe, "the new input points to the output of S");
    both(&stores, &[sp("t", "S", 1_000, &input, &b)], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!(c[20], 3, "the output, then both texts kept: {c:?}");
    both(&stores, &[sp("t", "S", 1_000, &input, &words("new", 900))], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[16], testing::rebuild_counts(&stores[0])[1]), (0, 0), "D159: no other span points into the old output: no hard case, no rebuild: {c:?}");
    check(&stores, "two kept texts of one span", &[Text::phrase("bw3 bw4"), Text::words("neww9")])?;
    close(stores, dirs)
}

/// The compare of the whole old text in one batch (planted bug 8 of gate 3c; the review of 3c, finding 2, found the
/// path). In ONE batch: A sends a short text L (one piece, under 512 bytes); O sends L and then more: its L is a copy
/// (a run of repeats under 512 bytes: own text, an entry with no identity of its own); then O again with only the
/// case of its first letter changed. A test hook (`testing::PIECE_HASH`) makes the hash of a piece blind to case, so
/// the two texts of O have one hash. The trial alone would keep the text: the changed copy hits A's entry (outside
/// O's run), whose bytes differ, so it is a copy again at the same place. The old text of O is in memory and its
/// bytes differ: not kept (counted: the same hash, the trial failed).
#[test]
fn a_copy_that_differs_in_one_batch_is_not_kept() -> Result<()> {
    fn hook(b: &[u8]) -> Option<u128> {
        Some(b.iter().fold(0x6c62272e07bb014262b821756295c58d_u128, |h, x| (h ^ x.to_ascii_lowercase() as u128).wrapping_mul(0x0000000001000000000000000000013B)))
    }
    let l = (0..200).map(|k| cut_pieces(&words(&format!("l{k}"), 400))[0].clone()).find(|p| p.len() < 512).expect("a first piece under 512 bytes");
    let o = format!("{l} {}", words("more", 400));
    let o2 = format!("{}{}", o[..1].to_ascii_uppercase(), &o[1..]);
    assert!(o2 != o && cut_pieces(&o)[0] == l && cut_pieces(&o2).len() == cut_pieces(&o).len(), "the same cut, other bytes");
    testing::PIECE_HASH.set(Some(hook));
    let made = two("copy-one-batch", &manual());
    testing::PIECE_HASH.set(None);
    let (stores, dirs) = made?;
    both(&stores, &[sp("t", "A", 1_000, &l, ""), sp("t", "O", 1_100, &o, ""), sp("t", "O", 1_100, &o2, "")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert!(c[4] >= 1, "O's first piece is a copy: {c:?}");
    assert_eq!((c[20], c[22]), (0, 1), "the same hash, other bytes in one batch: not kept: {c:?}");
    assert_eq!(stores[0].get_span("t", "O")?.map(|s| s.input), Some(o2));
    check(&stores, "a copy that differs in one batch", &[Text::phrase("morew3 morew4"), Text::words("l0w1")])?;
    close(stores, dirs)
}

// ---------- Gate 3d: a trace that was not in the cache learns its table again (D246 to D249, D280, D281) ----------

/// Closes both stores and opens them again: the first with pieces and `opts`, the control with pieces off.
fn reopen(stores: [Store; 2], dirs: &[std::path::PathBuf; 2], opts: &Options) -> Result<[Store; 2]> {
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    Ok([Store::open(&dirs[0], Options { pieces: true, ..opts.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..opts.clone() })?])
}

/// Gate 3d: the calls of `row_2_after_a_reopen` with the load: the trace learns its table, so an `upsert` of a span
/// nothing points to is proved by row 1 (no look in the index), and one whose piece a span points to is a hard case of
/// row 1 (POINTED from the recipe of the other document): one rebuild.
#[test]
fn row_1_after_a_reopen_with_a_load() -> Result<()> {
    let (stores, dirs) = two("row1-load", &manual())?;
    let a = words("a", 300);
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &a, ""), sp("t", "L", 1_200, &words("l", 300), "")], false)?;
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &[sp("t", "L", 1_200, &format!("l again {}", words("m", 300)), "")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[17], c[18], c[16], testing::rebuild_counts(&stores[0])[1]), (1, 0, 0, 0, 0), "loaded; row 1 proved L: {c:?}");
    both(&stores, &[sp("t", "O", 1_000, "o again", "")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[16], c[17], testing::rebuild_counts(&stores[0])[1]), (1, 0, 1), "row 1 found P's pointer: one rebuild: {c:?}");
    check(&stores, "row 1 after a load", &[Text::phrase("aw2 aw3"), Text::words("again")])?;
    close(stores, dirs)
}

/// Gate 3d: the parent pattern over a reopen (a root and children that point to its input; close; the root again with
/// the same input and an output): the trace loads, the input keeps its part, no hard case, no rebuild. Before gate 3d:
/// row 2 found the children's pointers and rebuilt the hour. In hour 3: an identity made with another hour than the
/// document's is no match.
#[test]
fn a_reopen_then_the_parent_pattern_keeps() -> Result<()> {
    let (stores, dirs) = two("reopen-parent", &manual())?;
    let task = words("task", 400);
    // In hour 3, not 0: the identity of a loaded piece has the hour of its document (planted bug 4 of 3d).
    let at = 3 * HOUR;
    both(&stores, &[sp("t", "root", at + 1_000, &task, "")], true)?;
    both(&stores, &(0..3).map(|i| sp("t", &format!("child{i}"), at + 1_100 + i, &format!("{task}{}", words(&format!("c{i}"), 50)), "")).collect::<Vec<_>>(), true)?;
    let input = piece_row(&stores[0], "t", "root")?.texts[0].clone();
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &[sp("t", "root", at + 1_000, &task, &words("done", 80))], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[20], c[16], c[17], testing::rebuild_counts(&stores[0])[1]), (1, 1, 0, 0, 0), "loaded, kept, no hard case, no rebuild: {c:?}");
    assert_eq!(piece_row(&stores[0], "t", "root")?.texts[0], input, "the input keeps its part");
    check(&stores, "the parent pattern over a reopen", &[Text::phrase("taskw3 taskw4"), Text::words("c2w4"), Text::prefix("donew7")])?;
    close(stores, dirs)
}

/// Gate 3d: a second import of all but the last span of three chats (with the same texts, in a new process): every
/// trace loads, every text with own pieces is kept, no hour is rebuilt. (Of ALL their spans:
/// `a_trace_that_is_sent_again_is_written_once`.)
#[test]
fn a_second_import_rebuilds_no_hour() -> Result<()> {
    let (stores, dirs) = two("second-import", &manual())?;
    let chats = |n: usize| -> Vec<Span> { (0..3).flat_map(|t| chat(&format!("t{t}"), t * 1000, n, 50)).collect() };
    both(&stores, &chats(9), true)?;
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &chats(8), true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[16], c[17], c[10], testing::rebuild_counts(&stores[0])[1]), (3, 0, 0, 0, 0), "three loads, no hard case, no whole text, no rebuild: {c:?}");
    assert!(c[20] >= 20, "texts kept: {c:?}");
    check(&stores, "a second import", &finds())?;
    close(stores, dirs)
}

/// A client sends a span again after a restart (one of a long trace, the same in every field), and later spans point to
/// its pieces. The new process has not seen its text, so it is not cut: before, the commit wrote every span of the hour
/// again, whole. Now nothing is written. A span that differs in one field, with the same texts, is written and keeps its
/// pieces, also right after the same one.
#[test]
fn a_span_that_is_sent_again_after_a_reopen_is_not_written() -> Result<()> {
    let (stores, dirs) = two("sent-again", &manual())?;
    let spans = chat("t0", 3 * HOUR, 12, 50);
    both(&stores, &spans, true)?;
    both(&stores, &[sp("u", "x", 5, "a short one", "")], true)?;
    let pieces = |st: &Store| (0..12).map(|i| piece_row(st, "t0", &format!("c{i:02}"))).collect::<Result<Vec<_>>>();
    let before = pieces(&stores[0])?;
    testing::CUT_ALL.set(false);
    let mut stores = reopen(stores, &dirs, &manual())?;
    let state = |st: &Store| (testing::piece_counts(st)[31], testing::piece_counts(st)[17], testing::rebuild_counts(st)[1], testing::piece_counts(st)[24]);
    // One of the middle: it points to spans before it, and spans after it point to it.
    both(&stores, &spans[4..5], true)?;
    assert_eq!(state(&stores[0]), (1, 0, 0, 0), "not written, no hard case, no rebuild, no load");
    assert_eq!(pieces(&stores[0])?, before, "every span keeps its part");
    check(&stores, "sent again", &finds())?;
    // Two times in one commit, and then a span that points to nobody and nobody to it.
    stores = reopen(stores, &dirs, &manual())?;
    for st in &stores {
        st.upsert(spans[4..5].to_vec())?;
        st.upsert(spans[4..5].to_vec())?;
        st.upsert(vec![sp("u", "x", 5, "a short one", "")])?;
        st.commit()?;
    }
    assert_eq!(state(&stores[0]), (2, 0, 0, 0), "two times in a commit");
    check(&stores, "sent again two times", &finds())?;
    // One field differs: the trace is loaded, the texts are cut as the stored ones are, and keep their part. In one commit
    // after the same span. (The stored span has the field now, so the same two the other way round are that again.)
    let mut other = spans[4].clone();
    other.user_id = Some("somebody".into());
    for (when, sent) in [("the same, then another", [spans[4].clone(), other.clone()]), ("another, then the first", [other.clone(), spans[4].clone()])] {
        stores = reopen(stores, &dirs, &manual())?;
        for st in &stores {
            for s in &sent {
                st.upsert(vec![s.clone()])?;
            }
            st.commit()?;
        }
        assert_eq!(state(&stores[0]), (1, 0, 0, 1), "{when}: one is not written, the other needs a load and no rebuild");
        assert_eq!((testing::piece_counts(&stores[0])[16], testing::piece_counts(&stores[0])[20]), (0, 1), "{when}: the question is kept");
        // No span points to the short answer of span 4, so that one is written whole. Every other text is as it was.
        let mut now = pieces(&stores[0])?;
        assert!(now[4].texts[1].own.is_empty(), "{when}: {:?}", now[4]);
        now[4].texts[1] = before[4].texts[1].clone();
        assert_eq!(now, before, "{when}: every span keeps its part");
        check(&stores, when, &finds())?;
    }
    close(stores, dirs)
}

/// The usual case: a client ends or tags its spans after the server started again. The texts were cut in a running store
/// (not by `CUT_ALL`), so an earlier text of the chat ended inside them and a piece ends there: their content alone does not
/// give that cut. Every span keeps its pieces. One whose text differs is written as before when a span points to that text.
#[test]
fn a_span_with_the_same_texts_keeps_its_pieces_after_a_reopen() -> Result<()> {
    let (stores, dirs) = two("same-texts", &manual())?;
    testing::CUT_ALL.set(false);
    let mut stores = reopen(stores, &dirs, &manual())?;
    let mut spans = chat("t0", 3 * HOUR, 12, 170);
    for s in &spans {
        both(&stores, std::slice::from_ref(s), false)?;
    }
    let pieces = |st: &Store| (0..12).map(|i| piece_row(st, "t0", &format!("c{i:02}"))).collect::<Result<Vec<_>>>();
    let before = pieces(&stores[0])?;
    let owners = before.iter().filter(|p| !whole(p)).count();
    assert!(owners >= 10, "{owners} spans have pieces");
    let mut kept = 0;
    for i in 0..12 {
        stores = reopen(stores, &dirs, &manual())?;
        spans[i].tags = vec!["seen".into()];
        spans[i].ended_at = Some(spans[i].started_at + 7);
        both(&stores, &spans[i..i + 1], true)?;
        assert_eq!((testing::rebuild_counts(&stores[0])[1], testing::piece_counts(&stores[0])[16]), (0, 0), "span {i}");
        kept += testing::piece_counts(&stores[0])[20];
        check(&stores, "one more field", &finds())?;
    }
    assert!(kept >= 10, "{kept} texts were kept");
    // Two or three in one write: their texts repeat in it, so they come cut, but only by their content (the ends of the
    // texts before them are not known). They are cut again as the stored ones are.
    for n in [2, 3] {
        for i in (0..12 - n).step_by(n) {
            stores = reopen(stores, &dirs, &manual())?;
            spans[i..i + n].iter_mut().for_each(|s| s.tags = vec![format!("seen {n}")]);
            both(&stores, &spans[i..i + n], true)?;
            assert_eq!((testing::rebuild_counts(&stores[0])[1], testing::piece_counts(&stores[0])[16]), (0, 0), "{n} spans from {i}");
            check(&stores, "two or three in one write", &finds())?;
        }
    }
    // A question with own pieces is as it was: later spans point to it. (No span points to an answer, nor to the last
    // question: those are planned as any new text.)
    let now = pieces(&stores[0])?;
    let mut same = 0;
    for (i, (now, before)) in now.iter().zip(&before).take(11).enumerate().filter(|(_, (_, b))| !b.texts[0].own.is_empty()) {
        assert_eq!(now.texts[0], before.texts[0], "the question of span {i}");
        same += 1;
    }
    assert!(same >= 8, "{same} questions have own pieces");
    // The question of a span differs. Later ones point to that of span 4, so the hour is written again.
    for (i, rebuilt) in [(11, 0), (4, 1)] {
        stores = reopen(stores, &dirs, &manual())?;
        spans[i].input = format!("another start {}", spans[i].input);
        both(&stores, &spans[i..i + 1], true)?;
        assert_eq!(testing::rebuild_counts(&stores[0])[1], rebuilt, "span {i}");
        check(&stores, "another question", &finds())?;
    }
    close(stores, dirs)
}

/// The same span is the same in every BYTE that a reader gets, not only equal: `0.0 == -0.0` is true for a number. Each
/// change is sent after a reopen, when the span is not cut (the test above), and both stores must have it.
#[test]
fn a_span_that_is_only_equal_is_written() -> Result<()> {
    let set = |s: &mut Span, v: &str| {
        s.attributes = Some(serde_json::from_str(&format!("{{\"n\": {v}, \"list\": [{{\"m\": {v}}}]}}")).unwrap());
        s.events = Some(serde_json::from_str(&format!("[{{\"n\": {v}}}]")).unwrap());
    };
    let (stores, dirs) = two("only-equal", &manual())?;
    let mut spans = chat("t0", 3 * HOUR, 12, 50);
    set(&mut spans[4], "0.0");
    both(&stores, &spans, true)?;
    testing::CUT_ALL.set(false);
    let mut stores = stores;
    // The last one of each line is the one before it again: that one is not written.
    for v in ["-0.0", "0", "0.0", "1", "1.0", "1.0000000000000002", "null", "false", "\"\"", "\"0\"", "[]", "{}", "18446744073709551615", "1.8446744073709552e19", "5e-324", "0.0"] {
        stores = reopen(stores, &dirs, &manual())?;
        let mut s = spans[4].clone();
        set(&mut s, v);
        both(&stores, std::slice::from_ref(&s), true)?;
        assert_eq!(testing::piece_counts(&stores[0])[31], 0, "{v}: it was not written");
        for st in &stores {
            let got = st.get_span("t0", "c04")?.expect("the span");
            assert_eq!(serde_json::to_string(&got).unwrap(), serde_json::to_string(&s).unwrap(), "{v}");
        }
        check(&stores, v, &finds())?;
        stores = reopen(stores, &dirs, &manual())?;
        both(&stores, &[s], true)?;
        assert_eq!(testing::piece_counts(&stores[0])[24], 0, "{v}: no load");
    }
    close(stores, dirs)
}

/// The re-check of 3c, item 1: a mixed hour. O owns pieces and P points to them (pieces on); then, with pieces OFF, a
/// long text W is written whole in the same trace and hour; then pieces on again. The load must never make the hour
/// PLAIN (`Tables::lose` proves a PLAIN hour with no look): an unchanged O keeps its text; a changed O is a hard case
/// of row 1 (P points to it): one rebuild; O moved to the next hour loses its text in the old hour: one rebuild.
#[test]
fn a_mixed_hour_after_a_reopen() -> Result<()> {
    for case in ["unchanged", "changed", "moved"] {
        let tag = format!("mixed-{case}");
        let (stores, dirs) = two(&tag, &manual())?;
        let a = words("a", 900);
        both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &format!("{a}{}", words("p", 30)), "")], false)?;
        let [x, y] = stores;
        x.close()?;
        y.close()?;
        // pieces OFF (`manual()` has them on)
        let off = [Store::open(&dirs[0], Options { pieces: false, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
        both(&off, &[sp("t", "W", 1_200, &words("w", 900), "")], false)?;
        let stores = reopen(off, &dirs, &manual())?;
        let (o, p, w) = (piece_row(&stores[0], "t", "O")?, piece_row(&stores[0], "t", "P")?, piece_row(&stores[0], "t", "W")?);
        assert!(!o.texts[0].own.is_empty() && p.texts[0].has_recipe && whole(&w), "{tag}: O owns, P points, W is whole");
        let (new, rebuilds, row1) = match case {
            "unchanged" => (sp("t", "O", 1_000, &a, "an answer"), 0, 0),
            "changed" => (sp("t", "O", 1_000, &words("b", 900), ""), 1, 1),
            _ => (sp("t", "O", HOUR + 1_000, &a, ""), 1, 1),
        };
        both(&stores, &[new], true)?;
        let c = testing::piece_counts(&stores[0]);
        assert_eq!((c[24], c[16], testing::rebuild_counts(&stores[0])[1]), (1, row1, rebuilds), "{tag}: loaded, hard cases of row 1, rebuilds: {c:?}");
        assert_eq!(c[20], (case == "unchanged") as u64, "{tag}: texts kept");
        check(&stores, &tag, &[Text::phrase("aw3 aw4"), Text::words("ww7"), Text::prefix("pw2")])?;
        close(stores, dirs)?;
    }
    Ok(())
}

/// Gate 3d, D281: an owner after its pointer in the order of the index. O (kept by an `upsert` with the same text, so
/// its new document is the last) and P that points to it; a reopen: the load learns every identity before it reads a
/// recipe. A new span Q with O's text points to O (the trace shares again), and a changed O is a hard case (POINTED
/// from P and Q): one rebuild.
#[test]
fn an_owner_after_its_pointer_in_the_index() -> Result<()> {
    let (stores, dirs) = two("owner-after", &manual())?;
    let a = words("a", 900);
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &format!("{a}{}", words("p", 30)), "")], false)?;
    both(&stores, &[sp("t", "O", 1_000, &a, "kept")], true)?;
    assert_eq!(testing::piece_counts(&stores[0])[20], 1, "O kept: its new document is after P");
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &[sp("t", "Q", 1_200, &format!("{a}{}", words("q", 30)), "")], false)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[25], c[26]), (1, 0, 0), "loaded: {c:?}");
    assert!(!piece_row(&stores[0], "t", "Q")?.pointers.is_empty(), "Q points to O: the trace shares again");
    both(&stores, &[sp("t", "O", 1_000, &words("b", 900), "")], true)?;
    assert_eq!((testing::piece_counts(&stores[0])[16], testing::rebuild_counts(&stores[0])[1]), (1, 1), "a changed O: row 1, one rebuild");
    check(&stores, "an owner after its pointer", &[Text::phrase("aw3 aw4"), Text::words("qw7"), Text::prefix("pw2")])?;
    close(stores, dirs)
}

/// Gate 3d, D159 in a load: a pointer inside one document sets no POINTED. S's output repeats its input; a reopen;
/// S again with a new input and the same output: the old input is proved (only S itself pointed to it), the output's
/// trial fails (it named that input) and is planned again: no hard case, no rebuild.
#[test]
fn a_pointer_to_the_span_itself_loads_without_pointed() -> Result<()> {
    let (stores, dirs) = two("self-load", &manual())?;
    let (x, y) = (words("x", 900), words("y", 900));
    let out = format!("{x}{}", words("s", 40));
    both(&stores, &[sp("t", "S", 1_000, &x, &out), sp("t", "Z", 1_100, "a span that stays", "")], true)?;
    assert!(piece_row(&stores[0], "t", "S")?.texts[1].has_recipe, "the output points to the input of S");
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &[sp("t", "S", 1_000, &y, &out)], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[16], c[17], testing::rebuild_counts(&stores[0])[1]), (1, 0, 0, 0), "loaded; no hard case, no rebuild: {c:?}");
    check(&stores, "a pointer to the span itself after a load", &[Text::phrase("xw3 xw4"), Text::words("yw7 sw3")])?;
    close(stores, dirs)
}

/// Gate 3d: texts of pointers only load (no own value, a recipe). S owns x; U sends x (every piece a pointer to S);
/// a reopen; V sends x again: it points to S (the loaded table); U again unchanged; then S changed: POINTED from U's
/// and V's recipes: one rebuild.
#[test]
fn texts_of_pointers_only_load() -> Result<()> {
    let (stores, dirs) = two("pointers-only-load", &manual())?;
    let x = words("x", 900);
    both(&stores, &[sp("t", "S", 1_000, &x, "")], false)?;
    both(&stores, &[sp("t", "U", 1_100, &x, "")], false)?;
    let u = piece_row(&stores[0], "t", "U")?;
    assert!(u.texts[0].own.is_empty() && u.texts[0].has_recipe, "U is a text of pointers only");
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &[sp("t", "V", 1_200, &x, ""), sp("t", "U", 1_100, &x, "")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[26]), (1, 0), "loaded: {c:?}");
    assert!(!piece_row(&stores[0], "t", "V")?.pointers.is_empty(), "V points to S");
    both(&stores, &[sp("t", "S", 1_000, &words("z", 900), "")], true)?;
    assert_eq!((testing::piece_counts(&stores[0])[16], testing::rebuild_counts(&stores[0])[1]), (1, 1), "a changed S: row 1, one rebuild");
    check(&stores, "texts of pointers only", &[Text::phrase("xw3 xw4"), Text::words("zw7"), Text::prefix("xw89")])?;
    close(stores, dirs)
}

/// Gate 3d, D248: a recipe over the limit of a load (a test hook: 1 number) refuses the load: the trace does not share
/// in that commit (whole texts, row 2), and every read is the control's.
#[test]
fn a_large_recipe_is_refused() -> Result<()> {
    let (stores, dirs) = two("large-recipe", &manual())?;
    let spans = chat("t", 1_000, 6, 50);
    both(&stores, &spans, true)?;
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    testing::LOAD_LIMITS.set([1, 0, 0, 0]);
    let opened = Store::open(&dirs[0], Options { pieces: true, ..manual() });
    testing::LOAD_LIMITS.set([0; 4]);
    let stores = [opened?, Store::open(&dirs[1], manual())?];
    both(&stores, &[sp("t", "c00", 1_000, &format!("the first call again {}", words("n", 300)), "")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[25], c[17] + c[18]), (0, 1, 1), "refused over the recipe limit: row 2 decides: {c:?}");
    check(&stores, "a large recipe", &finds())?;
    close(stores, dirs)
}

/// Gate 3d, D248: own text over the limit of a load (a test hook: 100 bytes; the store's limit is 64 MiB) refuses
/// the load at the first stored document that takes it over: the trace does not share in that commit (whole texts,
/// row 2), and every read is the control's.
#[test]
fn own_text_over_its_limit_is_refused() -> Result<()> {
    let (stores, dirs) = two("own-text-limit", &manual())?;
    both(&stores, &chat("t", 1_000, 6, 50), true)?;
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    testing::LOAD_LIMITS.set([0, 0, 100, 0]);
    let opened = Store::open(&dirs[0], Options { pieces: true, ..manual() });
    testing::LOAD_LIMITS.set([0; 4]);
    let stores = [opened?, Store::open(&dirs[1], manual())?];
    both(&stores, &[sp("t", "c00", 1_000, &format!("the first call again {}", words("n", 300)), "")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[25], c[27], c[17] + c[18]), (0, 1, 1, 1), "refused over the own text limit at the first document: row 2 decides: {c:?}");
    check(&stores, "own text over the limit", &finds())?;
    close(stores, dirs)
}

/// Gate 3d, D281: a load refused after entries were made (a test hook refuses after the first stored document: O's
/// entries are made, P's recipe is not read, so no POINTED) leaves nothing: the trace does not share, a changed O is
/// row 2 (P's pointer is in the index): one rebuild, and P reads right. A second write in a new commit is refused
/// again; after a reopen with no hook the trace loads (and L, written whole while it was refused, is planned again).
#[test]
fn a_refused_load_leaves_nothing() -> Result<()> {
    let (stores, dirs) = two("refused-load", &manual())?;
    let a = words("a", 900);
    let p = format!("{a}{}", words("p", 30));
    // L in the next hour: the rebuild of O's hour does not make it whole, so the next load reads it again.
    both(&stores, &[sp("t", "O", 1_000, &a, ""), sp("t", "P", 1_100, &p, ""), sp("t", "L", HOUR + 1_200, &words("l", 900), "")], false)?;
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    testing::LOAD_LIMITS.set([0, 0, 0, 1]);
    let opened = Store::open(&dirs[0], Options { pieces: true, ..manual() });
    testing::LOAD_LIMITS.set([0; 4]);
    let stores = [opened?, Store::open(&dirs[1], manual())?];
    both(&stores, &[sp("t", "O", 1_000, &words("b", 900), "")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[26], c[16], c[17], testing::rebuild_counts(&stores[0])[1]), (0, 1, 0, 1, 1), "refused: row 2, one rebuild: {c:?}");
    assert_eq!(stores[0].get_span("t", "P")?.map(|s| s.input), Some(p.clone()));
    both(&stores, &[sp("t", "L", HOUR + 1_200, &words("l", 900), "again")], true)?;
    assert_eq!(testing::piece_counts(&stores[0])[26], 2, "refused again in the next commit");
    check(&stores, "a refused load", &[Text::phrase("aw3 aw4"), Text::words("bw7"), Text::prefix("pw2")])?;
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &[sp("t", "L", HOUR + 1_200, &words("l", 900), "a third time")], true)?;
    let c = testing::piece_counts(&stores[0]);
    // L was written whole while its loads were refused: nothing of it to keep; now it is planned again, not whole
    assert_eq!((c[24], c[26], c[10]), (1, 0, 0), "no hook: loaded, L planned: {c:?}");
    assert!(c[0] >= 1, "L planned: {c:?}");
    check(&stores, "after the refused loads", &[Text::phrase("aw3 aw4"), Text::words("bw7"), Text::prefix("pw2")])?;
    close(stores, dirs)
}

/// Gate 3d, D248: a trace with more own pieces than the table limit (a test hook: 4) is not loaded.
#[test]
fn a_trace_over_the_table_limit_is_not_loaded() -> Result<()> {
    let (stores, dirs) = two("load-table-limit", &manual())?;
    both(&stores, &[sp("t", "O", 1_000, &words("a", 2000), ""), sp("t", "P", 1_100, &words("b", 2000), "")], false)?;
    let [x, y] = stores;
    x.close()?;
    y.close()?;
    testing::TABLE_LIMIT.set(4);
    let opened = Store::open(&dirs[0], Options { pieces: true, ..manual() });
    testing::TABLE_LIMIT.set(0);
    let stores = [opened?, Store::open(&dirs[1], manual())?];
    both(&stores, &[sp("t", "Q", 1_200, &words("a", 2000), "")], false)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[25], c[10]), (0, 1, 1), "over the table limit: not loaded, Q written whole: {c:?}");
    check(&stores, "over the table limit", &[Text::phrase("aw3 aw4"), Text::words("bw7")])?;
    close(stores, dirs)
}

/// Gate 3d, D248: many traces under a small weighted cache (8): they load, leave the cache at the commits and load
/// again; every read and the invariants hold after each commit.
#[test]
fn many_traces_under_a_small_weighted_cache() -> Result<()> {
    let opts = Options { trace_cache_spans: 8, ..manual() };
    let (stores, dirs) = two("small-cache-load", &opts)?;
    let traces: Vec<Vec<Span>> = (0..6).map(|t| chat(&format!("t{t}"), t * 1000, 3, 50)).collect();
    for spans in &traces {
        both(&stores, spans, true)?;
    }
    let stores = reopen(stores, &dirs, &opts)?;
    for round in 0..2 {
        for spans in &traces {
            both(&stores, &spans[..1], true)?;
            invariants::check(&stores[0]).map_err(|e| Error::InvalidQuery(format!("round {round}: {e}")))?;
        }
    }
    let c = testing::piece_counts(&stores[0]);
    assert!(c[24] >= 6, "every trace loaded at least once: {c:?}");
    check(&stores, "a small weighted cache", &finds())?;
    close(stores, dirs)
}

/// Gate 3d: a trace that left the cache (other traces pushed it out) loads again at its next write: an `upsert` of a
/// pointed owner with the same text keeps it, no rebuild.
#[test]
fn a_trace_that_left_the_cache_loads_again() -> Result<()> {
    let opts = Options { trace_cache_spans: 8, ..manual() };
    let (stores, dirs) = two("left-cache-load", &opts)?;
    let a = words("a", 900);
    both(&stores, &[sp("a", "O", 1_000, &a, ""), sp("a", "P", 1_100, &format!("{a}{}", words("p", 30)), "")], false)?;
    for t in 0..4 {
        both(&stores, &(0..4).map(|i| sp(&format!("x{t}"), &format!("s{i}"), 2_000 + i, &words(&format!("x{t}s{i}"), 100), "")).collect::<Vec<_>>(), false)?;
    }
    both(&stores, &[sp("a", "O", 1_000, &a, "an answer")], true)?;
    let c = testing::piece_counts(&stores[0]);
    assert_eq!((c[24], c[20], c[16], c[17], testing::rebuild_counts(&stores[0])[1]), (1, 1, 0, 0, 0), "loaded again, kept, no rebuild: {c:?}");
    check(&stores, "a trace that left the cache", &[Text::phrase("aw3 aw4"), Text::words("answer"), Text::prefix("pw2")])?;
    close(stores, dirs)
}

/// Gate 3d, D247 (planted bug 3 of 3d): GLUED of a loaded table comes from the gap bits. One long text L, cut into
/// pieces q0, q1, ...: E sends q3 q4 q5; O sends q0 .. q8, so its own pieces are q0 q1 q2 and q6 q7 q8 with numbers that
/// follow each other and a GAP between q2 and q6 (q3 q4 q5 are pointers to E). After a reopen (the load) N sends q2 q6:
/// two pointers whose numbers follow each other, NOT a glued pair (a gap was between them in O): N's document must
/// have the stitch of that seam (I3).
#[test]
fn a_loaded_gap_is_no_glued_pair() -> Result<()> {
    let l: String = (0..6000).map(|i| format!("gw{} ", i * 7919 % 10007)).collect();
    let q = cut_pieces(&l);
    assert!(q.len() >= 10, "{} pieces", q.len());
    let (e, o, n) = (q[3..6].concat(), q[..9].concat(), format!("{}{}", q[2], q[6]));
    assert!(cut_pieces(&e) == q[3..6] && cut_pieces(&o) == q[..9] && cut_pieces(&n) == [q[2].clone(), q[6].clone()], "the cuts of E, O and N are pieces of L");
    let (stores, dirs) = two("loaded-gap", &manual())?;
    both(&stores, &[sp("t", "E", 1_000, &e, "")], false)?;
    both(&stores, &[sp("t", "O", 1_100, &o, "")], false)?;
    let row = piece_row(&stores[0], "t", "O")?;
    assert!(row.texts[0].own.len() == 6 && row.texts[0].ends.iter().filter(|e| e.1).count() == 1, "O: six own pieces, one gap");
    let stores = reopen(stores, &dirs, &manual())?;
    both(&stores, &[sp("t", "N", 1_200, &n, "")], false)?;
    assert_eq!(testing::piece_counts(&stores[0])[24], 1, "loaded");
    let row = piece_row(&stores[0], "t", "N")?;
    assert!(row.texts[0].own.is_empty() && row.texts[0].recipe.windows(2).any(|w| w[1] == w[0] + 1), "N: two pointers whose numbers follow each other");
    let seen = check(&stores, "a loaded gap", &[Text::phrase(&format!("{} {}", q[2].split_whitespace().last().unwrap(), q[6].split_whitespace().next().unwrap()))])?;
    assert!(seen[4] >= 1, "N has the stitch of its seam: {seen:?}");
    close(stores, dirs)
}

/// A span that is stored the same is NOT skipped when the commit already changed it: another version by `upsert` first
/// (two calls, one call), or a second copy by `write` first. The last write wins, so the stored version is written.
/// (The look at what the commit did: `alone` in `Writer::apply`. Without it the other version stays: a lost write.)
#[test]
fn a_span_that_is_stored_the_same_is_written_after_another_version_in_the_commit() -> Result<()> {
    for case in 0..3 {
        let (stores, dirs) = two(&format!("same-after-{case}"), &manual())?;
        let spans = chat("t0", 3 * HOUR, 8, 50);
        both(&stores, &spans, false)?;
        testing::CUT_ALL.set(false);
        let stores = reopen(stores, &dirs, &manual())?;
        let mut other = spans[4].clone();
        other.name = "another version".into();
        for st in &stores {
            match case {
                0 => {
                    st.upsert(vec![other.clone()])?;
                    st.upsert(vec![spans[4].clone()])?;
                }
                1 => drop(st.upsert(vec![other.clone(), spans[4].clone()])?),
                _ => {
                    st.write(vec![other.clone()])?;
                    st.upsert(vec![spans[4].clone()])?;
                }
            }
            st.commit()?;
        }
        assert_eq!(testing::piece_counts(&stores[0])[31], 0, "case {case}: the stored version is written");
        assert_eq!(stores[0].get_span("t0", "c04")?.map(|s| s.name), Some(spans[4].name.clone()), "case {case}");
        assert_eq!((stores[0].span_count(), stores[1].span_count()), (8, 8), "case {case}");
        check(&stores, "the stored span after another version", &finds())?;
        close(stores, dirs)?;
    }
    Ok(())
}

/// A span id with two copies (two `write`s) is never skipped: an `upsert` replaces every copy, so one is left.
/// (`Writer::stored` asks for ONE copy. Which copy a search gives first is not fixed: eight traces.)
#[test]
fn a_span_with_two_copies_is_written_when_a_copy_is_stored_the_same() -> Result<()> {
    let (stores, dirs) = two("same-two-copies", &manual())?;
    let text = |t: usize| words(&format!("k{t}"), 300);
    for t in 0..8 {
        let trace = format!("t{t}");
        both(&stores, &[sp(&trace, "O", 3 * HOUR, &text(t), ""), sp(&trace, "P", 3 * HOUR + 100, &text(t), "")], false)?;
        both(&stores, &[sp(&trace, "O", 3 * HOUR, &text(t), "")], false)?;
    }
    assert_eq!((stores[0].span_count(), stores[1].span_count()), (24, 24), "two copies of O and one P in each trace");
    testing::CUT_ALL.set(false);
    let stores = reopen(stores, &dirs, &manual())?;
    for st in &stores {
        for t in 0..8 {
            st.upsert(vec![sp(&format!("t{t}"), "O", 3 * HOUR, &text(t), "")])?;
        }
        st.commit()?;
    }
    assert_eq!(testing::piece_counts(&stores[0])[31], 0, "a span with two copies is written");
    assert_eq!((stores[0].span_count(), stores[1].span_count()), (16, 16), "one O and one P in each trace");
    check(&stores, "two copies, one stored the same", &[Text::phrase("k0w2 k0w3"), Text::prefix("k7w29")])?;
    close(stores, dirs)
}

/// A span that is stored the same is written when its trace was deleted earlier in the commit: the stored one goes.
#[test]
fn a_span_that_is_stored_the_same_is_written_after_a_delete_of_its_trace_in_the_commit() -> Result<()> {
    let (stores, dirs) = two("same-after-delete", &manual())?;
    let spans: Vec<Span> = chat("t0", 3 * HOUR, 8, 50).into_iter().chain(chat("t1", 4 * HOUR, 8, 50)).collect();
    both(&stores, &spans, false)?;
    testing::CUT_ALL.set(false);
    let stores = reopen(stores, &dirs, &manual())?;
    for st in &stores {
        st.delete_trace("t0")?;
        st.upsert(spans[4..5].to_vec())?;
        st.commit()?;
    }
    assert_eq!(testing::piece_counts(&stores[0])[31], 0, "the span is written");
    assert_eq!((stores[0].span_count(), stores[1].span_count()), (9, 9), "span 4 of t0 and the eight of t1");
    check(&stores, "the same span after a delete of its trace", &finds())?;
    close(stores, dirs)
}
