//! Gate 5 step 2 (D323): a `contains` or `prefix` of several pieces walks each word list once. On a segment and text
//! field with a recipe, the word limit's count keeps the own words it meets, and the own text is answered from them
//! by the matcher of `expand.rs` (no second walk by today's query). These tests hold its answers against a store with
//! pieces off (Tantivy's `RegexPhraseQuery`) and the scan, with the paths of the matcher counted
//! (`testing::walks`).

use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-walks-{tag}-{}", std::process::id()));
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

fn sp(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s
}

/// A chat: each call sends the whole history and a new message (texts with pointers).
fn chat(trace: &str, at: i64, calls: usize, size: usize) -> Vec<Span> {
    let mut history = String::new();
    (0..calls)
        .map(|i| {
            let input = format!("{history}{}", words(&format!("{trace}q{i}"), size));
            let answer = words(&format!("{trace}a{i}"), size);
            history = format!("{input}{answer}");
            sp(trace, &format!("c{i:02}"), at + i as i64, &input, &answer)
        })
        .collect()
}

/// A short text (never cut: it is its own whole text). `alpha` and `common<k>` are in 100 spans or more of a
/// segment (their lists are cursors), `beta<k>`, `aha`, `betamax` in fewer (read whole); `rep rep` in every other
/// span; `\nmu` (a JSON escape: `nmu` and `mu` at one position) in every eleventh.
fn plain(i: usize) -> String {
    let mut t = format!("alpha beta{} gamma common{} kappa rep ", i % 7, i % 3);
    if i % 2 == 0 {
        t.push_str("rep ");
    }
    t.push_str("zeta ");
    if i % 30 == 0 {
        t.push_str("aha betamax ");
    }
    if i % 11 == 0 {
        t.push_str("lambda \\nmu ");
    }
    // `nmu` alone at its position: not a match of `bda \nmu`, which needs `nmu` AND `mu` there
    if i % 13 == 0 {
        t.push_str("lambda nmu ");
    }
    t
}

fn text(t: Text) -> Filter {
    Filter { text: Some(t), ..Default::default() }
}

fn answer(st: &Store, f: &Filter) -> String {
    let list = st.search(f, Sort::Newest, 1_000).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>());
    format!("{:?} {:?}", st.count(f).map_err(|e| e.to_string()), list.map_err(|e| e.to_string()))
}

/// Three commits, each a chat (pointers in the input) and 330 short spans: every segment has a recipe in the input,
/// so the input's own text of every segment is answered from the kept words.
fn stores(tag: &str) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
    for c in 0..3 {
        let mut spans = chat(&format!("t{c}"), c * 10_000, 8, 50);
        spans.extend((0..330).map(|i| sp(&format!("p{c}-{}", i / 10), &format!("s{i}"), c * 10_000 + 100 + i as i64, &plain(i), &format!("omega{} delta", i % 5))));
        // `aha betamax` with `alpha` before it and not followed by `beta`: the group `.*ha` has places of a word read
        // whole (aha) after those of a cursor (alpha). `nmu` and `mu` in one text but not at one position, where
        // `bda \nmu` needs both at the position after `lambda` (a text without one of them is no candidate at all).
        let x = ["gamma alpha zeta aha betamax", "lambda nmu kappa mu", "gamma alpha zeta aha betamax", "lambda mu kappa nmu"];
        spans.extend((0..20).map(|i| sp(&format!("x{c}"), &format!("x{i}"), c * 10_000 + 600 + i as i64, x[i % 4], "")));
        for st in &stores {
            st.write(spans.clone())?;
            st.commit()?;
        }
    }
    let rows = testing::pieces_of(&stores[0])?;
    assert!(rows.iter().filter(|r| r.texts[0].has_recipe).count() >= 6, "texts with pointers in the input");
    Ok((stores, dirs))
}

