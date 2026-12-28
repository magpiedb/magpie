//! The tight pack, gate 7: the memory account of the packs under an allocator that counts (ANU-157;
//! docs/pack-design.md 8.6; docs/agent-pack-lists.md). Only in a build with the test format:
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_lists_memory -- --nocapture`
//!
//! The recorder (`gate6_support`) gives every block the phase of the thread that made it. The readers of packs and
//! the searches of packs work in the phase `Packs`. So the test sees the bytes that this code really holds, block
//! by block, next to the bytes that the account says it reserved.
//!
//! What must hold: the bytes in use of the phase are never over the limit of the account; the account itself is
//! never over its limit; nothing is forced; and at no allocation the bytes in use are more than `SLACK` over the
//! bytes that are reserved at that moment (reserve first, then use).
//!
//! Not seen by the recorder: the context of zstd (C code), about 100 KB for each thread that unpacks.
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

mod gate6_support;

include!("pack_lists_support/base.rs");

use gate6_support::{mark, seen, Recorder};
use magpiedb::piece_memory::Phase;

#[global_allocator]
static A: Recorder = Recorder;

const PACKS: usize = Phase::Packs as usize;
/// Bytes in use over the bytes reserved, at the worst moment: small things that are made before their lease (the
/// end of a file for its footer, the list of the packs of a call).
const SLACK: isize = 64 << 10;

fn word(w: &str) -> Filter {
    Filter { text: Some(Text::Words(w.into())), ..Default::default() }
}
fn phrase(w: &str) -> Filter {
    Filter { text: Some(Text::Phrase(w.into())), ..Default::default() }
}

/// Packs one after the other in time, with rows that share a long start, dead rows and live rows next to them.
fn store(tag: &str, packs: usize) -> Pair {
    let mut p = Pair::new(tag, true);
    let mut rng = Rng(11);
    for k in 0..packs {
        let trace = format!("t{k:03}");
        let at = k as i64 * 10_000;
        let mut history = format!("common shared filler{k} words; {}", words(&mut rng, 40, 80));
        let spans: Vec<Span> = (0..6)
            .map(|i| {
                let mut s = Span::new(&trace, format!("{trace}-s{i}"), if i % 2 == 0 { "tool_call" } else { "model_generation" }, at + i * 100);
                history.push_str(&format!(" step {i}: the needle of pack {k}. {}", words(&mut rng, 10, 30)));
                s.input = history.clone();
                s.output = format!("answer {i} {}", words(&mut rng, 3, 10));
                s
            })
            .collect();
        p.write(spans, false);
        p.publish(&[trace.clone()]);
        if k % 7 == 0 {
            // A dead row and a live row next to the pack.
            let mut s = Span::new(&trace, format!("{trace}-s0"), "tool_call", at);
            s.input = "common words of a replaced span".into();
            p.write(vec![s], true);
        }
    }
    p.commit();
    p
}

/// One round of every kind of call, against the control.
fn calls(p: &Pair, round: usize) {
    let filters = [
        word("common"),
        phrase("the needle of pack"),
        phrase(&format!("needle of pack {}", round % 50)),
        Filter { text: Some(Text::Contains("eedle of pa".into())), ..Default::default() },
        Filter { text: Some(Text::Words("shared".into())), kind: Some("tool_call".into()), from: Some(100_000), to: Some(300_150), ..Default::default() },
        Filter { not: Some(Box::new(phrase("answer 3"))), text: Some(Text::Words("common".into())), ..Default::default() },
    ];
    for fl in &filters {
        assert_eq!(said(p.packed().count(fl)), said(p.control().count(fl)), "{fl:?}");
        for (sort, limit) in [(Sort::Newest, 10), (Sort::Oldest, 3)] {
            let q = SearchQuery { filter: fl.clone(), sort, limit, ..Default::default() };
            assert_eq!(said(p.packed().search_query(&q)), said(p.control().search_query(&q)), "{fl:?}");
        }
        let tq: TraceQuery = serde_json::from_value(json!({"anySpan": [serde_json::to_value(fl).unwrap()], "limit": 5})).unwrap();
        assert_eq!(said(p.packed().find_traces(&tq)), said(p.control().find_traces(&tq)), "{fl:?}");
    }
    let trace = format!("t{:03}", (round * 13) % 60);
    assert_eq!(said(p.packed().get_trace(&trace)), said(p.control().get_trace(&trace)));
}

/// The one test of this file: the counters of the recorder are of the process.
#[test]
fn the_memory_of_the_packs_is_never_over_its_limit() {
    let p = store("memory", 60);
    assert_eq!(testing::pack_rule(p.packed()).unwrap().packs, 60);
    let (_, _, bound) = {
        p.packed().count(&word("common")).unwrap();
        testing::pack_loaded(p.packed()).unwrap()
    };
    // Three accounts: the start values; room for about five packs; room for one pack in the lane and nearly none
    // next to it.
    let small = (5 * bound + (6 << 20), 3 << 20);
    for (name, (limit, floor)) in [("the start values", (testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR)), ("room for five packs", small), ("room in the lane only", ((3 << 20) + (64 << 10), 3 << 20))] {
        let was = testing::set_pack_memory(limit, floor);
        for threads in [1usize, 4] {
            testing::pack_search_order(threads, 0);
            let start = mark();
            std::thread::scope(|s| {
                for t in 0..4 {
                    let p = &p;
                    s.spawn(move || {
                        for round in 0..6 {
                            calls(p, t * 6 + round);
                        }
                    });
                }
            });
            let (got, state) = (seen(), testing::pack_memory());
            println!(
                "pack_lists_memory: {name}, {threads} threads for a search, 4 callers: limit {limit}, floor {floor}; the account held at most {}; blocks of the phase: at most {} bytes in use ({} before), {} allocations, the largest {}; in use over reserved at the worst moment: {}; {}",
                state.high,
                got.ph_peak[PACKS],
                start.ph_live[PACKS],
                got.allocs[PACKS],
                got.biggest[PACKS],
                got.over[PACKS],
                testing::PACK_MEMORY_NAMES.iter().zip(state.counts).map(|(n, c)| format!("{n}: {c}")).collect::<Vec<_>>().join("; ")
            );
            assert!(state.high <= limit, "{name}: the account held {} bytes, over its limit of {limit}", state.high);
            assert_eq!(state.counts[5], 0, "{name}: a reservation over the limit");
            assert!(got.ph_peak[PACKS] <= limit as isize, "{name}: the blocks of the packs had {} bytes in use, over the limit of {limit}", got.ph_peak[PACKS]);
            assert!(got.over[PACKS] <= SLACK, "{name}: {} bytes in use over the bytes that were reserved", got.over[PACKS]);
            assert!(got.allocs[PACKS] > 1000, "{name}: the recorder saw no work of the packs");
            if limit - floor < bound {
                // No open of a pack fits the wide part: every reader was made in the lane, for one caller, and none
                // of them stays in memory when the lane is free again.
                let loaded = testing::pack_loaded(p.packed()).unwrap().0;
                assert_eq!(loaded, 0, "{name}: {loaded} readers that were paid from the floor are kept");
                assert!(state.counts[7] > 0 && state.counts[6] == state.counts[7], "{name}: {:?}", state.counts);
            }
        }
        testing::set_pack_memory(was.0, was.1);
    }
    testing::pack_search_order(0, 0);
    many_rows();
    // With the store closed nothing of the packs is in use, and the account holds nothing.
    drop(p);
    testing::set_pack_memory(testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR);
    assert_eq!(testing::pack_memory().held, 0, "the account holds bytes of a closed store");
    assert!(seen().ph_live[PACKS] <= SLACK, "{} bytes of the packs are in use after the store closed", seen().ph_live[PACKS]);
}

/// Packs of 6,000 rows: the sets of rows are large here, and so are the lists that a count keeps of each pack
/// between its two rounds. They must be reserved too.
fn many_rows() {
    let dir = Dir::new("memory-rows");
    let st = Store::open(dir.0.join("s"), Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    let (packs, runs, steps) = (12usize, 150usize, 40usize);
    for k in 0..packs {
        let mut traces = Vec::new();
        for r in 0..runs {
            let trace = format!("p{k:02}r{r:03}");
            let spans: Vec<Span> = (0..steps)
                .map(|i| {
                    let mut s = Span::new(&trace, format!("s{i:02}"), "tool_call", (k * runs + r) as i64 * 1_000 + i as i64);
                    s.input = format!("alpha beta gamma delta epsilon zeta eta theta iota kappa {}", i % 7);
                    s
                })
                .collect();
            st.write(spans).unwrap();
            traces.push(trace);
        }
        st.commit().unwrap();
        testing::publish_packs(&st, &traces, None).unwrap();
    }
    assert_eq!(testing::pack_rule(&st).unwrap().packs, packs as u64);
    // Six phrases of ten words under an `or`: the lists are sure of no row, and each branch keeps two sets. So a
    // count keeps 14 sets of each pack between its rounds: more bytes than `SLACK` for the 12 packs of one call.
    let ten = |last: usize| Filter { text: Some(Text::Phrase(format!("alpha beta gamma delta epsilon zeta eta theta iota kappa {last}"))), ..Default::default() };
    let fl = Filter { or: Some((1..7).map(ten).collect()), ..Default::default() };
    let want = (packs * runs * (0..steps).filter(|i| i % 7 != 0).count()) as u64;
    assert!(packs * 14 * (runs * steps / 8) > SLACK as usize + (32 << 10));
    assert_eq!(st.count(&fl).unwrap(), want);
    let was = testing::set_pack_memory(testing::PACK_MEMORY_LIMIT, testing::PACK_MEMORY_FLOOR);
    // One caller alone first: the unused room of another call cannot hide bytes that this one did not reserve.
    for callers in [1, 4] {
        mark();
        std::thread::scope(|s| {
            for _ in 0..callers {
                s.spawn(|| {
                    for _ in 0..3 {
                        assert_eq!(st.count(&fl).unwrap(), want);
                    }
                });
            }
        });
        let (got, state) = (seen(), testing::pack_memory());
        println!(
            "pack_lists_memory: {packs} packs of {} rows, {callers} callers: the account held at most {}; at most {} bytes in use; in use over reserved at the worst moment: {}",
            runs * steps,
            state.high,
            got.ph_peak[PACKS],
            got.over[PACKS]
        );
        assert!(got.over[PACKS] <= SLACK, "{callers} callers: {} bytes in use over the bytes that were reserved", got.over[PACKS]);
        assert!(state.high <= state.limit && state.counts[5] == 0, "{state:?}");
    }
    drop(st);
    testing::set_pack_memory(was.0, was.1);
}
