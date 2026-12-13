//! Gate 4c (docs/DESIGN-PIECES.md "Gate 4c"; D300, D301): where the direct path starts, and the word check before
//! `holds`.
//!
//! THE RULE OF THESE TESTS (as tests/narrow.rs): every answer is the answer of a control store (pieces off) and of
//! the scan search on the same store; a test of a rule asserts the counts of ONE call (`logged`), so that the rule,
//! not a fallback, gave the answer. Every store here is one segment (one commit): the counts are those of a segment.
//!
//! - T23 `the_start_is_the_shorter_list`: the key's list longer than `T` and the word rare (the word starts); the key
//!   short and the word common (the key); `k = c` (the key); `c` from the own lists only would choose the word (N38);
//!   a word in no list (no answer, no walk); deleted documents in both lists; both starts give the same answers.
//! - T24 `the_word_start_unites_four_lists`: the word only in the own input list, only in W of the input, only in the
//!   own output list, only in W of the output, in both fields; a document in two lists is one candidate; a field
//!   whose lists do not have the word is skipped by its bit; the shortest key is sought from the word start.
//! - T25 `the_word_check_before_holds`: a candidate with a pointer that misses a word in both lists of its field is
//!   refused with no trace id, owner map, anchor index or `holds`; one with every word in W and no match goes to
//!   `holds`; a word only in the own list of a text with a pointer passes; each field reads its own lists.

use magpiedb::testing::{Narrow, Start};
use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-start-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A store with pieces and its control store with none, with the spans, in one commit (one segment).
fn two(tag: &str, spans: Vec<Span>) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    let o = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..o.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..o })?];
    for st in &stores {
        st.write(spans.clone())?;
        st.commit()?;
        assert_eq!(st.segment_count(), 1, "one segment");
    }
    Ok((stores, dirs))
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

fn ws(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

fn sp(id: &str, at: i64, input: &str, output: &str, user: &str, name: &str) -> Span {
    let mut s = Span::new("t", id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), output.to_string(), Some(at + 1));
    s.user_id = Some(user.into());
    s.name = name.into();
    s
}

fn answer(st: &Store, f: &Filter) -> String {
    let list = st.search(f, Sort::Newest, 1_000).map(|v| v.iter().map(|s| format!("{}/{}", s.trace_id, s.span_id)).collect::<Vec<_>>());
    format!("{:?} {:?}", st.count(f).map_err(|e| e.to_string()), list.map_err(|e| e.to_string()))
}

/// The store on its policy, the scan of the store and the control: one answer. Returns the control's count.
fn same(st: &Store, control: &Store, f: &Filter) -> u64 {
    let got = answer(st, f);
    let was = testing::scan_search(st, true);
    let scan = answer(st, f);
    testing::scan_search(st, was);
    let want = answer(control, f);
    assert_eq!(got, want, "{f:?}: the search");
    assert_eq!(scan, want, "{f:?}: the scan search");
    control.count(f).unwrap_or(0)
}

/// One count on the store with the log of the fuel on: (its answer, the counts of that call, its charges).
fn logged(st: &Store, f: &Filter) -> (u64, [u64; testing::FAST_COUNT], Vec<(String, u64)>) {
    testing::log_fuel(st, true);
    let before = testing::fast_counts(st);
    let got = st.count(f).unwrap();
    let now = testing::fast_counts(st);
    testing::log_fuel(st, false);
    (got, std::array::from_fn(|i| now[i] - before[i]), testing::fuel_log(st))
}

fn has(log: &[(String, u64)], p: &str) -> bool {
    log.iter().any(|(x, _)| x == p)
}

const DIRECT: usize = 15;
const WHOLE: usize = 16;
const HOLDS: usize = 22;
const OVER: usize = 23;
const CHECK_NO: usize = 31;
const WORD_START: usize = 32;
const WORD_CANDS: usize = 33;
const BITS_SKIP: usize = 34;

fn user(u: &str, t: Text) -> Filter {
    Filter { user_id: Some(u.into()), text: Some(t), ..Default::default() }
}

fn name(n: &str, t: Text) -> Filter {
    Filter { name: Some(n.into()), text: Some(t), ..Default::default() }
}