/// The texts of the tests: (text, at least this many spans match). Patterns of one word and of several, words in
/// fewer and in more than 100 spans, an interior exact word, a pattern that comes again, two words at one position,
/// an empty requirement, and texts over the seams of the chats (their pointer texts are scanned).
fn finds() -> Vec<(Text, u64)> {
    vec![
        // `.*ha`: alpha (a cursor) and aha (read whole); `beta.*`: beta0..beta6 and betamax (read whole)
        (Text::contains("ha beta"), 990),
        (Text::contains("ha beta3 gam"), 141),
        (Text::prefix("alpha beta"), 990),
        (Text::prefix("alpha beta3 gamma com"), 141),
        (Text::contains("aha betam"), 33),
        // `rep` twice: one walk, counted twice
        (Text::contains("ppa rep rep ze"), 495),
        (Text::contains("ppa rep ze"), 495),
        (Text::contains("mon1 kap"), 330),
        // `nmu` and `mu` at one position, both required there
        (Text::contains("bda \\nmu"), 90),
        (Text::prefix("lambda \\nm"), 90),
        // a requirement with no word: nothing
        (Text::contains("ha qqqq"), 0),
        (Text::prefix("alpha qqqq"), 0),
        // the chats: inside a message, over a seam of a history (pointer texts: scanned), long
        (Text::contains("0q0w5 t0q0w"), 8),
        (Text::prefix("t1a2w4 t1a2w5"), 6),
        (Text::contains("a4w49 t1q5w0 t1q5"), 3),
        (Text::contains("2q3w1 t2q3w2 t2q3w3 t2q3w4 t2q3w5 t2q3w6 t2q3w7 t2q3w8 t2q3w9 t2q3w10 t2q3w11 t2q"), 5),
    ]
}

/// The own text answered from the kept words gives the control's answer and the scan's, by count and list and on the
/// search threads, for every kind of group; the matcher read lists whole and as cursors, a pattern that came again
/// was not walked again, and no own word list of a segment with a recipe was walked by today's query.
#[test]
fn the_kept_words_answer_as_the_control() -> Result<()> {
    let (stores, dirs) = stores("kept")?;
    testing::walks(&stores[0]);
    for (t, least) in finds() {
        let f = text(t.clone());
        let want = answer(&stores[1], &f);
        assert_eq!(answer(&stores[0], &f), want, "{t:?}");
        let was = testing::scan_search(&stores[0], true);
        assert_eq!(answer(&stores[0], &f), want, "{t:?} with the scan switch");
        testing::scan_search(&stores[0], was);
        assert_eq!(testing::count_on_threads(&stores[0], &f, 4)?, stores[1].count(&f)?, "{t:?} on the search threads");
        let n = stores[1].count(&f)?;
        assert!(n >= least && (least > 0 || n == 0), "{t:?}: {n} spans, at least {least}");
    }
    let w = testing::walks(&stores[0]);
    let names = testing::WALK_NAMES;
    let show = || names.iter().zip(w).map(|(n, v)| format!("{n}: {v}")).collect::<Vec<_>>().join(", ");
    assert!(w[5] > 0 && w[6] > 0 && w[7] > 0 && w[3] > 0, "the own text from the kept words, lists read whole and as cursors, a pattern again: {}", show());
    assert_eq!(w[4], 0, "everything fit: {}", show());
    // The control never counts: Tantivy alone walks.
    let c = testing::walks(&stores[1]);
    assert_eq!((c[0], c[1], c[5]), (0, 0, 0), "{c:?}");
    close(stores, dirs)
}

/// With no room for the kept words, or for the matcher, the answer is the same: today's query answers the own text
/// (it walks the word list again, counted).
#[test]
fn no_room_for_the_kept_words() -> Result<()> {
    let (stores, dirs) = stores("room")?;
    for bytes in [64, 4_096, 40_000] {
        let was = testing::search_budget(&stores[0], bytes);
        testing::walks(&stores[0]);
        for (t, _) in finds() {
            let f = text(t.clone());
            assert_eq!(answer(&stores[0], &f), answer(&stores[1], &f), "{t:?} with a search budget of {bytes} bytes");
        }
        let w = testing::walks(&stores[0]);
        assert!(w[2] > 0, "today's query answered some own text: {w:?}");
        if bytes == 64 {
            assert!(w[4] > 0 && w[5] == 0, "nothing kept: {w:?}");
        }
        testing::search_budget(&stores[0], was);
    }
    // The kept parts of the reader state (the columns, the bits of the numbers pointed to: made by the fast search
    // where it had room) are let go; then nothing of a search is held.
    let was = testing::state_budget(&stores[0], 1);
    testing::state_budget(&stores[0], was);
    assert_eq!(testing::state_used(&stores[0]), 0, "every reservation went back");
    // No room in the middle of a list (the budget has room for the matcher): the count drops what it kept, and today's
    // query answers; never an answer from a part of the words.
    for n in [1, 3, 9] {
        let was = testing::walk_room(&stores[0], n);
        testing::walks(&stores[0]);
        for (t, _) in finds() {
            let f = text(t.clone());
            assert_eq!(answer(&stores[0], &f), answer(&stores[1], &f), "{t:?} with room for {n} kept words");
        }
        assert!(testing::walks(&stores[0])[4] > 0, "the reservation failed: room for {n} words");
        testing::walk_room(&stores[0], was);
    }
    close(stores, dirs)
}

