//! Gate 5 step 2 (D325): the fast search of a `prefix` of several pieces of at most 9 positions (pfast.rs): A (the
//! own text, from the kept words), B (the matches in the owners' own pieces, with the kept words looked up there),
//! C (the stitches). Each test holds its answers against a store with pieces off and the scan of the same store,
//! and shows by its counts that the fast search answered (no stored text read) or fell back.

use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-pfast-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn manual() -> Options {
    Options { commit_interval: None, durability: Durability::None, ..Default::default() }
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

fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// `n` words of the tag from word `from` on, as one phrase.
fn run(tag: &str, from: usize, n: usize) -> String {
    (from..from + n).map(|i| format!("{tag}w{i}")).collect::<Vec<_>>().join(" ")
}

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// A chat: each call sends the whole history (every input and output before it) and a new message, and answers.
/// Its first message starts with `\nmu<trace>` (a JSON escape: two words at one position).
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let lead = if i == 1 { format!("\\nmu{trace} ") } else { String::new() };
            let input = format!("{history}{lead}{}", words(&format!("{trace}q{i}"), size));
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            sp(trace, &format!("c{i:02}"), at + i as i64, &input, &answer)
        })
        .collect()
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

fn answer(st: &Store, f: &Filter) -> String {
    let list = st.search(f, Sort::Newest, 1_000).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>());
    format!("{:?} {:?}", st.count(f).map_err(|e| e.to_string()), list.map_err(|e| e.to_string()))
}

/// A prefix of the words of a chat over the border of two messages: the `n` last words of `a`, the `m` first of `b`,
/// the last word cut to its first `keep` letters.
fn over(a: &str, b: &str, n: usize, m: usize, size: usize, keep: usize) -> Text {
    let mut ws: Vec<String> = format!("{} {}", run(a, size - n, n), run(b, 0, m)).split(' ').map(str::to_string).collect();
    let last = ws.pop().expect("words");
    ws.push(last[..keep.min(last.len())].to_string());
    Text::prefix(&ws.join(" "))
}

