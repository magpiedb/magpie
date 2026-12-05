//! Gate 4c, part 2 (docs/DESIGN-PIECES.md "Gate 4c"; D302): the `trace_id` column of a segment, kept in the reader
//! state, for a phrase next to a key that is not a trace id (a user, a session, a name).
//!
//! THE RULE OF THESE TESTS (as tests/narrow.rs and tests/start.rs): every answer is the answer of a control store
//! (pieces off) and of the scan search on the same store; a test of a rule asserts the counts and the charges of ONE
//! call (`logged`), so that the rule, not a fallback, gave the answer.
//!
//! - T29 `the_trace_id_column_is_kept`: a warm call pays no look-up, open or walk of the dictionary of `trace_id`
//!   (before D302 every call paid them: on `small` 6.5 million steps a segment, more than the fuel of a call); the
//!   ordinals of each segment are read with that segment's own column (two segments, other ids in each).
//! - T30 `a_stop_makes_nothing_and_the_fuel_pays_the_making`: D190's bound. The whole answer makes no column; a
//!   call whose fuel ends in the making of the first column makes, pays and keeps none, and spent at most its fuel;
//!   the fuel of the code pays the making of a large dictionary's column (its walk charged by the blocks of its index).
//! - T34 `the_bound_holds_at_every_stop`: the same bound at every stop point of a cold call (the re-check's sweep).
//! - T31 `the_kept_ids_are_reserved_and_follow_a_merge`: the kept column is reserved by its estimate in the reader
//!   state; after a merge (new segment ids) the next call makes the column of the new segment and its answers are
//!   the control's.