/// D324: one walk of a pattern visits each letter of a word list at most once (the stream of the FST takes each
/// transition of its trie once), so the count of a segment and text field makes at most `L` automaton steps for each
/// different pattern, `L` the letters of its own list and its W; a pattern that may start anywhere (`.*a`) visits
/// every letter of the own list. W is not walked (D712, F198): the count tests the kept list of the words that only
/// W has, and those are no steps of a walk. The walk is capped at 256 letters a word: over it, it is an error.
#[test]
fn the_walk_is_bounded_by_the_letters_of_its_lists() -> Result<()> {
    let (stores, dirs) = stores("bound")?;
    let st = &stores[0];
    let rows = testing::letters(st)?;
    let l: u64 = rows.iter().filter(|r| r[4] == 1).map(|r| r[2] + r[3]).sum();
    let words_letters: u64 = rows.iter().filter(|r| r[4] == 1).map(|r| r[3]).sum();
    assert!(l > 1_000 && words_letters > 0, "fields with a recipe, with W: {rows:?}");
    let own = l - words_letters;
    for (t, patterns, broad) in [
        (Text::contains("a qqqq"), 2, true),
        (Text::contains("ha beta"), 2, true),
        (Text::contains("ppa rep rep ze"), 3, true),
        (Text::prefix("alpha beta3 gamma com"), 4, false),
        (Text::prefix("t1a2w4 t1a2w5"), 2, false),
    ] {
        testing::walks(st);
        st.count(&text(t.clone()))?;
        let steps = testing::walks(st)[8];
        assert!(steps <= patterns * l, "{t:?}: {steps} steps, the bound {patterns} x {l}");
        if broad {
            assert!(steps >= own, "{t:?}: {steps} steps: a first pattern `.*` visits every letter of the own lists ({own})");
        } else {
            assert!(steps < l / 10, "{t:?}: {steps} steps: a pattern with a first word visits few letters ({l})");
        }
    }
    // The cap: 1 letter a word is less than the lists have: the walk of `.*a` passes it and the query fails.
    let was = testing::walk_cap(st, 1);
    let got = st.count(&text(Text::contains("a qqqq")));
    assert!(matches!(&got, Err(e) if e.to_string().contains("passed its bound")), "{got:?}");
    testing::walk_cap(st, was);
    assert_eq!(st.count(&text(Text::contains("ha beta")))?, stores[1].count(&text(Text::contains("ha beta")))?);
    close(stores, dirs)
}

/// The matcher works on fewer candidates at a time when the places of a step do not fit its cap (gate 5 step 3,
/// D450: `expand::PASS_BYTES`, 2 MiB): 600 spans hold `hq0` and `tail` 600 times each (the places of all of them
/// are 5.7 MiB), every seventh with the two next to each other; each span in a trace of its own (no text shared). The step is made again with half the candidates,
/// Each span ends with `hq0 zaiu<i>`, a word of its own: the list of the last candidate of a step starts at that
/// candidate and must be opened for the step.
/// and the spans of BOTH halves are found: the answer is the control's and the scan's, by count, list and threads.
#[test]
fn the_matcher_works_in_steps_when_the_places_do_not_fit() -> Result<()> {
    let dirs = [dir("steps-pieces"), dir("steps-control")];
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..manual() })?, Store::open(&dirs[1], Options { pieces: false, ..manual() })?];
    let mut spans = chat("t", 0, 8, 50);
    spans.extend((0..600).map(|i| sp(&format!("p{i}"), "s", 1_000 + i as i64, &format!("{}hq0 zaiu{i}", (if i % 7 == 0 { "hq0 tail mid " } else { "hq0 mid tail " }).repeat(600)), "")));
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
    }
    testing::walks(&stores[0]);
    for (t, n) in [(Text::contains("q0 tai"), 86), (Text::prefix("hq0 ta"), 86), (Text::contains("q0 mid tai"), 514), (Text::contains("d hq0 tail"), 86), (Text::contains("q0 zaiu"), 600)] {
        let f = text(t.clone());
        let want = answer(&stores[1], &f);
        assert_eq!(stores[1].count(&f)?, n, "{t:?}: the control");
        assert_eq!(answer(&stores[0], &f), want, "{t:?}");
        let was = testing::scan_search(&stores[0], true);
        assert_eq!(answer(&stores[0], &f), want, "{t:?} with the scan switch");
        testing::scan_search(&stores[0], was);
        assert_eq!(testing::count_on_threads(&stores[0], &f, 4)?, n, "{t:?} on the search threads");
    }
    let w = testing::walks(&stores[0]);
    assert!(w[15] > 0 && w[5] + w[9] + w[16] > 0 && w[4] == 0, "steps were made again with fewer candidates, the own text came from the cells, everything fit: {w:?}");
    close(stores, dirs)
}