/// T23. One trace of user `u`: 20 short spans (`filler`; `rareword` in 2, `kzw` in 6; the name `kz` on 6 others) and
/// an owner of a long input with 8 spans that point to all of it (`zeta`: 1 own list, 8 W lists). A second trace
/// has `rareword` in 3 spans of `u` and is deleted (its documents stay in the lists).
#[test]
fn the_start_is_the_shorter_list() -> Result<()> {
    let mut spans = Vec::new();
    for i in 0..20 {
        let input = format!("filler sw{i}{}{}", if i < 2 { " rareword" } else { "" }, if i < 6 { " kzw" } else { "" });
        spans.push(sp(&format!("s{i:02}"), 1_000 + i, &input, "s out", "u", if (10..16).contains(&i) { "kz" } else { "n" }));
    }
    let x1 = format!("zeta {}", ws("x", 1_200));
    spans.push(sp("o", 1_100, &x1, "o out", "u", "n"));
    for i in 0..8 {
        spans.push(sp(&format!("b{i}"), 1_101 + i, &x1, "b out", "u", "bb"));
    }
    for i in 0..3 {
        let mut s = sp(&format!("d{i}"), 1_200 + i, "rareword gone", "d out", "u", "n");
        s.trace_id = "t2".into();
        spans.push(s);
    }
    let (stores, dirs) = two("shorter", spans)?;
    let [st, control] = &stores;
    assert!(testing::pieces_of(st)?.iter().filter(|p| p.texts[0].has_recipe && p.texts[0].recipe != p.texts[0].own).count() == 8, "the 8 spans point");
    testing::narrow_threshold(st, 10);
    // 1. The key's list (32) is longer than T (10), the word's four lists (5 documents) are not: the word starts.
    let rare = user("u", Text::words("rareword"));
    let (got, n, _) = logged(st, &rare);
    assert_eq!(got, 5);
    assert_eq!((n[DIRECT], n[WHOLE]), (1, 0), "the direct path answered, from the word: {n:?}");
    assert_eq!((n[WORD_START], n[WORD_CANDS]), (1, 5), "the word started with its 5 documents: {n:?}");
    // 2. The key short (6), the word common (20): the key.
    let (_, n, _) = logged(st, &name("kz", Text::words("filler")));
    assert_eq!((n[DIRECT], n[WORD_START]), (1, 0), "the key started: {n:?}");
    // 3. k = c (6 and 6): the key.
    let (_, n, _) = logged(st, &name("kz", Text::words("kzw")));
    assert_eq!((n[DIRECT], n[WORD_START]), (1, 0), "k = c: the key started: {n:?}");
    // 4. `zeta` is in 1 own list and 8 W lists: c = 9 > k = 6, the key (c from the own lists only would be 1: N38).
    let (_, n, _) = logged(st, &name("kz", Text::words("zeta")));
    assert_eq!((n[DIRECT], n[WORD_START]), (1, 0), "c counts the W lists: the key started: {n:?}");
    // 5. A word in no list: no answer, no walk of any list, no direct work.
    testing::narrow(st, Narrow::Direct);
    let (got, n, log) = logged(st, &user("u", Text::phrase("absentword filler")));
    assert_eq!(got, 0);
    assert!(!has(&log, "Walk") && n[DIRECT] == 0 && n[WORD_START] == 0, "a word in no list: nothing walked: {n:?} {log:?}");
    testing::narrow(st, Narrow::Adaptive);
    // 6. The deleted documents of `t2` stay in both lists: c = 5 (<= T), and the walk keeps the 2 live ones.
    for s in &stores {
        s.delete_trace("t2")?;
        s.commit()?;
    }
    let (got, n, _) = logged(st, &rare);
    assert_eq!((got, n[WORD_START], n[WORD_CANDS]), (2, 1, 2), "deleted documents are no candidates: {n:?}");
    // 7. Both starts, forced on the policy Direct, give the answers of the control and of the scan.
    let queries = [
        rare.clone(),
        user("u", Text::phrase("zeta xw0 xw1")),
        user("u", Text::words("filler")),
        user("u", Text::words("filler sw3")),
        name("kz", Text::words("filler")),
        name("bb", Text::phrase("xw7 xw8")),
        user("u", Text::phrase("absentword filler")),
        user("nobody", Text::words("filler")),
    ];
    testing::narrow(st, Narrow::Direct);
    for start in [Start::Key, Start::Word] {
        testing::narrow_start(st, start);
        let before = testing::fast_counts(st);
        let found: u64 = queries.iter().map(|f| same(st, control, f)).sum();
        let n: Vec<u64> = testing::fast_counts(st).iter().zip(before).map(|(a, b)| a - b).collect();
        assert_eq!(found, 2 + 9 + 20 + 1 + 6 + 8, "{start:?}");
        assert_eq!(n[OVER], 0, "{start:?}: {n:?}");
        assert_eq!(n[WORD_START] > 0, start == Start::Word, "{start:?}: {n:?}");
    }
    close(stores, dirs)
}