use magpiedb::testing::Narrow;
use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-ids-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn ws(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

fn sp(trace: &str, id: &str, at: i64, input: &str, user: &str) -> Span {
    let mut s = Span::new(trace, id, "model_generation", at);
    (s.input, s.output, s.ended_at) = (input.to_string(), format!("{id} out"), Some(at + 1));
    s.user_id = Some(user.into());
    s
}

/// The spans of a commit: for each trace `t<k>` of user `u`, an owner of a long input and 3 spans that send it again
/// (they point to the owner's pieces), and the 4th one adds a word of its own; then `fill` traces of user `v` with
/// one short span each (other ids in the dictionary of the segment, 66 bytes each, no shared prefix).
fn commit_spans(traces: std::ops::Range<usize>, fill: usize, tag: &str) -> Vec<Span> {
    let long = ws("c", 1_200);
    let mut out = Vec::new();
    for k in traces {
        let t = format!("t{k}");
        let at = 1_000 * k as i64;
        out.push(sp(&t, &format!("o{k}"), at, &long, "u"));
        for i in 0..3 {
            out.push(sp(&t, &format!("b{k}x{i}"), at + 1 + i, &long, "u"));
        }
        out.push(sp(&t, &format!("p{k}"), at + 5, &format!("{long}own{k} tail"), "u"));
    }
    for i in 0..fill {
        // A long id that shares no prefix with the others: a large dictionary for few spans.
        let h = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let id = format!("{tag}{h:016x}{:016x}{:016x}{:016x}", h.rotate_left(17) ^ 0xA5A5, h.rotate_left(31).wrapping_mul(3), !h);
        out.push(sp(&id, "s", 500_000 + i as i64, "short words", "v"));
    }
    out
}

/// A phrase of 10 positions or more over a seam of the span `p0` of `commit_spans`: where its text stops being the
/// pieces of its owner (its last piece holds `own0 tail`, so it is its own). The 8 words before that seam and up to
/// 4 after it. The seam is asked from the cutter itself.
fn over_the_seam() -> String {
    let long = ws("c", 1_200);
    let text = format!("{long}own0 tail");
    let mut cutter = magpiedb::internals::Cutter::new(magpiedb::internals::TARGET);
    let owner: std::collections::HashSet<usize> = cutter.cut(&long).pieces.iter().map(|p| p.0).collect();
    let seam = cutter.cut(&text).pieces.iter().map(|p| p.0).take_while(|end| owner.contains(end)).last().expect("the span starts with pieces of its owner");
    let before: Vec<&str> = text[..seam].split_whitespace().collect();
    let after: Vec<&str> = text[seam..].split_whitespace().collect();
    assert!(before.len() >= 8 && after.len() >= 2, "{} words before the seam, {} after it", before.len(), after.len());
    [&before[before.len() - 8..], &after[..after.len().min(4)]].concat().join(" ")
}

/// A store with pieces and its control with none, with the same commits (one segment each).
fn two(tag: &str, commits: &[Vec<Span>]) -> Result<([Store; 2], [std::path::PathBuf; 2])> {
    let dirs = [dir(&format!("{tag}-pieces")), dir(&format!("{tag}-control"))];
    let o = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let stores = [Store::open(&dirs[0], Options { pieces: true, ..o.clone() })?, Store::open(&dirs[1], Options { pieces: false, ..o })?];
    for st in &stores {
        for c in commits {
            st.write(c.clone())?;
            st.commit()?;
        }
        assert_eq!(st.segment_count(), commits.len(), "one segment for each commit");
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

fn sum(log: &[(String, u64)], p: &str) -> u64 {
    log.iter().filter(|(x, _)| x == p).map(|x| x.1).sum()
}

const DIRECT: usize = 15;
const NO_FUEL: usize = 17;
const HOLDS: usize = 22;
const OVER: usize = 23;

fn user(u: &str, t: Text) -> Filter {
    Filter { user_id: Some(u.into()), text: Some(t), ..Default::default() }
}

/// T29. Two segments (traces t0 to t2, then t3 to t5, each with 200 traces of user `v` of their own). A phrase next
/// to the user: its candidates with a pointer reach `holds`, which needs their trace ids (no trace key).
#[test]
fn the_trace_id_column_is_kept() -> Result<()> {
    let (stores, dirs) = two("kept", &[commit_spans(0..3, 200, "a"), commit_spans(3..6, 200, "b")])?;
    let [st, control] = &stores;
    let found = user("u", Text::phrase("cw5 cw6"));
    let none = user("u", Text::phrase("cw5 cw7"));
    let own = user("u", Text::phrase("cw1199 own4"));
    // The largest block of the dictionary of trace ids of either segment, once decompressed.
    let largest = (0..2).map(|seg| -> Result<u64> {
        let mut p = testing::probe_ids(st, seg);
        p.look()?;
        Ok(p.open()?.0)
    }).collect::<Result<Vec<u64>>>()?.into_iter().min().unwrap_or(0);
    assert!(largest >= 1_000, "a dictionary of a few KB: {largest}");
    // The first call makes what a segment keeps: the column of trace ids of each segment is looked up, opened and the
    // blocks of its dictionary walked, each paid before it.
    let (got, n, log) = logged(st, &found);
    assert_eq!((got, n[IDS_MADE]), (30, 2), "{n:?}");
    assert!(["Directory", "ColumnOpen", "Blocks"].iter().all(|p| sum(&log, p) > 0), "the making of the columns is paid");
    // Every answer is the control's and the scan's.
    assert_eq!(same(st, control, &found), 30);
    assert_eq!(same(st, control, &none), 0);
    assert_eq!(same(st, control, &own), 1);
    // A warm call: the direct path answered both segments, `holds` needed trace ids, and NOTHING of the column of
    // trace ids was paid again: no look-up in the directory, no open, no walk of the blocks of its dictionary.
    // `own4` is in the second segment only: the first has no answer and no direct work (D300: a word in no list).
    for (f, segments) in [(&found, 2), (&none, 2), (&own, 1)] {
        let (got, n, log) = logged(st, f);
        assert_eq!(got, control.count(f)?, "{f:?}");
        assert_eq!(n[DIRECT], segments, "{f:?}: the direct path answered the segments with candidates: {n:?}");
        assert!(n[HOLDS] > 0, "{f:?}: candidates with a pointer reached holds: {n:?}");
        assert_eq!(n[OVER], 0, "{f:?}: {n:?}");
        let paid: Vec<(&str, u64)> = ["Directory", "ColumnOpen", "Blocks"].iter().map(|p| (*p, sum(&log, p))).collect();
        assert!(paid.iter().all(|x| x.1 == 0), "{f:?}: a warm call paid the column of trace ids again: {paid:?}");
        // TEXT of an ordinal is still paid for each call, by the largest block of the kept dictionary.
        let texts: Vec<u64> = log.iter().filter(|x| x.0 == "Text").map(|x| x.1).collect();
        assert!(!texts.is_empty() && texts.iter().all(|t| *t >= 3 * largest), "{f:?}: TEXT {texts:?} for a largest block of {largest} bytes");
    }
    close(stores, dirs)
}

const IDS_MADE: usize = 35;
const IDS_HITS: usize = 36;

/// The kept parts that are columns of trace ids.
fn kept(st: &Store) -> u64 {
    testing::state_parts(st).iter().filter(|p| p.0 == "trace ids").count() as u64
}

/// The start of a cold call (T30, T34): no part of the reader state, then a call on the policy Whole, which makes the
/// kept columns of the pieces and never a column of trace ids. `state_parts` must have been called once.
fn cold(st: &Store, f: &Filter) {
    testing::state_budget(st, 1);
    testing::state_budget(st, 0);
    testing::narrow(st, Narrow::Whole);
    let (got, n, _) = logged(st, f);
    assert_eq!((got, n[IDS_MADE]), (30, 0), "the whole answer makes no column of trace ids: {n:?}");
    testing::narrow(st, Narrow::Adaptive);
    assert_eq!(kept(st), 0, "a cold start: no column of trace ids");
}

/// The charges of the making of the first column of trace ids in a cold call's log: (the steps before its DIRECTORY,
/// that DIRECTORY): the last DIRECTORY before the first BLOCKS.
fn first_making(log: &[(String, u64)]) -> (u64, u64) {
    let blocks = log.iter().position(|x| x.0 == "Blocks").expect("a column of trace ids was made");
    let dir = log[..blocks].iter().rposition(|x| x.0 == "Directory").expect("its DIRECTORY");
    (log[..dir].iter().map(|x| x.1).sum(), log[dir].1)
}

/// T30 (D190's bound; the review of `cef2d4c`, M2, and its re-check of `33de925`, F1). 20,000 other traces of 66-byte
/// ids in each of two segments: a large dictionary of trace ids (before the fix its walk was charged by its bytes,
/// more than the fuel of a call). (1) The whole answer never reads trace ids. (2) A cold call whose fuel ends in the
/// middle of the DIRECTORY of the first column: it stops for no fuel, the whole answer answers, and NO column is made,
/// paid or kept, and it spent at most its fuel. (The re-check put back a making after the stop with no charge: the
/// first version of this test, with a fuel above the making of both columns, passed; this one fails.) (3) The fuel of
/// the code pays the making of both columns (the walk of a dictionary charged by the blocks its index counts): no
/// stop, BLOCKS paid for each. (4) A warm call finds both and pays none of it.
#[test]
fn a_stop_makes_nothing_and_the_fuel_pays_the_making() -> Result<()> {
    let commits = [commit_spans(0..3, 20_000, "a"), commit_spans(3..6, 20_000, "b")];
    let (stores, dirs) = two("bound", &commits)?;
    let [st, control] = &stores;
    let found = user("u", Text::phrase("cw5 cw6"));
    testing::state_parts(st);
    // (1) and the charges of a cold call with no limit, in order.
    cold(st, &found);
    testing::narrow_fuel(st, 1 << 32);
    let (got, n, log) = logged(st, &found);
    assert_eq!((got, n[NO_FUEL], n[IDS_MADE]), (30, 0, 2), "{n:?}");
    let (before, dir) = first_making(&log);
    // (2) A stop in the making of the first column.
    cold(st, &found);
    let fuel = before + dir / 2;
    testing::narrow_fuel(st, fuel);
    let (got, n, log) = logged(st, &found);
    assert_eq!(got, 30, "the answer of the control");
    assert!(n[NO_FUEL] >= 1, "the call stopped for no fuel: {n:?}");
    let paid = log.iter().filter(|x| x.0 == "Blocks").count() as u64;
    assert_eq!((n[IDS_MADE], paid, kept(st)), (0, 0, 0), "a stop in the making of the first column (fuel {fuel}): columns made, paid, kept");
    let spent: u64 = log.iter().map(|x| x.1).sum();
    assert!(spent <= fuel, "the call spent {spent} steps of direct work, over its fuel {fuel}");
    // (3) The fuel of the code pays the making of both columns, with no stop.
    cold(st, &found);
    testing::narrow_fuel(st, 0);
    let (got, n, log) = logged(st, &found);
    assert_eq!((got, n[NO_FUEL], n[DIRECT], n[IDS_MADE]), (30, 0, 2, 2), "the fuel of the code made both columns with no stop: {n:?}");
    assert_eq!(log.iter().filter(|x| x.0 == "Blocks").count(), 2, "the walk of each was paid");
    // (4) Warm.
    let (got, n, log) = logged(st, &found);
    assert_eq!((got, n[IDS_MADE], n[IDS_HITS]), (30, 0, 2), "{n:?}");
    assert!(["Directory", "ColumnOpen", "Blocks"].iter().all(|p| sum(&log, p) == 0), "a warm call paid the column again");
    assert_eq!(answer(st, &found), answer(control, &found));
    close(stores, dirs)
}

/// T34 (D190's bound at EVERY stop point; the sweep of the re-check of `33de925`). The store of T30. For each fuel,
/// from a cold start: one step under, at and 64 steps over each charge of the making of the columns of trace ids, and
/// 48 even points of the cold call's steps: the answer is the control's, the columns made == their BLOCKS charges ==
/// the parts kept, and the steps spent are at most the fuel. Some fuels must stop before a column is paid.
#[test]
fn the_bound_holds_at_every_stop() -> Result<()> {
    let commits = [commit_spans(0..3, 20_000, "a"), commit_spans(3..6, 20_000, "b")];
    let (stores, dirs) = two("sweep", &commits)?;
    let [st, control] = &stores;
    let found = user("u", Text::phrase("cw5 cw6"));
    assert_eq!(control.count(&found)?, 30);
    testing::state_parts(st);
    cold(st, &found);
    testing::narrow_fuel(st, 1 << 32);
    let (got, n, log) = logged(st, &found);
    assert_eq!((got, n[IDS_MADE], n[NO_FUEL]), (30, 2, 0), "{n:?}");
    let total: u64 = log.iter().map(|x| x.1).sum();
    let mut fuels: Vec<u64> = Vec::new();
    let mut at = 0u64;
    for (p, x) in &log {
        if ["Directory", "ColumnOpen", "Blocks"].contains(&p.as_str()) {
            fuels.extend([(at + x).saturating_sub(1), at + x, at + x + 64]);
        }
        at += x;
    }
    fuels.extend((1..=48u64).map(|k| total * k / 48));
    fuels.retain(|f| *f > 0);
    fuels.sort();
    fuels.dedup();
    let (mut bad, mut before_paid) = (Vec::new(), 0);
    for &fuel in &fuels {
        cold(st, &found);
        testing::narrow_fuel(st, fuel);
        let (got, n, log) = logged(st, &found);
        let paid = log.iter().filter(|x| x.0 == "Blocks").count() as u64;
        let spent: u64 = log.iter().map(|x| x.1).sum();
        let k = kept(st);
        if n[NO_FUEL] > 0 && paid < 2 {
            before_paid += 1;
        }
        if !(got == 30 && n[IDS_MADE] == paid && k == paid && spent <= fuel) {
            bad.push(format!("fuel {fuel}: answer {got}, stops {}, made {}, BLOCKS paid {paid}, kept {k}, spent {spent}", n[NO_FUEL], n[IDS_MADE]));
        }
    }
    assert!(before_paid > 0, "the sweep must reach a stop before a column is paid");
    assert!(bad.is_empty(), "{} of {} fuels break D190's bound, the first: {}", bad.len(), fuels.len(), bad[0]);
    testing::narrow_fuel(st, 0);
    close(stores, dirs)
}

/// T31. The kept column of each segment holds a lease of at least its estimate in the reader state (the open of the
/// column and the preflight). A delete and `purge_deleted` write the first segment again (a new segment id): the next
/// call makes the column of the new segment, its ordinals are those of the new segment, and the answers are the
/// control's; then a warm call pays nothing of it.
#[test]
fn the_kept_ids_are_reserved_and_follow_a_merge() -> Result<()> {
    let (stores, dirs) = two("merge", &[commit_spans(0..3, 200, "a"), commit_spans(3..6, 200, "b")])?;
    let [st, control] = &stores;
    let found = user("u", Text::phrase("cw5 cw6"));
    testing::state_parts(st);
    assert_eq!(same(st, control, &found), 30);
    let parts = testing::state_parts(st);
    let ids: Vec<_> = parts.iter().filter(|p| p.0 == "trace ids").collect();
    assert_eq!(ids.len(), 2, "one kept column of trace ids for each segment: {parts:?}");
    for p in &ids {
        assert!(p.2 > testing::LOOK_BYTES && p.1 >= p.2, "reserved {} bytes for an estimate of {}", p.1, p.2);
    }
    let ids_before: Vec<String> = st.segments()?.into_iter().filter(|x| x.index == "spans").map(|x| x.id).collect();
    for s in &stores {
        s.delete_trace("t0")?;
        s.commit()?;
        s.purge_deleted()?;
    }
    let ids_after: Vec<String> = st.segments()?.into_iter().filter(|x| x.index == "spans").map(|x| x.id).collect();
    assert!(ids_after.iter().any(|x| !ids_before.contains(x)), "a new segment after the purge: {ids_before:?} {ids_after:?}");
    let made = testing::fast_counts(st)[IDS_MADE];
    assert_eq!(same(st, control, &found), 25);
    assert!(testing::fast_counts(st)[IDS_MADE] > made, "the new segment made its own kept column");
    for f in [&found, &user("u", Text::phrase("cw5 cw7")), &user("u", Text::phrase("cw1199 own1"))] {
        let (got, n, log) = logged(st, f);
        assert_eq!(got, control.count(f)?, "{f:?}");
        assert_eq!((n[IDS_MADE], n[OVER]), (0, 0), "{f:?}: {n:?}");
        assert!(["Directory", "ColumnOpen", "Blocks"].iter().all(|p| sum(&log, p) == 0), "{f:?}: a warm call after the merge paid the column again");
    }
    assert_eq!(same(st, control, &user("u", Text::phrase("cw1199 own1"))), 1);
    close(stores, dirs)
}

/// The bytes of a zstd decompression context once it has decoded a block (`ZSTD_sizeof_DCtx`, zstd 1.6): what
/// `read_block` of tantivy-sstable 0.27 makes in C (`Decompressor::new()`) for each compressed block of a dictionary
/// it decodes, and frees after it.
fn dctx_bytes() -> usize {
    let text: String = (0..20_000u64).map(|i| format!("{:016x}", i.wrapping_mul(0x9E37_79B9_7F4A_7C15))).collect();
    let packed = zstd::bulk::compress(text.as_bytes(), 3).unwrap();
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    let mut d = zstd::zstd_safe::DCtx::create();
    d.decompress(&mut out, &packed).unwrap();
    assert_eq!(out.len(), text.len());
    d.sizeof()
}

/// T32 (D302 version 2, point 2 (c)). A call that decodes the text of an ordinal reserves, before its first TEXT, the
/// block it decompresses into AND the zstd context that the decode makes (B3 reserved the block only).
#[test]
fn the_decode_of_a_trace_id_is_reserved_with_its_context() -> Result<()> {
    let (stores, dirs) = two("dctx", &[commit_spans(0..3, 200, "a")])?;
    let [st, control] = &stores;
    let found = user("u", Text::phrase("cw5 cw6"));
    assert_eq!(same(st, control, &found), 15);
    let mut p = testing::probe_ids(st, 0);
    p.look()?;
    let largest = p.open()?.0 as usize;
    let dctx = dctx_bytes();
    eprintln!("the largest block of the dictionary: {largest} bytes; a zstd context: {dctx} bytes");
    testing::log_fuel(st, true);
    assert_eq!(st.count(&found)?, 15);
    let log = testing::fuel_log_all(st);
    testing::log_fuel(st, false);
    let first = log.iter().position(|x| x.0 == "Text").expect("a TEXT: the trace ids were decoded");
    let room = log[..first].iter().filter(|x| x.0 == "Room").map(|x| x.1 as usize).max().unwrap_or(0);
    assert!(room >= largest + dctx, "before the first TEXT the largest reservation is {room} bytes: not the block ({largest}) and the zstd context ({dctx})");
    close(stores, dirs)
}

/// Gate 6 integration (the item "gate 4's whole-answer trace-id decode reserves nothing"). THE WHOLE ANSWER (gate 4:
/// fast.rs `long`) reads the id of the trace of each candidate with a pointer too. It takes the kept column (D302)
/// and reserves, in the search budget of the call and before the first id is decoded, the block that the decode
/// decompresses into and the zstd context (as the direct path does, T32), then each id and its place in the map.
/// Before: it opened the column for the call and reserved nothing of the open, the decode or the ids.
/// The test: the policy Whole, and a phrase of 10 positions or more over a seam of a span with a pointer (only such
/// a phrase is tested against the recipes: D). With the default search budget the whole answer tests spans against
/// their recipes. With a search budget under one zstd context it cannot decode an id: it tests no span (it stops for
/// room before the decode, and the scan answers), and the answer is the control's. And the whole answer makes NO kept
/// column of trace ids (D-g6-7): only the direct path makes one, and pays for it.
#[test]
fn the_whole_answer_reserves_the_decode_of_a_trace_id() -> Result<()> {
    let (stores, dirs) = two("whole-dctx", &[commit_spans(0..3, 200, "a")])?;
    let [st, control] = &stores;
    assert_eq!(kept(st), 0); // starts the list of the parts of the reader state
    let at = testing::FAST_NAMES.iter().position(|n| *n == "spans tested against their recipes (D)").expect("the count of D");
    let tested = |st: &Store| testing::fast_counts(st)[at];
    let phrase = over_the_seam();
    let found = Filter { text: Some(Text::phrase(&phrase)), ..Default::default() };
    testing::narrow(st, testing::Narrow::Whole);
    let before = tested(st);
    let want = same(st, control, &found);
    assert!(want > 0, "the phrase {phrase:?} is in the store");
    let with_room = tested(st) - before;
    assert!(with_room > 0, "with the default search budget the whole answer tests the spans with a pointer (the phrase {phrase:?})");
    assert_eq!(kept(st), 0, "the whole answer made a kept column of trace ids: only the direct path makes one");
    let dctx = dctx_bytes();
    assert!(dctx > 64 << 10, "a zstd context is {dctx} bytes: the budget of this test is under it");
    testing::search_budget(st, 64 << 10);
    let before = tested(st);
    assert_eq!(same(st, control, &found), want);
    let without = tested(st) - before;
    testing::search_budget(st, 0);
    testing::narrow(st, testing::Narrow::Adaptive);
    eprintln!("the whole answer tested {with_room} spans with the default search budget, {without} with 64 KiB (a zstd context: {dctx} bytes); the phrase {phrase:?} is in {want} spans");
    assert_eq!(without, 0, "a search budget of 64 KiB has no room for the zstd context of one decode ({dctx} bytes), and the whole answer tested {without} spans: it decoded ids with no reservation");
    close(stores, dirs)
}
