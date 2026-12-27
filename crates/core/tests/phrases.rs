//! A phrase in a store with pieces, in segments of thousands of spans (ANU-72; fast.rs `FastWeight::phrase`, D714 to
//! D716, F214): the answer of a segment is a sorted list while its spans are few, the owners of B are asked once
//! for a call, and the places of the words are read one word after the other.
//!
//! THE RULE OF THESE TESTS: every answer is the answer of a control store with no pieces and of the scan search on
//! the same store (`testing::scan_search`). The other tests of the fast search (tests/fast.rs) have segments of some
//! tens of spans, where the answer is bits from its first span: the list is tested here.

use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`).
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-phrases-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
}

/// A store with pieces and its control store with none.
fn two(tag: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    Ok(([Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?], dirs))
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

/// The same numbers in every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

fn sp(trace: &str, id: &str, kind: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, kind, at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// Made-up words: `n` words with the tag, so that the cutter finds many places to cut.
fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// `n` words of the tag from word `from` on, as one phrase.
fn run(tag: &str, from: usize, n: usize) -> String {
    (from..from + n).map(|i| format!("{tag}w{i}")).collect::<Vec<_>>().join(" ")
}

/// A chat: each call sends the whole history (every input and output before it) and a new message, and answers.
/// A span that comes later points to the pieces of the spans before it, also when those are in another segment.
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let ask = words(&format!("{trace}q{i}"), size);
            let input = format!("{history}{ask}");
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            sp(trace, &format!("c{i:02}"), "model_generation", at + i as i64, &input, &answer)
        })
        .collect()
}

/// Short spans of a few words out of 200: no text of them is cut. Three phrases are in some of them: `rare one two`
/// in the input of 1 of 1,500, `some three four` in the output of 1 of 100, `often five six` in the input of 1 of 4.
fn fillers(part: usize, n: usize, rng: &mut Rng) -> Vec<Span> {
    (0..n)
        .map(|i| {
            let mut text = |k: usize| (0..k).map(|_| format!("v{} ", rng.below(200))).collect::<String>();
            let (mut input, mut output) = (text(9), text(6));
            if i % 1_500 == 7 {
                input = format!("{}rare one two {}", text(3), text(2));
            }
            if i % 100 == 3 {
                output = format!("{}some three four {}", text(2), text(2));
            }
            if i % 4 == 1 {
                input.push_str("often five six");
            }
            sp(&format!("f{part}-{}", i / 3), &format!("s{i}"), if i % 2 == 0 { "tool_call" } else { "retrieval" }, (part * 10_000 + i) as i64, &input, &output)
        })
        .collect()
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

/// The count of a filter and the spans of its list, or the error.
fn answer(st: &Store, f: &Filter) -> String {
    let list = st.search(f, Sort::Newest, 100_000).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>());
    format!("{:?} {:?}", st.count(f).map_err(|e| e.to_string()), list.map_err(|e| e.to_string()))
}

/// The fast search of `st`, the scan search of `st` and the control: one answer. Returns the count.
fn same(st: &Store, control: &Store, f: &Filter) -> u64 {
    let fast = answer(st, f);
    let was = testing::scan_search(st, true);
    let scan = answer(st, f);
    testing::scan_search(st, was);
    let want = answer(control, f);
    assert_eq!(fast, want, "{f:?}: the fast search");
    assert_eq!(scan, want, "{f:?}: the scan search");
    control.count(f).unwrap()
}

fn count_of(name: &str) -> usize {
    testing::FAST_NAMES.iter().position(|n| n.starts_with(name)).unwrap_or_else(|| panic!("no count {name:?}"))
}

/// The counts of the fast search of a store since `before` (`testing::FAST_NAMES`).
fn since(st: &Store, before: [u64; testing::FAST_COUNT]) -> [u64; testing::FAST_COUNT] {
    let now = testing::fast_counts(st);
    std::array::from_fn(|i| now[i] - before[i])
}

fn span_segments(st: &Store) -> Result<Vec<SegmentInfo>> {
    Ok(st.segments()?.into_iter().filter(|s| s.index == "spans").collect())
}

/// Three segments of 6,000 short spans and six chats each; the chats go on from one segment to the next, so a span
/// points to pieces of another segment. Phrases of the short spans (in 12, in 180 and in 4,500 spans), phrases of
/// the chats (inside a message, over a border of two messages, of 10 positions and more), 300 phrases taken from
/// the texts at random, and the same inside an AND, an OR, a NOT and a time range: the control's answer and the
/// scan's, before and after traces are deleted. A phrase of few spans makes no bit set of a segment; one of many
/// spans does.
#[test]
fn phrases_in_large_segments_answer_as_the_control_and_the_scan() -> Result<()> {
    let (stores, dirs) = two("large")?;
    let mut rng = Rng(7);
    let chats: Vec<Vec<Span>> = (0..6).map(|t| chat(&format!("t{t}"), 100 + t * 50, 12, 40)).collect();
    let mut all: Vec<Span> = Vec::new();
    for part in 0..3 {
        let mut spans = fillers(part, 6_000, &mut rng);
        // Four calls of each chat in each segment, in the middle of the short spans.
        for (t, c) in chats.iter().enumerate() {
            let at = 1_000 * (t + 1);
            spans.splice(at..at, c[part * 4..part * 4 + 4].iter().cloned());
        }
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
        all.extend(spans);
    }
    let seen = invariants::check(&stores[0]).map_err(Error::InvalidQuery)?;
    assert!(seen[1] > 50 && seen[4] > 50, "texts with a pointer, stitches: {seen:?}");
    let segments = span_segments(&stores[0])?;
    assert!(segments.iter().any(|s| s.docs > 4_096), "a segment of thousands of spans: {:?}", segments.iter().map(|s| s.docs).collect::<Vec<_>>());

    let mut finds: Vec<Text> = ["rare one two", "some three four", "often five six", "one two", "five six", "two rare one", "no such words", "rare one nothing", "v1 v2", "v7 v7 v7"].into_iter().map(Text::phrase).collect();
    for t in [0, 3, 5] {
        for (tag, from, n) in [("q0", 3, 3), ("q0", 0, 9), ("a0", 20, 2), ("q5", 10, 4), ("a7", 31, 9), ("q11", 0, 5), ("a11", 38, 2), ("q2", 5, 12), ("a4", 0, 40), ("q9", 28, 12)] {
            finds.push(Text::phrase(run(&format!("t{t}{tag}"), from, n)));
        }
        // Over the border of two messages: a seam of every span that has both.
        for (a, b) in [("q0", "a0"), ("a0", "q1"), ("q5", "a5"), ("a6", "q7"), ("a10", "q11")] {
            for (n, m) in [(1, 1), (4, 5), (8, 1), (1, 8), (6, 10), (15, 15)] {
                finds.push(Text::phrase(format!("{} {}", run(&format!("t{t}{a}"), 40 - n, n), run(&format!("t{t}{b}"), 0, m))));
            }
        }
    }
    // Phrases of two to six words from the texts of the store.
    for _ in 0..300 {
        let s = &all[rng.below(all.len())];
        let field: Vec<&str> = [&s.input, &s.output][rng.below(2)].split_whitespace().collect();
        let n = (2 + rng.below(5)).min(field.len());
        let from = rng.below(field.len() - n + 1);
        finds.push(Text::phrase(field[from..from + n].join(" ")));
    }
    let check = |round: &str| -> Result<()> {
        let (mut some, mut none) = (0, 0);
        for t in &finds {
            match same(&stores[0], &stores[1], &text(t.clone())) {
                0 => none += 1,
                _ => some += 1,
            }
        }
        assert!(some > 300 && none >= 3, "{round}: {some} phrases with an answer, {none} with none");
        // Next to other conditions, as the viewer sends them. `t1` is a chat that the test does not delete.
        let (rare, often, inside) = (text(Text::phrase("rare one two")), text(Text::phrase("often five six")), text(Text::phrase(run("t1q0", 3, 3))));
        let kind = |k: &str, f: &Filter| Filter { kind: Some(k.into()), ..f.clone() };
        for f in [
            kind("retrieval", &often),
            kind("model_generation", &inside),
            Filter { from: Some(10_000), to: Some(21_000), ..often.clone() },
            Filter { from: Some(100), to: Some(400), ..inside.clone() },
            Filter { or: Some(vec![rare.clone(), inside.clone()]), ..Default::default() },
            Filter { or: Some(vec![often.clone(), inside.clone()]), kind: Some("retrieval".into()), ..Default::default() },
            Filter { not: Some(Box::new(often.clone())), ..kind("tool_call", &Filter::default()) },
            Filter { not: Some(Box::new(inside.clone())), ..kind("model_generation", &Filter::default()) },
            Filter { and: vec![inside.clone(), text(Text::phrase(run("t1a2", 0, 2)))], ..Default::default() },
            Filter { and: vec![often.clone()], ..text(Text::words("v5")) },
            Filter { trace_id: Some("t1".into()), ..inside.clone() },
        ] {
            assert!(same(&stores[0], &stores[1], &f) > 0, "{round}: {f:?} has an answer");
        }
        Ok(())
    };
    let before = testing::fast_counts(&stores[0]);
    check("as written")?;
    let n = since(&stores[0], before);
    assert_eq!(n[count_of("segments that fell back to the scan: one word")..][..3], [0; 3], "the fast search answered every phrase: {n:?}");

    // A phrase of few spans is a list in every segment; one of 1,500 spans of a segment is bits.
    let bits = count_of("bit sets of a whole segment made for the answer of a phrase");
    for (phrase, few) in [("rare one two", true), ("some three four", true), ("often five six", false)] {
        let before = testing::fast_counts(&stores[0]);
        stores[0].count(&text(Text::phrase(phrase)))?;
        let n = since(&stores[0], before);
        assert_eq!(n[bits] == 0, few, "{phrase}: {} bit sets", n[bits]);
    }

    // Deleted spans stay in the lists until a merge: no answer has one.
    for st in &stores {
        for trace in ["t3", "t5", "f0-2", "f1-33", "f2-1", "f2-667"] {
            st.delete_trace(trace)?;
        }
        st.commit()?;
    }
    check("after deletes")?;
    close(stores, dirs)
}

/// B of a phrase asks each segment of the search what it owns ONCE for a call of one phrase. Before, each segment and text field
/// with a pointer asked every segment: up to 2 x S x S look-ups with a lock for one count (4,900 over 70 segments,
/// F214). And only the lists of `r_piece` of the pieces that a match lies in are read: none for a phrase of the
/// short spans.
#[test]
fn a_count_of_a_phrase_asks_each_segment_once_for_what_it_owns() -> Result<()> {
    let (stores, dirs) = two("once")?;
    let mut rng = Rng(11);
    let chats: Vec<Vec<Span>> = (0..3).map(|t| chat(&format!("t{t}"), 100 + t * 50, 16, 30)).collect();
    for part in 0..8 {
        let mut spans = fillers(part, 300, &mut rng);
        spans.extend(chats.iter().flat_map(|c| c[part * 2..part * 2 + 2].iter().cloned()));
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let (asked, lists) = (count_of("segments asked what they own, for B of a phrase"), count_of("lists of `r_piece` read by B of a phrase"));
    let segments = span_segments(&stores[0])?.len() as u64;
    assert!(segments >= 4, "{segments} segments");
    for (phrase, min, max) in [("rare one two", 0, 0), (run("t1q0", 3, 3).as_str(), 1, 2 * segments), (run("t2a1", 10, 4).as_str(), 1, 2 * segments)] {
        let f = text(Text::phrase(phrase));
        assert!(same(&stores[0], &stores[1], &f) > 0, "{phrase}");
        let before = testing::fast_counts(&stores[0]);
        stores[0].count(&f)?;
        let n = since(&stores[0], before);
        assert_eq!(span_segments(&stores[0])?.len() as u64, segments, "no merge in between");
        assert_eq!(n[asked], segments, "{phrase}: each segment asked once in one count");
        assert!((min..=max).contains(&n[lists]), "{phrase}: {} lists of r_piece read, {min} to {max} expected", n[lists]);
    }
    close(stores, dirs)
}

/// A text laid out by hand: own pieces (None) and pointers to pieces by their number, in this order.
fn lay(first: u64, pieces: &[(Option<u64>, &str)]) -> (String, testing::HandText) {
    let mut text = String::new();
    let mut layout = testing::HandText { first, pieces: Vec::new() };
    for (to, w) in pieces {
        text.push_str(w);
        layout.pieces.push(match to {
            None => testing::HandPiece::Own(w.len()),
            Some(n) => testing::HandPiece::Pointer(*n, w.len()),
        });
    }
    (text, layout)
}

/// One commit of the spans to both stores, in this order; the first store gets the layouts of the inputs.
fn put_hand(stores: &[Store; 2], spans: &[(Span, Option<testing::HandText>)]) -> Result<()> {
    testing::BY_HAND.with_borrow_mut(|m| {
        for (s, l) in spans.iter().filter(|x| x.1.is_some()) {
            m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([l.clone(), None]);
        }
    });
    for st in stores {
        st.write(spans.iter().map(|x| x.0.clone()))?;
        st.commit()?;
    }
    Ok(())
}

/// The list of a segment stays in order when C and B add spans that come BEFORE the span that A found (D715): C
/// merges and sorts, B puts a span at its place. A list out of order loses a span when a key next to the phrase
/// makes the scorer seek. The planted bugs P4 (no sort) and P5 (B at the end) passed every test before this one.
#[test]
fn the_list_stays_in_order_when_c_and_b_add_earlier_spans() -> Result<()> {
    // Layouts by hand: both stores have pieces off, the first gets the layouts.
    let dirs = [dir("order-hand"), dir("order-control")];
    let opts = Options { pieces: false, ..manual() };
    let stores = [Store::open(&dirs[0], opts.clone())?, Store::open(&dirs[1], opts)?];
    let (a, b, c) = (words("oa", 40), words("ob", 40), words("oc", 40));
    // Both segments have more than 512 spans: a smaller one answers with bits from its first span.
    let filler = |i: usize| (sp(&format!("f{i}"), "s", "kf", 2_000 + i as i64, &format!("fill{i} word"), "out"), None);
    // Segment 1: the owner of the pieces 1, 2 and 3. A pointer needs its owner in its trace and hour: one trace.
    let (t, l) = lay(1, &[(None, &a), (None, &b), (None, &c)]);
    let mut spans = vec![(sp("t", "owner", "ko", 1_000, &t, ""), Some(l))];
    spans.extend((5_000..5_600).map(filler));
    put_hand(&stores, &spans)?;
    // Segment 2, in this order: Z: two pointers, `oaw39 ocw0` lies over their border (C). X: a pointer to piece 2,
    // which has `obw10 obw11` (B). W: one own piece with both phrases (A).
    let (zt, zl) = lay(10, &[(Some(1), &a), (Some(3), &c)]);
    let (xt, xl) = lay(20, &[(Some(2), &b), (None, &words("ox", 30))]);
    let (wt, wl) = lay(30, &[(None, &format!("{}oaw39 ocw0 obw10 obw11 {}", words("ow", 20), words("ov", 20)))]);
    let mut spans = vec![(sp("t", "Z", "kz", 3_000, &zt, ""), Some(zl))];
    spans.extend((0..700).map(filler));
    spans.push((sp("t", "X", "kx", 3_001, &xt, ""), Some(xl)));
    spans.extend((700..1_400).map(filler));
    spans.push((sp("t", "W", "kw", 3_002, &wt, ""), Some(wl)));
    spans.extend((1_400..2_100).map(filler));
    put_hand(&stores, &spans)?;
    let mut docs: Vec<u32> = span_segments(&stores[0])?.iter().map(|s| s.docs).collect();
    docs.sort_unstable();
    assert_eq!(docs, [601, 2_103]);
    let before = testing::fast_counts(&stores[0]);
    let (over, inside) = (Text::phrase("oaw39 ocw0"), Text::phrase("obw10 obw11"));
    assert_eq!(same(&stores[0], &stores[1], &text(over.clone())), 2, "Z by its stitch, W by its own text");
    assert_eq!(same(&stores[0], &stores[1], &text(inside.clone())), 3, "the owner, X by its pointer, W by its own text");
    // A key next to the phrase: the scorer of the list seeks the span of the key.
    for (kind, t) in [("kz", &over), ("kw", &over), ("kx", &inside), ("kw", &inside), ("ko", &inside)] {
        let f = Filter { kind: Some(kind.into()), and: vec![text(t.clone())], ..Default::default() };
        assert_eq!(same(&stores[0], &stores[1], &f), 1, "{kind} {t:?}");
    }
    let n = since(&stores[0], before);
    assert!(n[count_of("segments answered by the fast search: a phrase")] > 0 && n[count_of("bit sets of a whole segment")] == 0, "the answers were lists: {n:?}");
    close(stores, dirs)
}