/// T24. The word `uword` in each of the four lists, in other spans of one trace hour of user `u`, and in a span of
/// user `v`.
/// The spans of T24.
fn four_lists() -> Vec<Span> {
    let x1 = format!("uword {}", ws("x", 1_200));
    let y1 = format!("uword {}", ws("y", 1_200));
    let mut spans = vec![
        sp("o1", 1_000, &x1, "o1 out", "u", "n"),
        sp("b", 1_001, &x1, "b out", "u", "n"),
        sp("a", 1_002, "uword aa bb", "a out", "u", "n"),
        sp("c", 1_003, "c in", "uword cc dd", "u", "n"),
        sp("o2", 1_004, "o2 in", &y1, "u", "n"),
        sp("d", 1_005, "d in", &y1, "u", "n"),
        sp("e", 1_006, "uword ee", "uword ff", "u", "n"),
        sp("f", 1_007, "uword hh", "f out", "v", "n"),
    ];
    for i in 0..20 {
        spans.push(sp(&format!("g{i:02}"), 1_010 + i, &format!("filler gw{i}"), "g out", "u", "n"));
    }
    spans
}

#[test]
fn the_word_start_unites_four_lists() -> Result<()> {
    let (stores, dirs) = two("unites", four_lists())?;
    let [st, control] = &stores;
    let word = user("u", Text::words("uword"));
    // The lists: own input {o1, a, e, f}, W of the input {b}, own output {c, o2, e}, W of the output {d}: c = 9, and
    // their union 8 documents (e once). The key (27 spans of `u`) drops `f`.
    for (policy, start) in [(Narrow::Direct, Start::Word), (Narrow::Adaptive, Start::Adaptive)] {
        testing::narrow(st, policy);
        testing::narrow_start(st, start);
        testing::narrow_threshold(st, 10);
        let (got, n, _) = logged(st, &word);
        assert_eq!(got, 7, "{policy:?}");
        assert_eq!((n[DIRECT], n[WORD_START], n[WORD_CANDS]), (1, 1, 8), "{policy:?}: the word started with its union: {n:?}");
        // c, o2, d have no word in the input lists: their input is not tested (o1, b, a, e hold in the input, so
        // their output is not tested either).
        assert_eq!(n[BITS_SKIP], 3, "{policy:?}: the bits skip a field with no word: {n:?}");
        assert_eq!(n[OVER], 0, "{policy:?}: {n:?}");
        // Reserved before: each list of the word start right before its WALK (4 bytes a document; a WALK of
        // `df <= 128` documents is charged 256 + 2 df), and its candidates and their bits right before the UNION
        // (charged 9 x entries + 64): the log with the reservations (`Room`, bytes) in order.
        testing::log_fuel(st, true);
        st.count(&word)?;
        let log = testing::fuel_log_all(st);
        testing::log_fuel(st, false);
        let (mut walks, mut unions) = (0, 0);
        for (i, (p, c)) in log.iter().enumerate() {
            // The reservations (in order) since the charge before this one (a reservation pays its GROW).
            let rooms: Vec<u64> = log[..i].iter().rev().take_while(|(r, _)| r == "Room" || r == "Grow").filter(|(r, _)| r == "Room").map(|x| x.1).collect::<Vec<_>>().into_iter().rev().collect();
            if p == "Walk" && unions == 0 && walks < 4 {
                walks += 1;
                let df = (c - 256) / 2;
                assert!(rooms.iter().any(|r| *r >= 4 * df), "{policy:?}: a WALK of {df} documents after the reservations {rooms:?}: {log:?}");
            }
            if p == "Union" {
                unions += 1;
                let total = (c - 64) / 9;
                assert!(rooms.len() == 2 && rooms[0] >= 4 * total && rooms[1] >= total, "{policy:?}: a UNION of {total} entries after the reservations {rooms:?}: {log:?}");
            }
        }
        assert_eq!((walks, unions), (4, 1), "{policy:?}: the four lists walked and united: {log:?}");
        for f in [word.clone(), user("u", Text::phrase("uword xw0")), user("u", Text::phrase("uword cc")), user("u", Text::phrase("uword yw0 yw1")), user("v", Text::words("uword")), user("u", Text::phrase("uword hh"))] {
            same(st, control, &f);
        }
    }
    assert_eq!(control.count(&word)?, 7);
    close(stores, dirs)
}

