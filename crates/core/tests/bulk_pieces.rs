//! Bulk loads in groups (bulk.rs, ANU-131) of a store with pieces (ANU-72; D644 to D647): the writer thread decides
//! which span owns a piece, the workers index finished documents. So a pointer and its owner are often in two groups
//! that are indexed side by side, in any order.
//!
//! THE RULE OF THESE TESTS: a control store with no pieces and no groups gets the same calls, and every answer is the
//! same; after every commit the invariants of pieces hold on what the index says (`shared/invariants.rs`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use magpiedb::testing::{self, BulkLimits};
use magpiedb::*;

/// Seeds on four threads.
#[path = "shared/seeds.rs"]
mod seeds;
use seeds::each_seed;

#[path = "shared/invariants.rs"]
mod invariants;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!("magpie-bulk-pieces-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Groups of `text` bytes that the caller sent, from the first span on; the first group of every three is ready last.
fn groups_of(text: usize) -> BulkLimits {
    BulkLimits { workers: 3, text_bytes: text, held_bytes: 1 << 30, heap_bytes: 256 << 20, start_bytes: 0, commit_text: 1 << 40, commit_facts: 1 << 40, pieces_bytes: 0, commit_log: 1 << 40, max_wait_ms: 10_000, slow_ms: 5, fail_group: 0 }
}

/// Every commit is a call of the test, and nothing is merged away in between that a test counts.
fn opts(pieces: bool) -> Options {
    Options { commit_interval: None, durability: Durability::Os, pieces, ..Default::default() }
}

fn open(dir: &Path, opts: Options, limits: Option<BulkLimits>) -> Store {
    testing::BULK.set(limits);
    let st = Store::open(dir, opts).unwrap();
    testing::BULK.set(None);
    st
}

fn control(dir: &Path, opts: &Options) -> Store {
    let dirty = testing::DIRTY.replace(0);
    let st = open(dir, Options { pieces: false, load_memory_bytes: Some(0), ..opts.clone() }, None);
    testing::DIRTY.set(dirty);
    st
}

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

/// A message of a trace, 1 to 4 KB: words of its own and words that every message has.
fn message(trace: u64, k: u64) -> String {
    (0..120 + (trace * 7 + k * 31) % 300).map(|i| if i % 3 == 0 { format!("word{} ", (k * 13 + i) % 40) } else { format!("t{trace}m{k}w{i} ") }).collect()
}

/// The chat of a trace up to this message, as an agent sends it in each step.
fn chat(trace: u64, messages: u64) -> String {
    (0..messages).map(|k| message(trace, k)).collect()
}

fn span(trace: u64, id: u64, at: i64, input: String, output: String) -> Span {
    Span { input, output, ended_at: Some(at + 3), user_id: Some(format!("u{}", trace % 3)), ..Span::new(format!("t{trace}"), format!("s{id}"), "llm", at) }
}

/// A chat of `calls` steps: the input of each is the chat before it, its output the next message.
fn steps(trace: u64, calls: u64) -> Vec<Span> {
    (0..calls).map(|k| span(trace, k, trace as i64 * 1000 + k as i64, chat(trace, k + 1), message(trace, k + 1))).collect()
}

/// Every span with every field, and the answers that are made from texts.
fn everything(st: &Store) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let export: String = st.export(&ExportQuery::default()).unwrap().collect::<Result<_>>().unwrap();
    let mut lines: Vec<&str> = export.lines().collect();
    lines.sort_unstable(); // copies with one start come in no promised order
    out.insert("export".into(), lines.join("\n"));
    out.insert("counts".into(), format!("{} {}", st.span_count(), st.trace_count()));
    for t in &st.find_traces(&TraceQuery { limit: 100_000, ..Default::default() }).unwrap().traces {
        let mut spans = st.get_trace(&t.trace_id).unwrap();
        spans.sort_by_key(|s| serde_json::to_string(s).unwrap());
        out.insert(format!("trace {}", t.trace_id), serde_json::to_string(&(t, spans)).unwrap());
    }
    for text in [
        Text::words("word1"),
        Text::words("word39 t1m2w4"),
        Text::phrase("t1m0w1 t1m0w2 word3"),
        Text::words("t3m1w1 t3m4w2"),
        Text::words("end"),
        Text::phrase("end word0"),
        Text::contains("m3w10"),
        Text::prefix("t2m1"),
    ] {
        let filter = Filter { text: Some(text.clone()), ..Default::default() };
        out.insert(format!("count {text:?}"), format!("{:?}", st.count(&filter)));
        let mut rows: Vec<String> = st.search_query(&SearchQuery { filter, limit: 1000, preview_chars: Some(300), ..Default::default() }).unwrap().spans.iter().map(|h| format!("{h:?}")).collect();
        rows.sort_unstable();
        out.insert(format!("page {text:?}"), rows.join("\n"));
    }
    out
}

fn same(when: &str, got: &Store, want: &Store) {
    let (got, want) = (everything(got), everything(want));
    assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "{when}");
    for (k, a) in &got {
        let b = &want[k];
        if a != b {
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let show = |t: &str| String::from_utf8_lossy(&t.as_bytes()[at.saturating_sub(60)..(at + 60).min(t.len())]).to_string();
            panic!("{when}: `{k}` differs at byte {at} of {} and {}: {:?} and {:?}", a.len(), b.len(), show(a), show(b));
        }
    }
}

fn check(when: &str, st: &Store) -> invariants::Seen {
    invariants::check(st).unwrap_or_else(|e| panic!("{when}: {e}"))
}

/// Copies a store folder as it is now (a hard stop of the process), without the lock files. The files are copied one after
/// the other, and a merge can end in the middle: its new `meta.json` then names a segment that is not in the copy. No hard
/// stop leaves such a folder, so the copy starts again when a `meta.json` changed.
fn copy(from: &Path, to: &Path) {
    let metas = || ["meta.json", "traces/meta.json"].map(|f| std::fs::read(testing::live(from).join(f)).ok());
    for _ in 0..100 {
        let before = metas();
        let _ = std::fs::remove_dir_all(to);
        copy_files(from, to);
        if metas() == before {
            return;
        }
    }
    panic!("the store {} was never quiet for one copy", from.display());
}

/// Copies a store folder as it is now (a hard stop of the process), without the lock files.
fn copy_files(from: &Path, to: &Path) {
    let (from, to) = (&testing::live(from), &testing::copy_layout(from, to).unwrap());
    for sub in ["", "wal", "spool", "traces"] {
        let Ok(files) = std::fs::read_dir(from.join(sub)) else { continue };
        std::fs::create_dir_all(to.join(sub)).unwrap();
        for e in files.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.file_type().is_ok_and(|t| t.is_file()) && !name.contains("lock") && !name.ends_with(".tmp") {
                let _ = std::fs::copy(e.path(), to.join(sub).join(&name)); // a segment of a worker can go or grow
            }
        }
    }
}

