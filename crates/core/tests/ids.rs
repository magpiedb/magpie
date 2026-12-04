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
//! - T30 `a_stop_at_the_trace_ids_makes_them_after`: with a fuel that pays the warm work of a call but not the open of
//!   the column, a call stops for no fuel, the whole answer answers, and the column is made after the stop (free
//!   work, as the kept columns of D195); a later call answers by the direct path with no stop.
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
const IDS_AFTER: usize = 37;

/// T30. 5,000 other traces in each segment: the walk of the blocks of a dictionary of trace ids is charged far more
/// than the warm work of a call. The fuel of a call pays its warm work (measured on a warm twin, the column of trace
/// ids aside) and 4,096 steps more, never that walk. The kept columns of the pieces are made first by the whole
/// answer (it never reads trace ids). A call stops at the column of the first segment that has none, the whole
/// answer answers, and the column is made after the stop; the third call is answered by the direct path in both
/// segments with no stop.
#[test]
fn a_stop_at_the_trace_ids_makes_them_after() -> Result<()> {
    let commits = [commit_spans(0..3, 5_000, "a"), commit_spans(3..6, 5_000, "b")];
    let (stores, dirs) = two("after", &commits)?;
    let [warm, control] = &stores;
    let found = user("u", Text::phrase("cw5 cw6"));
    same(warm, control, &found);
    let (_, _, log) = logged(warm, &found);
    let work: u64 = log.iter().filter(|x| !["Directory", "ColumnOpen", "Blocks"].contains(&x.0.as_str())).map(|x| x.1).sum();
    let tdir = dir("after-twin");
    let twin = Store::open(&tdir, Options { pieces: true, commit_interval: None, durability: Durability::None, ..Default::default() })?;
    for c in &commits {
        twin.write(c.clone())?;
        twin.commit()?;
    }
    testing::narrow(&twin, Narrow::Whole);
    assert_eq!(twin.count(&found)?, 30);
    testing::narrow(&twin, Narrow::Adaptive);
    testing::narrow_fuel(&twin, work + 4_096);
    // Each call: [stops for no fuel, segments answered by the direct path, columns made, of them after a stop, found].
    let mut seen: Vec<[u64; 5]> = Vec::new();
    for call in 1..=3 {
        let (got, n, _) = logged(&twin, &found);
        assert_eq!(got, 30, "call {call}: the answer of the control");
        seen.push([n[NO_FUEL], n[DIRECT], n[IDS_MADE], n[IDS_AFTER], n[IDS_HITS]]);
    }
    // Call 1: the first segment stops at its column, which is made after the stop; the second takes the whole answer
    // with no try. Call 2: the first segment finds its column; the second stops at its own. Call 3: both found.
    assert_eq!(seen, vec![[1, 0, 1, 1, 0], [1, 1, 1, 1, 1], [0, 2, 0, 0, 2]], "the calls");
    assert_eq!(answer(&twin, &found), answer(control, &found));
    twin.close()?;
    std::fs::remove_dir_all(tdir)?;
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