/// T25. The key `rd` (4 spans: it starts, 4 <= 4 × 2 words). `o1` owns a long input; `b` points to all of it; `p2`
/// points to it and adds `newword` in an own piece; `d` points to the long output of `o2` (key `other`); `g` (key
/// `other`) has `nowhere`.
/// The spans of T25.
fn check_spans() -> Vec<Span> {
    let x1 = format!("alpha delta zeta {}", ws("x", 1_200));
    let y1 = format!("beta gamma {}", ws("y", 1_200));
    vec![
        sp("o1", 1_000, &x1, "o1 out", "u", "rd"),
        sp("b", 1_001, &x1, "plain", "u", "rd"),
        sp("p2", 1_002, &format!("{x1}newword tail end"), "p2 out", "u", "rd"),
        sp("o2", 1_003, "o2 in", &y1, "u", "other"),
        sp("d", 1_004, "dd ee", &y1, "u", "rd"),
        sp("g", 1_005, "nowhere gg", "g out", "u", "other"),
    ]
}

#[test]
fn the_word_check_before_holds() -> Result<()> {
    let (stores, dirs) = two("check", check_spans())?;
    let [st, control] = &stores;
    testing::narrow(st, Narrow::Direct);
    // (a) `nowhere` is in the segment but in no list of b, p2 (input) or d (output): the three are refused before
    // holds, with no trace id (no column found in the directory, no text of an ordinal) and no positions.
    // The first call makes the kept columns of the segment (found in the directory, opened); the second keeps them,
    // so a column found in the directory there is the trace id's.
    let f = name("rd", Text::phrase("alpha nowhere"));
    st.count(&f)?;
    let (got, n, log) = logged(st, &f);
    assert_eq!(got, 0);
    assert_eq!(n[HOLDS], 0, "no candidate reached holds: {n:?}");
    assert!(["Directory", "ColumnOpen", "Blocks", "Text", "Positions"].iter().all(|p| !has(&log, p)), "no trace id and no positions: {log:?}");
    assert_eq!(n[CHECK_NO], 3, "b, p2 (input) and d (output) refused by the word check: {n:?}");
    // (b) Every word in W and no match (alpha delta zeta): b and p2 go to holds, which refuses them; d's output has
    // neither word.
    let (got, n, _) = logged(st, &name("rd", Text::phrase("alpha zeta")));
    assert_eq!((got, n[HOLDS], n[CHECK_NO]), (0, 2, 1), "{n:?}");
    // (c) to (f): words only in W (b), a word only in an own piece of a text with a pointer (p2's `newword`), the
    // output's own lists (d).
    for (ph, want) in [("alpha nowhere", 0), ("alpha zeta", 0), ("alpha delta", 3), ("xw1199 newword", 1), ("yw5 yw6", 1), ("beta gamma", 1), ("newword tail", 1)] {
        assert_eq!(same(st, control, &name("rd", Text::phrase(ph))), want, "{ph}");
    }
    close(stores, dirs)
}