/// Two stores (pieces on, the control off). Chats of 8 calls of 50 words, in three commits; the chat of trace `t1`
/// goes on in the next commit (its calls 4 to 7 point to pieces of the first segment: owners in another segment).
fn stores(tag: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
    let long = chat("t1", 1_000, 8, 50);
    let commits = [
        [chat("t0", 0, 8, 50), long[..4].to_vec()].concat(),
        [chat("t2", 2_000, 8, 50), long[4..].to_vec()].concat(),
        chat("t3", 3_000, 6, 50),
    ];
    for spans in commits {
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    Ok((stores, dirs))
}

/// The fast search of `st`, the scan of `st` and the control give one answer; returns [the stored texts the fast
/// search read, its count].
fn same(st: &Store, control: &Store, t: &Text) -> Result<[u64; 2]> {
    let f = text(t.clone());
    let read = testing::scan_read(st)[0];
    let fast = answer(st, &f);
    let read = testing::scan_read(st)[0] - read;
    let was = testing::scan_search(st, true);
    let scan = answer(st, &f);
    testing::scan_search(st, was);
    let want = answer(control, &f);
    assert_eq!(fast, want, "{t:?}: the fast search");
    assert_eq!(scan, want, "{t:?}: the scan search");
    assert_eq!(testing::count_on_threads(st, &f, 4)?, control.count(&f)?, "{t:?} on the search threads");
    Ok([read, control.count(&f)?])
}

/// The prefixes of at most 9 positions: inside a message of a history (B), over the border of two messages (C, also
/// over the border of a history and a new message), in an answer (A), owners in another segment and the other text
/// field, a broad last word, two words at one position. All give the control's answer, read no stored text, and
/// the fast search answered every field with a recipe it reached, through A, B and C. A prefix of 10 positions is
/// scanned.
#[test]
fn a_prefix_of_several_pieces_is_answered_without_the_scan() -> Result<()> {
    let (stores, dirs) = stores("kinds")?;
    testing::walks(&stores[0]);
    let mut finds = vec![
        Text::prefix("t0q0w5 t0q0w6 t0q"),
        Text::prefix("t1a2w10 t1a2w11 t1a2w1"),
        Text::prefix(&format!("{} t1q5w", run("t1q5", 0, 7))),
        Text::prefix("t3a5w48 t3a5w4"),
        Text::prefix("t1a6w3 t1a6w"),
        Text::prefix("t2q3w1 t2"),
        Text::prefix("\\nmut0 t0q1w0 t0q1w1 t0q"),
        Text::prefix("t0a0w49 \\nmut0 t0q1"),
        Text::prefix("t0a0w49 \\nmu"),
        Text::prefix("no such wor"),
    ];
    for (a, b) in [("t1a2", "t1q3"), ("t0q5", "t0a5"), ("t2a6", "t2q7"), ("t1a3", "t1q4"), ("t3q0", "t3a0")] {
        for (n, m, keep) in [(1, 1, 4), (4, 5, 6), (8, 1, 3), (1, 8, 2), (5, 4, 7)] {
            finds.push(over(a, b, n, m, 50, keep));
        }
    }
    let mut none = Vec::new();
    for t in &finds {
        let [read, n] = same(&stores[0], &stores[1], t)?;
        assert_eq!(read, 0, "{t:?}: the fast search reads no stored text");
        if n == 0 {
            none.push(t.clone());
        }
    }
    assert!(none.len() <= 1, "only the made-up text finds nothing: {none:?}");
    let w = testing::walks(&stores[0]);
    let show = testing::WALK_NAMES.iter().zip(w).map(|(n, v)| format!("{n}: {v}")).collect::<Vec<_>>().join(", ");
    // C finds nothing more here: the writer cuts the last piece of a history again with the new message, so the
    // border of the two is in an own piece (A), and a history is one run of pointers (B). `b_needs_the_pieces_in_their_order` has C.
    assert!(w[9] > 0 && w[11] > 0 && w[13] > 0 && w[14] > 0, "answered fast, B found spans, the stitches walked, cells made: {show}");
    assert_eq!(w[10], 0, "nothing fell back: {show}");
    // 10 positions: the scan (step 3 and later make it fast).
    let ten = Text::prefix(&format!("{} t1q5w", run("t1q5", 0, 9)));
    let [read, n] = same(&stores[0], &stores[1], &ten)?;
    assert!(read > 0 && n > 0, "a prefix of 10 positions is scanned: {read} texts read, {n} spans");
    // A `contains` of several pieces of at most 9 positions is answered the same way (step 3): no stored text read.
    testing::walks(&stores[0]);
    let [read, n] = same(&stores[0], &stores[1], &Text::contains("0q0w5 t0q0w6 t0q"))?;
    assert!(read == 0 && n > 0, "a contains is answered without the scan: {read} texts, {n} spans");
    let w = testing::walks(&stores[0]);
    assert!(w[9] > 0 && w[10] == 0, "the contains was answered fast: {w:?}");
    // Every prefix above as a `contains` (its first word without its first letter: the end of a word): the same
    // rule, A, B and C, no stored text read, the control's answer and the scan's.
    let mut found = 0;
    for t in &finds {
        let Text::Prefix(x) = t else { unreachable!() };
        if x.starts_with('\\') {
            continue;
        }
        let [read, n] = same(&stores[0], &stores[1], &Text::contains(&x[1..]))?;
        assert_eq!(read, 0, "contains {:?}: the fast search reads no stored text", &x[1..]);
        found += (n > 0) as usize;
    }
    let w = testing::walks(&stores[0]);
    assert!(found >= 30 && w[9] > 0 && w[11] > 0 && w[13] > 0 && w[10] == 0, "the contains texts found spans, B found some, nothing fell back: {found} {w:?}");
    close(stores, dirs)
}

/// No room for the fast search (a small search budget): the scan answers, the same answer; every reservation goes
/// back. A deleted chat (its owners and texts with pointers dead) and an upserted span change no answer.
#[test]
fn the_prefix_fast_search_falls_back_and_keeps_dead_texts_out() -> Result<()> {
    let (stores, dirs) = stores("room")?;
    let finds = [Text::prefix("t1a2w10 t1a2w11 t1a2w1"), over("t1a3", "t1q4", 4, 5, 50, 6), over("t0q5", "t0a5", 8, 1, 50, 3), Text::prefix("t3a5w48 t3a5w4")];
    for bytes in [64, 2_048, 20_000] {
        let was = testing::search_budget(&stores[0], bytes);
        testing::walks(&stores[0]);
        for t in &finds {
            let f = text(t.clone());
            assert_eq!(answer(&stores[0], &f), answer(&stores[1], &f), "{t:?} with a search budget of {bytes} bytes");
        }
        let w = testing::walks(&stores[0]);
        assert!(w[10] > 0, "{bytes} bytes: some field fell back: {w:?}");
        testing::search_budget(&stores[0], was);
    }
    // Dead texts: the chat t0 deleted, a span of t2 written again with another text.
    for st in &stores {
        st.delete_trace("t0")?;
        let mut s = sp("t2", "c03", 2_003, "a new text t2q3w1 t2q3w2", "t2a3w0 t2a3w1");
        s.ended_at = Some(2_004);
        st.write(vec![s])?;
        st.commit()?;
    }
    testing::walks(&stores[0]);
    for t in [Text::prefix("t0q0w5 t0q0w6 t0q"), Text::prefix("t2q3w1 t2"), over("t2a6", "t2q7", 4, 5, 50, 6), Text::prefix("t2a2w48 t2a2w49 t2q3w0 t2q")] {
        let [read, _] = same(&stores[0], &stores[1], &t)?;
        assert_eq!(read, 0, "{t:?}");
    }
    assert!(testing::walks(&stores[0])[9] > 0);
    close(stores, dirs)
}

/// A text laid out by hand (`testing::BY_HAND`): the own pieces take the numbers from `first` on.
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

/// Writes the spans to a store laid out by hand (the layouts of their inputs) and to its control (whole texts).
fn put_hand(stores: &[Store; 2], spans: &[(Span, Option<testing::HandText>)]) -> Result<()> {
    for (st, by_hand) in stores.iter().zip([true, false]) {
        if by_hand {
            testing::BY_HAND.with_borrow_mut(|m| {
                for (s, l) in spans.iter().filter(|x| x.1.is_some()) {
                    m.entry((s.trace_id.clone(), s.span_id.clone())).or_default().push_back([l.clone(), None]);
                }
            });
        }
        st.write(spans.iter().map(|x| x.0.clone()))?;
        st.commit()?;
    }
    Ok(())
}

/// B with pieces out of order: an owner with own pieces 1, 2, 3; target `ab` points to 1 then 2 (as the owner has
/// them), target `ba` to 2 then 1, target `ac` to 1 then 3. A prefix over the seam of pieces 1 and 2 in the owner is
/// in `ab` (B: its recipe names 1 and 2 one after the other), not in `ba` nor `ac` (their recipes have 1, not
/// followed by 2). A prefix over the seam of `ba`'s own order is in `ba` only (C: its stitch). Owners and targets in
/// the input; a second owner in the OUTPUT that a target's input points to (another text field).
#[test]
fn b_needs_the_pieces_in_their_order() -> Result<()> {
    let dirs = [dir("order-hand"), dir("order-control")];
    let opts = Options { pieces: false, ..manual() };
    let stores = [Store::open(&dirs[0], opts.clone())?, Store::open(&dirs[1], opts)?];
    let (a, b, c) = (words("pa", 30), words("pb", 30), words("pc", 30));
    let (owner, l) = lay(1, &[(None, &a), (None, &b), (None, &c)]);
    put_hand(&stores, &[(sp("t", "owner", 1_000, &owner, ""), Some(l))])?;
    // A second owner whose OUTPUT has the pieces: a layout of the output by hand.
    let d = words("pd", 30);
    let mut out_owner = sp("t", "outowner", 1_001, "", &format!("{a}{d}"));
    out_owner.ended_at = Some(1_002);
    testing::BY_HAND.with_borrow_mut(|m| m.entry(("t".into(), "outowner".into())).or_default().push_back([None, Some(lay(7, &[(None, &a), (None, &d)]).1)]));
    stores[0].write(vec![out_owner.clone()])?;
    stores[0].commit()?;
    stores[1].write(vec![out_owner])?;
    stores[1].commit()?;
    let targets = [
        ("ab", lay(20, &[(Some(1), &a), (Some(2), &b)])),
        ("ba", lay(30, &[(Some(2), &b), (Some(1), &a)])),
        ("ac", lay(40, &[(Some(1), &a), (Some(3), &c)])),
        ("ad", lay(50, &[(Some(7), &a), (Some(8), &d)])),
    ];
    let spans: Vec<(Span, Option<testing::HandText>)> = targets.iter().enumerate().map(|(i, (id, (t, l)))| (sp("t", id, 2_000 + i as i64, t, ""), Some(l.clone()))).collect();
    put_hand(&stores, &spans)?;
    let rows = testing::pieces_of(&stores[0])?;
    assert!(rows.iter().filter(|r| r.texts[0].has_recipe).count() == 4, "four texts with pointers");
    testing::walks(&stores[0]);
    let cases = [
        // inside piece 1 (`a`): both owners and the four targets, through B alone (no seam of a target)
        (Text::prefix("paw5 paw6 paw"), 6),
        // over the seam of pieces 1 and 2: the owner, `ab`
        (Text::prefix("paw29 pbw0 pbw"), 2),
        (Text::prefix(&format!("{} pbw0 pbw1 pbw", run("pa", 26, 4))), 2),
        // over `ba`'s seam (2 then 1): `ba` only
        (Text::prefix("pbw29 paw0 paw1 pa"), 1),
        // over the seam of 1 and 3: `ac` only; of 1 and 4 (the second owner's output): the output owner, `ad`
        (Text::prefix("paw29 pcw0 p"), 1),
        (Text::prefix("paw29 pdw0 pdw1"), 2),
        // 10 positions over `ba`'s seam, 9 of them before it: no stitch holds it (8 on each side): the scan
        (Text::prefix(&format!("{} pa", run("pb", 21, 9))), 1),
    ];
    for (t, n) in cases {
        let [read, got] = same(&stores[0], &stores[1], &t)?;
        let Text::Prefix(x) = &t else { unreachable!() };
        let scanned = x.split(' ').count() > 9;
        assert_eq!((read > 0, got), (scanned, n), "{t:?}");
        // The same text as a `contains` (the first word without its first letter): the same spans by the same rule
        // (B pushed from the owner's cell needs the pieces in their order too).
        let c = Text::contains(&x[1..]);
        let [read, got] = same(&stores[0], &stores[1], &c)?;
        assert_eq!((read > 0, got), (scanned, n), "{c:?}");
    }
    let w = testing::walks(&stores[0]);
    assert!(w[9] > 0 && w[11] > 0 && w[12] > 0 && w[10] == 0, "{w:?}");
    // C walks no word list (D713, F213): the count looks its words up in the stitches' list. Over the seam of the
    // pieces 1 and 2: 3 patterns, some words each, and the span `ab` found in its stitch.
    let f = text(Text::contains("aw29 pbw0 pbw"));
    assert_eq!(stores[0].count(&f)?, 2);
    let w = testing::walks(&stores[0]);
    assert!(w[12] > 0 && w[19] > 0 && w[19] < 200 && w[13] == 0, "C spans, words looked up, no walk of the stitches' list: {w:?}");
    close(stores, dirs)
}

/// The review of 7c048d4 (lead 3): the answer of the fast prefix (a bit set of the segment) stays counted in the
/// store's budget while its scorer lives, not only while it is made (`testing::fast_hold` waits once the scorer is
/// made, before its answers are read).
#[test]
fn the_answer_keeps_its_reservation_while_its_scorer_lives() -> Result<()> {
    let (stores, dirs) = stores("held")?;
    let f = text(Text::prefix("t1a2w10 t1a2w11 t1a2w1"));
    let want = stores[1].count(&f)?;
    assert_eq!(stores[0].count(&f)?, want);
    let hold = std::sync::Arc::new(testing::Hold::default());
    testing::fast_hold(&stores[0], hold.clone());
    let st = std::sync::Arc::new(stores);
    let (st2, f2) = (st.clone(), f.clone());
    let t = std::thread::spawn(move || st2[0].count(&f2).unwrap());
    let start = std::time::Instant::now();
    while !hold.waiting.load(std::sync::atomic::Ordering::Relaxed) {
        assert!(start.elapsed() < std::time::Duration::from_secs(60), "the scorer of the fast prefix was never held");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let held = testing::state_used(&st[0]);
    hold.release.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(t.join().unwrap(), want);
    let after = testing::state_used(&st[0]);
    assert!(held >= after + 64, "the answer of the fast prefix is not counted while its scorer lives: {held} bytes held, {after} after");
    let stores = std::sync::Arc::try_unwrap(st).unwrap_or_else(|_| panic!("one owner"));
    close(stores, dirs)
}