/// Random writes, upserts, deletes, drops and commits of chats, in groups of one span up to groups of many. The group
/// with the owner of a piece is often ready after the groups of its pointers. One seed in three has rebuilds of trace
/// hours in the middle of the load too (`testing::DIRTY`), and one in four a store that commits by itself.
#[test]
fn a_store_with_groups_and_pieces_gives_the_answers_of_a_store_with_neither() {
    let all = each_seed(18, |seed| {
        let mut seen = [0usize; 10];
        let mut r = Rng(seed * 77 + 5);
        let (a, b) = (Dir::new("with"), Dir::new("without"));
        let opts = Options {
            durability: if seed % 2 == 0 { Durability::Os } else { Durability::None },
            trace_cache_spans: [500_000, 30, 500_000][(seed % 3) as usize],
            mask: (seed % 5 == 0).then(|| serde_json::from_str(r#"{"rules": [{"name": "w", "pattern": "word1[0-9]"}]}"#).unwrap()),
            ..opts(true)
        };
        let limits = BulkLimits {
            workers: 2 + (seed % 3) as usize,
            heap_bytes: if seed % 5 == 0 { 2 << 20 } else { 256 << 20 },
            held_bytes: if seed % 7 == 0 { 8 << 10 } else { 1 << 30 },
            commit_text: if seed % 4 == 3 { 300 << 10 } else { 1 << 40 },
            ..groups_of([1, 6_000, 60_000][(seed / 3 % 3) as usize])
        };
        testing::CUT_ALL.set(seed % 2 == 0); // else as the product cuts: only what repeats
        testing::DIRTY.set(if seed % 3 == 2 { seed } else { 0 });
        let with = open(&a.0, opts.clone(), Some(limits));
        testing::DIRTY.set(0);
        let without = control(&b.0, &opts);
        let both = [&with, &without];
        for step in 0..80 {
            let when = format!("seed {seed}, step {step}");
            let some = |r: &mut Rng, end: &str| -> Vec<Span> {
                (0..1 + r.below(5))
                    .map(|_| {
                        let (t, s) = (r.below(6), r.below(9));
                        // Two hours per trace: a piece is shared inside one hour only.
                        let at = (t * 3_600_000 + s % 2 * 3_600_000 + s * 1000) as i64;
                        let input = match r.below(4) {
                            0 => chat(t, s + 1) + end,
                            1 => format!("{}{end}{}", chat(t, s / 2), message(t, s + r.below(3))),
                            2 => format!("{end}{}", chat(t, s)),
                            _ => format!("{end}short"),
                        };
                        span(t, s, at, input, if r.below(2) == 0 { message(t, s + 1) } else { String::new() })
                    })
                    .collect()
            };
            match r.below(20) {
                0..=6 => {
                    let v = some(&mut r, "start ");
                    let _ = both.map(|s| s.write(v.clone()).unwrap());
                }
                7..=13 => {
                    let v = some(&mut r, "end ");
                    let _ = both.map(|s| s.upsert(v.clone()).unwrap());
                }
                14 | 15 => {
                    let t = format!("t{}", r.below(6));
                    let _ = both.map(|s| s.delete_trace(&t).unwrap());
                }
                16 if step % 3 == 0 => {
                    let what = DeleteTraces::TraceIds(vec![format!("t{}", r.below(6))]);
                    let reports = both.map(|s| s.delete_traces(&what).unwrap());
                    assert_eq!(reports[0].spans_deleted, reports[1].spans_deleted, "{when}");
                }
                17 if step % 5 == 0 => {
                    let cutoff = r.below(3) as i64 * 3_600_000;
                    let reports = both.map(|s| s.drop_before(cutoff).unwrap());
                    assert_eq!(reports[0].spans_dropped, reports[1].spans_dropped, "{when}");
                }
                _ => {
                    let _ = both.map(|s| s.commit().unwrap());
                    same(&when, &with, &without);
                    seen.iter_mut().zip(check(&when, &with)).for_each(|(s, c)| *s += c);
                }
            }
        }
        let counts = (testing::bulk_counts(&with), testing::piece_counts(&with), testing::rebuild_counts(&with)[1]);
        with.close().unwrap();
        without.close().unwrap();
        let (with, without) = (open(&a.0, opts.clone(), None), control(&b.0, &opts));
        same(&format!("seed {seed}, opened again"), &with, &without);
        check(&format!("seed {seed}, opened again"), &with);
        with.close().unwrap();
        without.close().unwrap();
        (counts, seen)
    });
    let (mut groups, mut plans, mut rebuilt, mut seen) = ([0u64; 6], [0u64; 32], 0, [0usize; 10]);
    for ((g, p, r), s) in all {
        groups.iter_mut().zip(g).for_each(|(s, c)| *s += c);
        plans.iter_mut().zip(p).for_each(|(s, c)| *s += c);
        rebuilt += r;
        seen.iter_mut().zip(s).for_each(|(s, c)| *s += c);
    }
    eprintln!("{groups:?} {rebuilt} rebuilt, {seen:?}, {plans:?}");
    // The cases did happen: groups, documents taken out of a group, deletes that waited for a group; pointers and
    // stitches; upserts of an old version with pieces in the same commit and in the index; rebuilds.
    assert!(groups[0] > 1000 && groups[2] > 30 && groups[3] > 100, "{groups:?}");
    assert!(seen[2] > 5_000 && seen[4] > 500, "{seen:?}");
    assert!(plans[16] > 20 && plans[17] > 5 && rebuilt > 100, "{plans:?}, {rebuilt} rebuilt");
    assert_eq!(testing::DOCUMENTS_GREW.load(Ordering::Relaxed), 0, "a document is larger than the room that was counted for it");
}

/// The six names of a new segment go on Tantivy's list before its files are made (change 9 of our Tantivy), so each
/// living segment must have all six: a name without a file fails Tantivy's look at the checksums. The groups of a load,
/// small commits, updates with deletes and merges, with pieces and without; both indexes.
#[test]
fn every_segment_has_the_six_files_that_are_on_the_list() {
    for pieces in [false, true] {
        let dir = Dir::new("listed");
        let st = open(&dir.0, opts(pieces), Some(groups_of(4000)));
        for trace in 0..6 {
            st.write(steps(trace, 8)).unwrap();
        }
        st.commit().unwrap();
        assert!(testing::bulk_counts(&st)[0] > 3, "no groups");
        st.close().unwrap();
        let st = open(&dir.0, opts(pieces), None);
        for k in 0..30 {
            st.write(steps(10 + k, 3)).unwrap();
            st.upsert(vec![span(k % 6, 0, 1000, "new ".into(), String::new())]).unwrap();
            st.commit().unwrap();
        }
        st.close().unwrap(); // waits for the merges
        for sub in ["", "traces"] {
            let folder = testing::live(&dir.0).join(sub);
            let read = |name: &str| -> serde_json::Value { serde_json::from_slice(&std::fs::read(folder.join(name)).unwrap()).unwrap() };
            let (meta, list) = (read("meta.json"), read(".managed.json"));
            let segments = meta["segments"].as_array().unwrap();
            assert!(!segments.is_empty() && segments.len() < 25, "{sub}: {} segments: no merge ran", segments.len());
            for segment in segments {
                let id = segment["segment_id"].as_str().unwrap().replace('-', "");
                for part in ["fast", "fieldnorm", "idx", "pos", "store", "term"] {
                    let name = format!("{id}.{part}");
                    assert!(std::fs::metadata(folder.join(&name)).is_ok_and(|m| m.len() > 0), "{sub}: no file {name}");
                    assert!(list.as_array().unwrap().iter().any(|n| *n == *name), "{sub}: {name} is not on the list");
                }
            }
        }
    }
}

/// The places of an owner and its pointers, one by one, with every span in a group of its own (and all in one group):
/// the group of the owner is ready last, or it is not in the index when its span is replaced or its trace is deleted.
#[test]
fn an_owner_and_its_pointers_in_two_groups() {
    testing::CUT_ALL.set(true); // also a text that nobody repeats yet: the owner comes first
    type Case = (&'static str, fn(&Store), [usize; 2]);
    // (the least pointer pieces at the end, the least hours that a rebuild wrote)
    let cases: [Case; 7] = [
        ("the pointers are ready before the owner", |st| assert_eq!(st.write(steps(1, 8)).unwrap(), 8), [20, 0]),
        ("the owner is replaced while its group waits", |st| {
            st.write(steps(1, 6)).unwrap();
            st.upsert(vec![span(1, 0, 1000, "end ".into(), String::new())]).unwrap();
            st.write(vec![span(1, 9, 1009, chat(1, 6), String::new())]).unwrap();
        }, [0, 1]),
        ("the owner is replaced by the same text", |st| {
            let v = steps(1, 6);
            st.write(v.clone()).unwrap();
            st.upsert(vec![Span { name: "end".into(), ..v[0].clone() }]).unwrap();
        }, [10, 0]),
        ("a pointer is replaced while its group waits", |st| {
            let v = steps(1, 6);
            st.write(v.clone()).unwrap();
            st.upsert(vec![Span { input: chat(1, 4) + "end ", ..v[5].clone() }]).unwrap();
        }, [10, 0]),
        ("the trace is deleted and comes again", |st| {
            st.write(steps(1, 6)).unwrap();
            st.delete_trace("t1").unwrap();
            st.write(steps(1, 5)).unwrap();
        }, [8, 0]),
        ("the owner is in the last commit and is replaced", |st| {
            st.write(steps(1, 4)).unwrap();
            st.commit().unwrap();
            st.write(vec![span(1, 9, 1009, chat(1, 5), String::new())]).unwrap();
            st.upsert(vec![span(1, 0, 1000, "end ".into(), String::new())]).unwrap();
            st.write(vec![span(1, 10, 1010, chat(1, 5), String::new())]).unwrap();
        }, [0, 1]),
        ("two copies of the owner", |st| {
            let v = steps(1, 5);
            st.write(v.clone()).unwrap();
            st.write(vec![v[0].clone()]).unwrap();
            st.upsert(vec![v[0].clone()]).unwrap();
        }, [0, 0]),
    ];
    for (what, case, want) in cases {
        for (durability, text) in [(Durability::Os, 1), (Durability::None, 1), (Durability::Os, 1 << 30)] {
            let when = format!("{what}, {durability:?}, groups of {text} bytes");
            let (a, b) = (Dir::new("place"), Dir::new("place-control"));
            let opts = Options { durability, ..opts(true) };
            let (st, plain) = (open(&a.0, opts.clone(), Some(BulkLimits { slow_ms: 30, ..groups_of(text) })), control(&b.0, &opts));
            for s in [&st, &plain] {
                s.write(steps(2, 3)).unwrap(); // another trace, whose groups end in between
                case(s);
                s.write(steps(3, 3)).unwrap();
                s.commit().unwrap();
            }
            same(&when, &st, &plain);
            let seen = check(&when, &st);
            assert!(seen[2] >= want[0] && testing::rebuild_counts(&st)[1] >= want[1] as u64, "{when}: {seen:?}, {:?}", testing::rebuild_counts(&st));
            let groups = testing::bulk_counts(&st)[0];
            assert!(if text == 1 { groups >= 10 } else { groups >= 1 }, "{when}: {groups} groups");
            st.close().unwrap();
            let st = open(&a.0, opts.clone(), None);
            same(&format!("{when}, opened again"), &st, &plain);
            check(&format!("{when}, opened again"), &st);
        }
    }
}

/// A hard stop in the middle of groups, at several places: with the write log every accepted write comes back, also when
/// the replay makes groups itself; without it the store is at its last commit. The store goes on with pointers.
#[test]
fn a_hard_stop_in_the_middle_of_groups_with_pieces() {
    for durability in [Durability::Os, Durability::None] {
        let (dir, plain_dir) = (Dir::new("stop"), Dir::new("stop-control"));
        let opts = Options { durability, ..opts(true) };
        let st = open(&dir.0, opts.clone(), Some(BulkLimits { slow_ms: 60, ..groups_of(6_000) }));
        let plain = control(&plain_dir.0, &opts);
        for s in [&st, &plain] {
            s.write((0..4).flat_map(|t| steps(t, 6)).collect::<Vec<_>>()).unwrap();
            s.commit().unwrap();
        }
        for round in 0..3u64 {
            let write = |s: &Store| {
                for t in 0..4 {
                    s.write(vec![span(t, 10 + round, (t * 1000 + 10 + round) as i64, chat(t, 8 + round), message(t, 9 + round))]).unwrap();
                }
                s.write(steps(5 + round, 7)).unwrap();
                s.upsert(vec![span(round, 0, round as i64 * 1000, "end ".into(), String::new())]).unwrap(); // an owner
                s.delete_trace("t3").unwrap();
                s.write(steps(3, 4 + round)).unwrap();
            };
            write(&st);
            let at = Dir::new("stop-copy");
            copy(&dir.0, &at.0); // the writer thread has some of them, its workers too, and some wait in the queue
            let want = plain_dir.0.with_extension("want");
            if durability == Durability::None {
                let _ = std::fs::remove_dir_all(&want);
                copy(&plain_dir.0, &want);
            }
            write(&plain);
            plain.commit().unwrap();
            for groups in [Some(BulkLimits { slow_ms: 20, ..groups_of(6_000) }), None] {
                let when = format!("{durability:?}, round {round}, groups in the replay: {}", groups.is_some());
                let again = Dir::new("stop-again");
                copy(&at.0, &again.0);
                let back = open(&again.0, opts.clone(), groups);
                if durability == Durability::Os {
                    same(&when, &back, &plain);
                    assert!(groups.is_none() || testing::bulk_counts(&back)[0] > 3, "{when}: the replay makes groups too");
                } else {
                    let before = control(&want, &opts);
                    same(&when, &back, &before);
                }
                check(&when, &back);
                // It takes writes again, and they share with what is there.
                back.write(steps(9, 6)).unwrap();
                back.commit().unwrap();
                assert!(check(&when, &back)[2] > 10, "{when}");
                back.close().unwrap();
            }
            let _ = std::fs::remove_dir_all(&want);
            st.commit().unwrap();
            same(&format!("{durability:?}, round {round}, the store itself"), &st, &plain);
        }
    }
}

/// A chat that goes over the border of an hour inside one batch: a step is cut from the end of the step before it on
/// (D648), but the pieces of the new hour have identities of their own. So the first step of the hour owns all of its
/// text, and a later step, also in another batch, points to it.
#[test]
fn a_chat_over_the_border_of_an_hour_in_one_batch() {
    const HOUR: i64 = 3_600_000;
    let (a, b) = (Dir::new("hours"), Dir::new("hours-control"));
    let (st, plain) = (open(&a.0, opts(true), Some(groups_of(1))), control(&b.0, &opts(false)));
    let step = |k: u64| span(1, k, HOUR - 3 + k as i64, chat(1, k + 1), String::new()); // steps 0 to 2 in the first hour
    let mut pointers = Vec::new();
    for batch in [0..5, 5..6] {
        for s in [&st, &plain] {
            s.write(batch.clone().map(step).collect::<Vec<_>>()).unwrap();
            s.commit().unwrap();
        }
        pointers.push(check("a batch", &st)[2]);
    }
    same("two hours", &st, &plain);
    // Step 5 has the texts of step 4 but for the piece that its end made.
    let pieces = internals::Cutter::new(internals::TARGET).cut(&chat(1, 5)).pieces.len();
    assert!(pieces >= 5 && pointers[1] - pointers[0] >= pieces - 1, "{pointers:?} {pieces}");
}

/// A group that cannot be written (a disk error, a panic) fails the store; the next open has every accepted write from
/// the log, with its pointers.
#[test]
fn a_group_with_pieces_that_fails_loses_nothing() {
    for fail_group in [4, -4] {
        let (dir, plain_dir) = (Dir::new("fails"), Dir::new("fails-control"));
        let (st, plain) = (open(&dir.0, opts(true), Some(BulkLimits { fail_group, ..groups_of(6_000) })), control(&plain_dir.0, &opts(false)));
        let mut failed = false;
        for t in 0..200u64 {
            for v in steps(t, 6) {
                match st.write(vec![v.clone()]) {
                    Ok(_) => assert_eq!(plain.write(vec![v]).unwrap(), 1),
                    Err(e) => {
                        assert!(e.to_string().contains("writer failed earlier"), "{e}");
                        failed = true;
                    }
                }
            }
        }
        let e = st.commit().unwrap_err().to_string();
        assert!(e.contains("segment of a load"), "{e}");
        let _ = st.close();
        plain.commit().unwrap();
        let st = open(&dir.0, opts(true), None);
        same(&format!("fail_group {fail_group}, failed while it took writes: {failed}"), &st, &plain);
        assert!(check("after the failed group", &st)[2] > 10);
    }
}

/// A commit in a load with rebuilds: the groups before it are in the index when the rebuild deletes and writes, and the
/// groups after it start again. The timer and the limit of text commit by themselves in between.
#[test]
fn a_load_commits_by_itself_with_pointers_over_the_commit() {
    let (a, b) = (Dir::new("commits"), Dir::new("commits-control"));
    let st = open(&a.0, Options { commit_interval: Some(Duration::from_millis(20)), ..opts(true) }, Some(BulkLimits { commit_text: 200 << 10, max_wait_ms: 50, ..groups_of(10_000) }));
    let plain = control(&b.0, &opts(false));
    let mut v: Vec<Span> = (0..12).flat_map(|t| steps(t, 10)).collect();
    v.sort_by_key(|s| s.started_at % 1000); // the traces step by step, side by side
    for (i, part) in v.chunks(3).enumerate() {
        for s in [&st, &plain] {
            s.write(part.to_vec()).unwrap();
            if part[0].span_id == "s4" {
                s.upsert(vec![Span { input: "end ".into(), span_id: "s1".into(), started_at: part[0].started_at - 3, ..part[0].clone() }]).unwrap();
            }
        }
        std::thread::sleep(Duration::from_millis(3));
        // In the middle of the load: the store commits by itself, however slow the machine is.
        let start = std::time::Instant::now();
        while i == 20 && st.span_count() < 30 {
            assert!(start.elapsed() < Duration::from_secs(60), "the store commits nothing by itself");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    st.commit().unwrap();
    plain.commit().unwrap();
    same("after the load", &st, &plain);
    assert!(check("after the load", &st)[2] > 200 && testing::bulk_counts(&st)[0] > 10 && testing::rebuild_counts(&st)[1] > 0);
}

/// The facts of a load and its pieces share a part of the memory: a commit comes for the facts when the two together
/// fill it. So a load whose pieces need little of it commits as seldom as one with no pieces.
#[test]
fn the_facts_of_a_load_take_the_room_that_the_pieces_do_not_need() {
    let chats: Vec<Span> = (0..100).flat_map(|t| steps(t, 10)).collect();
    // The groups of the load, and the spans in a commit before its end.
    let load = |pieces_bytes: usize| {
        let dir = Dir::new("facts");
        let st = open(&dir.0, opts(true), Some(BulkLimits { commit_facts: 100 << 10, pieces_bytes, ..groups_of(200 << 10) }));
        for batch in chats.chunks(10) {
            st.write(batch.to_vec()).unwrap();
        }
        let _ = testing::read_back(&st); // asks the writer thread, so it has every batch now
        let early = st.span_count();
        st.commit().unwrap();
        let groups = testing::bulk_counts(&st)[0];
        assert!(check("after the load", &st)[2] > 200);
        st.close().unwrap();
        (groups, early)
    };
    let ((groups, own), all, held) = (load(0), load(1 << 30), load(1));
    assert!(own > 500, "{own} spans were in a commit before the end");
    assert_eq!(all, (groups, 0), "the pieces hold little of 1 GiB: one commit, at the end");
    assert_eq!(held, (groups, own), "the pieces hold all of it");
}

/// The words of the pieces are most of the work of a plan. In a load the writer thread only decides (which piece is new,
/// which one a pointer), and the words of the texts of a batch are made side by side. The plans, the groups and the
/// answers are those of a load that makes them one after the other (one worker), and of a store with no groups.
#[test]
fn the_words_of_a_load_are_made_side_by_side() {
    let chats: Vec<Vec<Span>> = (0..40).map(|t| steps(t, 12)).collect();
    // As agents send them: a step of each trace, then the next step.
    let writes: Vec<Vec<Span>> = (0..12).flat_map(|k| chats.iter().map(move |c| c[k].clone())).collect::<Vec<_>>().chunks(120).map(<[Span]>::to_vec).collect();
    let load = |limits: Option<BulkLimits>, replace: bool, pieces: bool| {
        let dir = Dir::new("words");
        let st = open(&dir.0, opts(pieces), limits);
        for batch in &writes {
            if replace { st.upsert(batch.clone()) } else { st.write(batch.clone()) }.unwrap();
        }
        st.commit().unwrap();
        check("the load", &st);
        let made = (testing::words_made(&st), testing::piece_counts(&st), testing::bulk_counts(&st)[0]);
        (made, st, dir)
    };
    let limits = groups_of(200 << 10);
    let ((side, pieces, groups), st, _dir) = load(Some(limits), false, true);
    let pointed = pieces[1]; // the texts with a pointer
    assert!(pointed > 400 && groups > 1, "{pointed} texts with a pointer, {groups} groups");
    assert_eq!((side[0], side[1] + side[2], side[3]), (0, pointed, 0), "no text on the writer thread before its turn: {side:?}");
    assert!(side[2] > 0, "a helper has made words: {side:?}");
    for (what, limits, replace) in [("one worker", Some(BulkLimits { workers: 1, ..limits }), false), ("no groups", None, false), ("a load of updates", Some(limits), true)] {
        let ((made, same_pieces, same_groups), other, _dir) = load(limits, replace, true);
        assert_eq!((&same_pieces[..15], &made[3]), (&pieces[..15], &0), "{what}");
        assert_eq!((made[..4].iter().sum::<u64>(), made[4] > 1), (pointed, limits.is_some()), "{what}: {made:?}");
        assert!(limits.is_none() || same_groups == groups, "{what}: {same_groups} groups, not {groups}");
        same(what, &other, &st);
        other.close().unwrap();
    }
    // With pieces off no document waits for the end of its batch: a worker can begin with it.
    let ((made, _, off), other, _dir) = load(Some(limits), false, false);
    assert!(made == [0, 0, 0, 0, 1] && off > 1, "{made:?}, {off} groups");
    other.close().unwrap();
    st.close().unwrap();
}

/// One write with more text than the room of the texts that wait for their words, and texts too large to wait at all: the
/// load finishes what waits in the middle of the write. No text loses its pointers, and the answers stay.
#[test]
fn a_write_larger_than_the_room_of_the_words_keeps_every_pointer() {
    // Chats up to 80 KB, step by step, then a few of up to 1 MB.
    let mut all: Vec<Span> = (0..20).flat_map(|t| (0..30).map(move |k| (t, k))).map(|(t, k)| span(t, k, t as i64 * 1000 + k as i64, chat(t, k + 1), String::new())).collect();
    all.sort_by_key(|s| s.started_at % 1000);
    all.extend((0..4).map(|k| span(90, k, 90_000 + k as i64, chat(90, 100 * (k + 1)), String::new())));
    let load = |limits: Option<BulkLimits>| {
        let dir = Dir::new("large-write");
        testing::WRITER_BYTES.set(40 << 20); // a small W, so a small write is large
        let st = open(&dir.0, opts(true), limits);
        testing::WRITER_BYTES.set(0);
        st.write(all.clone()).unwrap();
        st.commit().unwrap();
        check("a large write", &st);
        (testing::words_made(&st), testing::piece_counts(&st), st, dir)
    };
    let (_, one_by_one, plain, _plain_dir) = load(None);
    let (made, pieces, st, _dir) = load(Some(groups_of(1 << 20)));
    println!("{made:?} {pieces:?}");
    assert!(pieces[1] > 500 && pieces[..15] == one_by_one[..15], "{pieces:?}, and one by one {one_by_one:?}");
    assert!(made[0] > 0 && made[1] + made[2] > 500 && made[3] == 0, "texts too large to wait, and texts that waited: {made:?}");
    assert!(made[4] > 1 && made[4] < all.len() as u64 / 2, "the load finished what waited in the middle of the write: {made:?}");
    same("a large write", &st, &plain);
}

/// Four writes of more than 512 KiB of texts each.
fn large_writes() -> Vec<Vec<Span>> {
    (0..4).map(|w| (0..12).flat_map(|t| steps(w * 12 + t, 10)).collect()).collect()
}

/// In a load a thread next to the caller prepares the large writes, and with no log it cuts the texts while it makes the
/// record for the spool. The spool and the log hold the same spans, and the answers are those of a store with no pieces.
#[test]
fn a_thread_next_to_the_caller_prepares_the_large_writes_of_a_load() {
    let writes = large_writes();
    let plain_dir = Dir::new("aside-control");
    let plain = control(&plain_dir.0, &opts(false));
    for w in &writes {
        plain.write(w.clone()).unwrap();
    }
    plain.commit().unwrap();
    for (what, limits, durability, aside) in [("a load", Some(groups_of(200 << 10)), Durability::None, [3, 3]), ("a load with a log", Some(groups_of(200 << 10)), Durability::Os, [0, 3]), ("no load", None, Durability::Os, [0, 0])] {
        let dir = Dir::new("aside");
        let opts = Options { durability, ..opts(true) };
        let st = open(&dir.0, opts.clone(), limits);
        for w in &writes {
            st.write(w.clone()).unwrap();
            let _ = testing::read_back(&st); // asks the writer thread: the load goes on after the first write
        }
        assert_eq!(testing::cuts_aside(&st), aside, "{what}");
        st.commit().unwrap();
        check(what, &st);
        same(what, &st, &plain);
        st.close().unwrap();
    }
}

/// The calls that come after a write that is still prepared keep their order: the same spans again, a delete of one of its
/// traces, a small write, a write that is refused.
#[test]
fn the_calls_after_a_write_that_is_prepared_keep_their_order() {
    let writes = large_writes();
    for durability in [Durability::None, Durability::Os] {
        let what = format!("{durability:?}");
        let (dir, plain_dir) = (Dir::new("order"), Dir::new("order-control"));
        let opts = Options { durability, ..opts(true) };
        let (st, plain) = (open(&dir.0, opts.clone(), Some(groups_of(200 << 10))), control(&plain_dir.0, &opts));
        for s in [&st, &plain] {
            s.write(writes[0].clone()).unwrap();
            let _ = testing::read_back(s); // the load is on
            s.write(writes[1].clone()).unwrap();
            let again = |s: &Span| Span { output: format!("{} and the end", s.output), ..s.clone() };
            s.upsert(writes[1].iter().map(again)).unwrap();
            s.delete_trace("t13").unwrap();
            s.upsert(steps(13, 2)).unwrap();
            let mut bad = writes[2].clone();
            bad.last_mut().unwrap().kind.clear();
            assert!(matches!(s.write(bad), Err(Error::InvalidSpan(_))), "{what}");
            s.upsert(writes[3].clone()).unwrap();
            s.delete_trace("t40").unwrap();
            s.commit().unwrap();
            s.upsert(writes[1][..5].to_vec()).unwrap();
        }
        assert!(testing::cuts_aside(&st)[1] >= 3, "{what}: the three large writes, and a small one that was behind them");
        for s in [&st, &plain] {
            s.commit().unwrap();
        }
        check(&what, &st);
        same(&what, &st, &plain);
        st.close().unwrap();
        same(&what, &Store::open(&dir.0, opts).unwrap(), &plain);
    }
}

/// What repeats is known from the texts that were cut before. So a small write that comes behind a large one is cut after it,
/// also when the thread next to the caller has not begun with the large one: the same calls make the same pieces.
#[test]
fn a_small_write_behind_a_large_one_is_cut_after_it() {
    let texts = [1, 2].map(|t| chat(t, 120));
    assert!(texts.iter().all(|t| t.len() < 512 << 10 && 2 * t.len() > 512 << 10), "one is a small write, two are a large one");
    let load = |durability, slow: bool| {
        let dir = Dir::new("behind");
        let st = open(&dir.0, Options { durability, ..opts(true) }, Some(groups_of(200 << 10)));
        st.write(steps(1000, 3)).unwrap();
        let _ = testing::read_back(&st); // the load is on
        testing::FAIL_AHEAD.set(if slow { testing::SLOW_AHEAD } else { 0 });
        let step = |t: usize, k: u64| span(t as u64 + 1, k, (t as i64 + 1) * 1000 + k as i64, texts[t].clone(), String::new());
        st.write((0..2).flat_map(|t| [step(t, 0), step(t, 1)]).collect::<Vec<_>>()).unwrap();
        testing::FAIL_AHEAD.set(0);
        if !slow {
            let _ = testing::read_back(&st); // the thread has made it
        }
        (0..2).for_each(|t| assert!(st.write(vec![step(t, 2)]).is_ok()));
        st.commit().unwrap();
        check("a small write behind a large one", &st);
        testing::piece_counts(&st)
    };
    for durability in [Durability::None, Durability::Os] {
        let (first, behind) = (load(durability, false), load(durability, true));
        assert_eq!(behind[..15], first[..15], "{durability:?}");
        assert!(first[1] >= 2, "the later copies point to the first: {first:?}");
    }
}

/// Lets a thread that a test holds go on, also after a failed assert.
struct LetGo(Arc<testing::Hold>);

impl LetGo {
    fn wait(&self) {
        while !self.0.waiting.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.release.store(true, Ordering::Relaxed);
    }
}

/// Does the write return while another thread stands still? (True or false after 20 seconds, and it returns in the end.)
fn returns<'s, 'e: 's>(s: &'s std::thread::Scope<'s, 'e>, st: &'e Store, spans: Vec<Span>) -> bool {
    let (done, back) = std::sync::mpsc::channel();
    s.spawn(move || {
        st.write(spans).unwrap();
        let _ = done.send(());
    });
    back.recv_timeout(Duration::from_secs(20)).is_ok()
}

/// Calls that overlap have no order between them. So one of several callers makes its documents itself and waits for nobody,
/// also while the thread next to the callers has a write, or a caller of that thread stands still.
#[test]
fn a_caller_next_to_another_one_does_not_wait_for_its_write() {
    let writes = large_writes();
    let dir = Dir::new("overlap");
    let st = open(&dir.0, opts(true), Some(groups_of(200 << 10)));
    st.write(steps(1000, 3)).unwrap();
    let _ = testing::read_back(&st); // the load is on
    let hold = LetGo(Arc::default());
    std::thread::scope(|s| {
        let first = hold.0.clone();
        let (st, writes) = (&st, &writes);
        s.spawn(move || {
            testing::HOLD.set(Some((2, first))); // in its call, before the lock of the log
            st.write(writes[0].clone()).unwrap();
        });
        hold.wait();
        let (large, small) = (returns(s, st, writes[1].clone()), returns(s, st, steps(2000, 2)));
        drop(hold);
        assert!(large && small, "a large write and a small one next to a caller that stands still: {large} {small}");
    });
    st.commit().unwrap();
    assert_eq!(testing::cuts_aside(&st)[1], 1, "the first write alone went through the thread");
    check("several callers", &st);
    assert_eq!(st.span_count() as usize, 5 + writes[0].len() + writes[1].len());
}

/// The small queue of the thread next to the caller counts the writes that go through it, and no other work: scores that keep
/// the queue of the store over a quarter of `max_queued_bytes` do not keep a write of a load out.
#[test]
fn other_work_in_the_queue_does_not_keep_a_write_of_a_load_out() {
    let dir = Dir::new("window");
    let st = open(&dir.0, Options { max_queued_bytes: 16 << 20, ..opts(true) }, Some(groups_of(200 << 10)));
    st.write(steps(1000, 3)).unwrap();
    let _ = testing::read_back(&st); // the load is on
    let hold = LetGo(Arc::default());
    testing::hold_between_commits(&st, hold.0.clone());
    std::thread::scope(|s| {
        let st = &st;
        s.spawn(|| st.commit().unwrap());
        hold.wait(); // the writer thread takes nothing out of the queue
        for n in 0..8 {
            st.write_scores(vec![Score { comment: Some("word ".repeat(1 << 18)), ..Score::new("t1", format!("note{n}"), 1.0, n) }]).unwrap();
        }
        assert!(testing::pending_bytes(st)[0] > 8 << 20, "the scores wait");
        let got = returns(s, st, text_of_a_large_write(1));
        drop(hold);
        assert!(got, "the write waits for the scores");
    });
    st.commit().unwrap();
    assert_eq!((testing::cuts_aside(&st)[1], testing::pending_bytes(&st)[0]), (1, 0), "it went through the thread");
    check("scores next to a load", &st);
}

/// Four spans with a long text each: one large write.
fn text_of_a_large_write(n: u64) -> Vec<Span> {
    (0..4).map(|t| span(t, n, n as i64, chat(t, 130), String::new())).collect()
}

/// The queue of a load has room for what the cuts of a write will hold BEFORE the write is let in, so it never passes
/// `max_queued_bytes`; and with the thread next to the caller at most three writes of one size are in it.
#[test]
fn the_queue_of_a_load_has_room_for_the_cuts_and_holds_three_writes() {
    let text = text_of_a_large_write;
    let base: usize = text(0).iter().map(|s| s.input.len() + 4096).sum();
    // The texts of two writes fill the first queue: with their cuts they do not fit. The second has room for many.
    for (most, waiting) in [(2 * base, 1), (11 * base, 3)] {
        let dir = Dir::new("queue");
        let st = open(&dir.0, Options { max_queued_bytes: most, ..opts(true) }, Some(groups_of(200 << 10)));
        st.write(steps(1000, 3)).unwrap();
        let _ = testing::read_back(&st); // the load is on
        testing::FAIL_AHEAD.set(testing::SLOW_AHEAD); // half a second before each write
        let mut held = Vec::new();
        for n in 0..5 {
            st.write(text(n)).unwrap();
            held.push(testing::pending_bytes(&st)[0] as usize);
        }
        testing::FAIL_AHEAD.set(0);
        st.commit().unwrap();
        let highest = *held.iter().max().unwrap();
        assert!(highest > waiting * base && highest < waiting * base * 3 / 2 && highest <= most, "{waiting} writes of {base} bytes and their cuts, under {most}: {held:?}");
        assert_eq!(testing::pending_bytes(&st)[0], 0, "all of it goes back");
        check("a small queue", &st);
    }
}

/// The rebuild of a dirty hour writes its pending spans in the order of the queue, and knows which came before the mark. A
/// load with no log has two files in its spool, so that is not the order of the places.
#[test]
fn a_rebuild_keeps_the_order_of_the_writes_of_a_load_with_two_spool_files() {
    let dir = Dir::new("two-files");
    let st = open(&dir.0, Options { durability: Durability::None, ..opts(true) }, Some(groups_of(200 << 10)));
    let write = |ids: std::ops::Range<u64>, messages: u64| {
        st.write(ids.map(|k| span(1, k, k as i64, chat(1, messages), String::new())).collect::<Vec<_>>()).unwrap();
        let _ = testing::read_back(&st); // the thread next to the caller, if it has the write, has made it
    };
    write(0..1, 2);
    write(1..13, 30); // the large one
    write(13..14, 2);
    assert_eq!(testing::cuts_aside(&st), [1, 1], "the large write alone went through the thread");
    testing::dirty(&st, 1);
    write(14..15, 2); // marks the hour
    testing::dirty(&st, 0);
    write(15..16, 2);
    st.commit().unwrap();
    let n = testing::rebuild_counts(&st);
    assert_eq!((n[1], n[3], n[4]), (1, 16, 14), "one hour, its 16 spans, 14 of them before the mark: {n:?}");
    let order: Vec<String> = testing::documents(&st).unwrap().into_iter().map(|d| d.span_id).collect();
    assert_eq!(order, (0..16).map(|k| format!("s{k}")).collect::<Vec<_>>());
}

/// With no log a rebuild of a dirty hour reads its pending spans from the spool, where their texts are as they are (D759).
/// Texts of every kind, in small writes and in large ones (the thread next to the caller): every span comes back as it was
/// (`testing::READ_BACK` compares each field), and the answers are those of a store with no pieces. One changed byte of a
/// text in either of the two files is damage, and the commit says so.
#[test]
fn a_rebuild_reads_its_spans_from_the_spool() {
    let odd = ["", "\"", "\\", "]}}", "\0\u{1}\u{1f}\u{7f}", "日本語 ไทย \u{200b}é", "\\u0041 \\n", "\n\r\t"];
    let write = |st: &Store, ids: std::ops::Range<u64>| {
        let spans = ids.map(|k| {
            let long = format!("{}{}{}", odd[k as usize % 8], chat(1, if k % 5 == 0 { 0 } else { 30 }), odd[(k / 8) as usize % 8]);
            let texts = if k % 3 == 0 { [String::new(), long] } else { [long, odd[(k / 3) as usize % 8].to_string()] };
            let mut s = span(1, k, k as i64, texts[0].clone(), texts[1].clone());
            s.attributes = (k % 2 == 0).then(|| serde_json::json!({"input": "not the input", "output": [1.5, {"input": odd[k as usize % 8]}]}));
            s.error = (k % 7 == 0).then(|| odd[k as usize % 8].to_string());
            s
        });
        st.write(spans.collect::<Vec<_>>()).unwrap();
        let _ = testing::read_back(st);
    };
    // `rebuild`: the write of span 42 marks the hour, and the commit builds it again. (The control keeps no references.)
    let fill = |st: &Store, rebuild: bool| {
        write(st, 0..1);
        // Two large ones, one behind the other in their file. The last text of each is short: it must not stay in a buffer.
        write(st, 1..20);
        write(st, 20..39);
        write(st, 39..42);
        testing::dirty(st, rebuild as u64);
        write(st, 42..43);
        testing::dirty(st, 0);
        write(st, 43..44);
    };
    let opts = Options { durability: Durability::None, ..opts(true) };
    let load = |dir: &Dir| {
        testing::READ_BACK.set(true);
        let st = open(&dir.0, opts.clone(), Some(groups_of(200 << 10)));
        testing::READ_BACK.set(false);
        fill(&st, true);
        assert_eq!(testing::cuts_aside(&st), [2, 2], "the two large writes alone went through the thread");
        st
    };
    let (dir, plain_dir) = (Dir::new("spool-texts"), Dir::new("spool-texts-control"));
    let (st, plain) = (load(&dir), control(&plain_dir.0, &opts));
    fill(&plain, false);
    for s in [&st, &plain] {
        s.commit().unwrap();
    }
    let n = testing::rebuild_counts(&st);
    assert_eq!((n[1], n[3]), (1, 44), "one hour, its 44 spans: {n:?}");
    check("a rebuild from the spool", &st);
    same("a rebuild from the spool", &st, &plain);
    for which in 0..2 {
        let dir = Dir::new("spool-byte");
        let st = load(&dir);
        let mut files: Vec<PathBuf> = std::fs::read_dir(testing::live(&dir.0).join("spool")).unwrap().map(|f| f.unwrap().path()).collect();
        files.retain(|f| f.metadata().unwrap().len() > 0);
        assert_eq!(files.len(), 2);
        let mut bytes = std::fs::read(&files[which]).unwrap();
        let word = b"t1m0w1 ";
        let at = bytes.windows(word.len()).position(|w| w == word).expect("a text is in the file as it is");
        bytes[at] = b'T';
        std::fs::write(&files[which], bytes).unwrap();
        let e = st.commit().unwrap_err().to_string();
        assert!(e.contains("read back from the spool is damaged") && e.contains("checksum"), "{e}");
        drop(st);
        assert_eq!(Store::open(&dir.0, opts.clone()).unwrap().span_count(), 0);
    }
}

/// Several callers at once: some writes go to the thread next to the callers, the others are prepared by their own caller,
/// and the load commits in between.
#[test]
fn several_callers_of_a_load_write_what_one_does() {
    let writes: Vec<Vec<Span>> = (0..12).map(|w| (0..12).flat_map(|t| steps(w * 12 + t, 10)).collect()).collect();
    for durability in [Durability::None, Durability::Os] {
        let what = format!("{durability:?}");
        let (dir, plain_dir) = (Dir::new("callers"), Dir::new("callers-control"));
        let opts = Options { durability, ..opts(true) };
        let limits = BulkLimits { commit_text: 3 << 20, ..groups_of(200 << 10) };
        let (st, plain) = (open(&dir.0, opts.clone(), Some(limits)), control(&plain_dir.0, &opts));
        for w in &writes {
            plain.write(w.clone()).unwrap();
        }
        st.write(steps(5000, 1)).unwrap();
        plain.write(steps(5000, 1)).unwrap();
        let _ = testing::read_back(&st); // the load is on
        std::thread::scope(|s| {
            for mine in writes.chunks(4) {
                s.spawn(|| mine.iter().for_each(|w| assert!(st.write(w.clone()).is_ok())));
            }
        });
        for s in [&st, &plain] {
            s.commit().unwrap();
        }
        check(&what, &st);
        same(&what, &st, &plain);
        let spool = testing::live(&dir.0).join("spool");
        assert!(durability != Durability::None || std::fs::read_dir(spool).unwrap().all(|f| f.unwrap().metadata().unwrap().len() == 0), "a file of the spool stayed");
        st.close().unwrap();
    }
}

/// A write that fails after its call returned fails the store: the commit says so, and no later write is taken. With a log
/// the next open has every write, also the one that failed. With none it has what the last good commit has. A call that
/// gives the error can have its record in the log already, when the store fails in that moment: then the write is there
/// too, whole.
#[test]
fn a_write_that_fails_next_to_the_caller_fails_the_commit() {
    let writes = large_writes();
    for (durability, fail) in [(Durability::None, 2), (Durability::Os, 2), (Durability::None, testing::CUT_AHEAD), (Durability::None, testing::PANIC_AHEAD), (Durability::Os, testing::PANIC_AHEAD)] {
        let what = format!("{durability:?} {fail}");
        let (dir, plain_dir) = (Dir::new("fails"), Dir::new("fails-control"));
        let opts = Options { durability, ..opts(true) };
        let (st, plain) = (open(&dir.0, opts.clone(), Some(groups_of(200 << 10))), control(&plain_dir.0, &opts));
        for s in [&st, &plain] {
            s.write(writes[0].clone()).unwrap();
            s.commit().unwrap();
            s.write(steps(1000, 3)).unwrap();
            let _ = testing::read_back(s); // the load is on
        }
        testing::FAIL_AHEAD.set(fail);
        st.write(writes[1].clone()).unwrap();
        testing::FAIL_AHEAD.set(0);
        let accepted = st.write(writes[2].clone()).is_ok();
        let e = st.commit().unwrap_err().to_string();
        assert!(e.contains("AHEAD") || e.contains("panicked") || e.contains("has stopped"), "{what}: {e}");
        assert!(st.write(steps(2000, 2)).is_err() && matches!(st.health(), Health::Failed(_)), "{what}");
        drop(st);
        let st = Store::open(&dir.0, opts.clone()).unwrap();
        if durability == Durability::None {
            assert_eq!(st.span_count(), writes[0].len() as u64, "{what}");
        } else {
            plain.write(writes[1].clone()).unwrap();
            plain.commit().unwrap();
            let there = st.span_count() > plain.span_count();
            assert!(there || !accepted, "{what}: an accepted write is lost");
            if there {
                plain.write(writes[2].clone()).unwrap();
                plain.commit().unwrap();
            }
            same(&what, &st, &plain);
        }
    }
}

/// A hard stop while accepted writes are still in the hands of the thread next to the caller, with a torn record in the
/// spool. With a log the next open has every write whose call returned, in order. With none it has the last commit, and
/// nothing of the spool.
#[test]
fn a_hard_stop_with_writes_in_the_thread_next_to_the_caller() {
    let writes = large_writes();
    for durability in [Durability::Os, Durability::None] {
        let what = format!("{durability:?}");
        let (dir, plain_dir, at) = (Dir::new("stop-ahead"), Dir::new("stop-ahead-control"), Dir::new("stop-ahead-copy"));
        let opts = Options { durability, ..opts(true) };
        let (st, plain) = (open(&dir.0, opts.clone(), Some(groups_of(200 << 10))), control(&plain_dir.0, &opts));
        for s in [&st, &plain] {
            s.write(writes[0].clone()).unwrap();
            s.commit().unwrap();
        }
        let after = |s: &Store| {
            s.write(steps(1000, 3)).unwrap();
            let _ = testing::read_back(s); // the load is on
            s.write(writes[1].clone()).unwrap();
            s.write(writes[2].clone()).unwrap();
            s.delete_trace("t13").unwrap();
            s.upsert(writes[3].clone()).unwrap();
        };
        testing::FAIL_AHEAD.set(testing::SLOW_AHEAD);
        after(&st);
        testing::FAIL_AHEAD.set(0);
        copy(&dir.0, &at.0);
        assert!(testing::cuts_aside(&st)[1] < 3, "{what}: the thread had made every write before the copy ended");
        if durability == Durability::None {
            let mut files: Vec<PathBuf> = std::fs::read_dir(testing::live(&at.0).join("spool")).unwrap().map(|f| f.unwrap().path()).collect();
            files.sort();
            use std::io::Write;
            std::fs::OpenOptions::new().append(true).open(files.last().unwrap()).unwrap().write_all(&[7; 1000]).unwrap();
        } else {
            after(&plain);
            plain.commit().unwrap();
        }
        let back = Store::open(&at.0, opts.clone()).unwrap();
        check(&what, &back);
        same(&what, &back, &plain);
        // It goes on.
        for s in [&back, &plain] {
            s.upsert(writes[2].clone()).unwrap();
            s.commit().unwrap();
        }
        check(&what, &back);
        same(&what, &back, &plain);
    }
}

/// The groups start and end a load of a store with pieces at the same writes as in a store with none, and each group ends
/// where one without pieces ends: the text that the caller sends decides, not the text that is left after the plan. (A
/// commit counts the text as it was sent too. With large groups of little text it had three of them, and waited for the last.)
#[test]
fn a_load_with_pieces_starts_and_ends_its_groups_where_a_load_without_them_does() {
    let mut loads = [(0, 0); 2];
    for pieces in [true, false] {
        let dir = Dir::new("start");
        let st = open(&dir.0, opts(pieces), Some(BulkLimits { start_bytes: 400 << 10, ..groups_of(10_000) }));
        // 100 spans with one chat each: with pieces nearly all of the text is pointers.
        let mut n = 0;
        while testing::bulk_counts(&st)[4] == 0 {
            st.write(vec![span(1, n, n as i64, chat(1, 6), String::new())]).unwrap();
            let _ = testing::read_back(&st); // the writer thread has the batch
            n += 1;
            assert!(n < 1000, "no load");
        }
        for k in n..n + 60 {
            st.write(vec![span(1, k, k as i64, chat(1, 6), String::new())]).unwrap();
        }
        st.commit().unwrap();
        loads[pieces as usize] = (n, testing::bulk_counts(&st)[0]);
        st.close().unwrap();
    }
    assert_eq!(loads[0], loads[1], "the writes until the load starts, and its groups");
    assert!(loads[0].1 > 5, "{loads:?}");
}

/// With the limits of the product: 64 MB of chats with no commit in between turn the groups on in a store with pieces
/// too (with 4 CPUs or more and the memory for them), and the account W is a part of the memory.
#[test]
fn a_load_with_pieces_and_the_limits_of_the_product() {
    let cpus = std::thread::available_parallelism().unwrap().get();
    // 1,225 MB are enough with pieces and without: W and the memory of `seen.rs` come off the part of the facts.
    for (pieces, memory, on) in [(true, 2 << 30, true), (true, 1230 << 20, true), (true, 1200 << 20, false), (false, 1230 << 20, true), (true, 0, false)] {
        let dir = Dir::new("product");
        let st = Store::open(&dir.0, Options { load_memory_bytes: Some(memory), durability: Durability::None, ..opts(pieces) }).unwrap();
        for t in 0..110 {
            st.write((0..10).map(|k| span(t, k, (t * 1000 + k) as i64, chat(t, 20 + k), String::new())).collect::<Vec<_>>()).unwrap();
        }
        st.commit().unwrap();
        let counts = testing::bulk_counts(&st);
        assert_eq!((st.span_count(), counts[4]), (1100, (on && cpus >= 4) as u64), "pieces {pieces}, {memory} bytes: {counts:?}");
        st.close().unwrap();
    }
}

/// A copy of the write log in a folder, one file for each call. It is slow, so documents are in groups, and their pieces
/// in the tables, long before the sink has their record.
struct SlowCopy(Dir);

impl LogSink for SlowCopy {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(SinkHolds::Nothing)
    }
    fn keep(&self, first: u64, _last: u64, records: &LogRecords<'_>) -> std::io::Result<()> {
        std::thread::sleep(Duration::from_millis(4));
        std::fs::write(self.0.0.join(format!("{first:020}.log")), records.blocks().collect::<Vec<_>>().concat())
    }
}

/// With a log sink: when a write has returned, the first backup and the copy of the log give a store with it, pieces and
/// all, however many groups are on their way in the store itself.
#[test]
fn the_copy_of_the_log_has_the_writes_of_a_load_with_pieces() {
    let (a, b, backup) = (Dir::new("sink"), Dir::new("sink-control"), Dir::new("sink-backup"));
    let sink = std::sync::Arc::new(SlowCopy(Dir::new("sink-copy")));
    let opts = opts(true);
    Store::open(&a.0, opts.clone()).unwrap().close().unwrap();
    copy(&a.0, &backup.0);
    let st = open(&a.0, Options { log_sink: Some(sink.clone()), ..opts.clone() }, Some(BulkLimits { slow_ms: 30, ..groups_of(6_000) }));
    let plain = control(&b.0, &opts);
    for round in 0..3u64 {
        std::thread::scope(|s| {
            for t in 0..4 {
                let (st, plain) = (&st, &plain);
                s.spawn(move || {
                    for v in steps(t + 10 * round, 8) {
                        st.write(vec![v.clone()]).unwrap();
                        plain.write(vec![v]).unwrap();
                    }
                });
            }
        });
        for s in [&st, &plain] {
            s.upsert(vec![span(10 * round, 1, 10_000 * round as i64 + 1, "end ".into(), String::new())]).unwrap();
        }
        plain.commit().unwrap();
        // The machine is gone now, with everything that the store did after the first backup.
        let when = format!("round {round}");
        let back = Dir::new("sink-back");
        copy(&backup.0, &back.0);
        let wal = testing::live(&back.0).join("wal");
        std::fs::read_dir(&wal).unwrap().flatten().for_each(|e| std::fs::remove_file(e.path()).unwrap());
        for e in std::fs::read_dir(&sink.0.0).unwrap().flatten() {
            std::fs::copy(e.path(), wal.join(e.file_name())).unwrap();
        }
        let back = open(&back.0, Options { strict_log: true, ..opts.clone() }, Some(groups_of(6_000)));
        same(&when, &back, &plain);
        assert!(check(&when, &back)[2] > 60 && testing::bulk_counts(&back)[0] > 10, "{when}");
    }
    assert!(testing::bulk_counts(&st)[0] > 30);
    st.commit().unwrap();
    same("the store itself", &st, &plain);
}