/// The fuel and the direct budget swept through the word start, the UNION and the word check (as T13 and
/// tests/fuel.rs for the key start), on the policy Adaptive (a stop falls back to the whole answer): at each value the
/// answer is the control's, every read of Tantivy of the call was paid before it (OPEN, POSITIONS, the directory,
/// the offsets, the head of a positions range), no own loop went over its charge, and no lease outlives its call
/// (`state_used` comes back to the kept parts of a warm call).
#[test]
fn sweeps_through_the_word_start_and_the_check() -> Result<()> {
    let mut bad = Vec::new();
    let (mut fuel_stops, mut room_stops, mut word_starts, mut refused) = (0, 0, 0, 0);
    for (tag, spans, t, queries) in [
        ("sweep-start", four_lists(), 10, vec![user("u", Text::words("uword")), user("u", Text::phrase("uword xw0")), user("u", Text::phrase("uword yw0 yw1"))]),
        ("sweep-check", check_spans(), 0, vec![name("rd", Text::phrase("alpha nowhere")), name("rd", Text::phrase("alpha delta")), name("rd", Text::phrase("xw1199 newword"))]),
    ] {
        let (stores, dirs) = two(tag, spans)?;
        let [st, control] = &stores;
        testing::narrow_threshold(st, t);
        for f in &queries {
            let want = control.count(f)?;
            // Warm, both paths (a stop falls back to the whole answer, which keeps parts of its own): the kept parts
            // of the segment are made; what is used after a call is theirs only.
            testing::narrow(st, Narrow::Whole);
            assert_eq!(st.count(f)?, want);
            testing::narrow(st, Narrow::Adaptive);
            assert_eq!(st.count(f)?, want);
            let kept = testing::state_used(st);
            for (what, values) in [("fuel", (64..40_000u64).step_by(397).collect::<Vec<_>>()), ("direct budget", (16..12_000u64).step_by(211).collect())] {
                for v in values {
                    if what == "fuel" {
                        testing::narrow_fuel(st, v);
                    } else {
                        testing::direct_budget(st, v as usize);
                    }
                    testing::log_fuel(st, true);
                    let before = testing::fast_counts(st);
                    let got = st.count(f)?;
                    let log = testing::fuel_log(st);
                    let reads = testing::fuel_reads(st);
                    testing::log_fuel(st, false);
                    let n: Vec<u64> = testing::fast_counts(st).iter().zip(before).map(|(a, b)| a - b).collect();
                    (fuel_stops, room_stops, word_starts, refused) = (fuel_stops + n[17], room_stops + n[18], word_starts + n[WORD_START], refused + n[CHECK_NO]);
                    if got != want {
                        bad.push(format!("{tag} {f:?}, {what} {v}: {got} answers, the control {want}"));
                    }
                    let paid = |p: &str| log.iter().filter(|(x, _)| x == p).count() as u64;
                    for (i, p) in [(0, "Open"), (1, "Positions"), (2, "Directory"), (3, "Offsets"), (4, "Head")] {
                        if reads[i] > paid(p) {
                            bad.push(format!("{tag}, {what} {v}: {} reads of {p}, {} paid", reads[i], paid(p)));
                        }
                    }
                    if n[OVER] > 0 {
                        bad.push(format!("{tag}, {what} {v}: {} loops over their charge", n[OVER]));
                    }
                    if testing::state_used(st) != kept {
                        bad.push(format!("{tag}, {what} {v}: {} bytes used after the call, {kept} kept", testing::state_used(st)));
                    }
                }
                testing::narrow_fuel(st, 0);
                testing::direct_budget(st, 0);
            }
        }
        close(stores, dirs)?;
    }
    assert!(bad.is_empty(), "{} faults, the first:\n{}", bad.len(), bad.iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
    // The sweeps stopped the direct path at many places, for fuel and for room, through both new rules.
    assert!(fuel_stops > 20 && room_stops > 20 && word_starts > 100 && refused > 100, "stops for fuel {fuel_stops}, for room {room_stops}, word starts {word_starts}, refused by the check {refused}");
    Ok(())
}
