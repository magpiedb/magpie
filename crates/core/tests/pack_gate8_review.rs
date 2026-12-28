//! The review of gate 8 of the tight pack (review/pack-gate8.md): random schedules of deletes, replaces, drops,
//! purges, rounds of packs made again and opens, against a control with no packs; and made moments that no test of
//! the gate makes.
//!
//! `cargo test --release -p magpiedb --features test-next-format --test pack_gate8_review -- --nocapture`
//! `GATE8_SEEDS=a..b`: the seeds of the random schedules (default 0..40).
#![cfg(feature = "test-next-format")]
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

use magpiedb::internals::pack::write::{Shape, SHAPE};
use magpiedb::testing::{self, PackOutcome, PackPlan, PackWhich};
use magpiedb::*;

include!("pack_job_support/common.rs");
include!("pack_purge_support/scan.rs");

fn plan() -> PackPlan {
    PackPlan { quiet: Duration::ZERO, min_new: 0, shape: small_shape(), ..PackPlan::before(i64::MAX) }
}

fn plan_of(traces: &[String]) -> PackPlan {
    PackPlan { traces: Some(traces.to_vec()), ..plan() }
}

fn pack_folder(p: &Pair) -> PathBuf {
    magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs")
}

fn pack_files(p: &Pair) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(pack_folder(p)).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
    names.sort();
    names
}

fn only_named_files(when: &str, p: &Pair) {
    let mut named: Vec<String> = testing::packs(p.packed()).into_iter().map(|n| n.2).collect();
    named.sort();
    assert_eq!(pack_files(p), named, "{when}: the files of packs/ and the packs of the commit");
}

fn seeds() -> std::ops::Range<u64> {
    match std::env::var("GATE8_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("GATE8_SEEDS=a..b");
            a.parse().unwrap()..b.parse().unwrap()
        }
        Err(_) => 0..40,
    }
}

// ---- planted words, many of them ----

/// A made-up word of 22 letters, each once (as `PLANTED`): the look searches its middle 16.
fn new_word(rng: &mut Rng) -> String {
    let mut letters: Vec<u8> = (b'a'..=b'z').collect();
    for i in (1..letters.len()).rev() {
        letters.swap(i, rng.below(i + 1));
    }
    String::from_utf8(letters[..22].to_vec()).unwrap()
}

fn is_planted(w: &str) -> bool {
    w.len() == 22 && w.bytes().all(|b| b.is_ascii_lowercase()) && w.bytes().collect::<HashSet<_>>().len() == 22
}

/// The planted words of the live spans of the model.
fn live_words(m: &Model) -> HashSet<String> {
    let mut out = HashSet::new();
    for s in m.spans.values().flatten() {
        let facts = format!("{} {}", s.error.clone().unwrap_or_default(), s.attributes.as_ref().map_or(String::new(), |a| a.to_string()));
        for text in [&s.input, &s.output, &facts] {
            out.extend(text.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| is_planted(w)).map(String::from));
        }
    }
    out
}

/// The look of `scan.rs` for many words at once: the same parts of the same files, one pass with a table.
fn found_many(root: &std::path::Path, words: &[String]) -> (BTreeSet<String>, Looked) {
    use magpiedb::internals::pack::{format, read::Pack};
    let mut table: HashMap<[u8; 8], Vec<(&str, Vec<u8>)>> = HashMap::new();
    for w in words {
        let n = needle(w);
        table.entry(n[..8].try_into().unwrap()).or_default().push((w, n));
    }
    let (mut out, mut looked) = (BTreeSet::new(), Looked::default());
    let mut see = |how: &str, file: &str, bytes: &[u8]| {
        let low: Vec<u8> = bytes.to_ascii_lowercase();
        // The letters of a needle: a stretch of 16 letters or more.
        let mut from = 0;
        while from < low.len() {
            if !low[from].is_ascii_lowercase() {
                from += 1;
                continue;
            }
            let to = low[from..].iter().position(|b| !b.is_ascii_lowercase()).map_or(low.len(), |n| from + n);
            if to - from >= 16 {
                for at in from..=to - 16 {
                    let key: [u8; 8] = low[at..at + 8].try_into().unwrap();
                    for (w, n) in table.get(&key).into_iter().flatten() {
                        if low[at..].starts_with(n) {
                            out.insert(format!("{how}: {file}: {w}"));
                        }
                    }
                }
            }
            from = to;
        }
    };
    for (name, bytes) in every_file(root) {
        looked.files += 1;
        see("the bytes", &name, &bytes);
        for at in 0..bytes.len().saturating_sub(3) {
            if bytes[at..at + 4] != format::ZSTD {
                continue;
            }
            let mut plain = Vec::new();
            if let Ok(d) = zstd::stream::read::Decoder::with_buffer(&bytes[at..]) {
                let _ = std::io::Read::read_to_end(&mut std::io::Read::take(&mut d.single_frame(), 256 << 20), &mut plain);
            }
            if !plain.is_empty() {
                looked.zstd_frames += 1;
                see("a packed block", &name, &plain);
            }
        }
        if !bytes.ends_with(format::MAGIC) {
            continue;
        }
        let Ok(foot) = format::Footer::read(bytes.len() as u64, |at, n| Ok(bytes[at as usize..at as usize + n].to_vec())) else { continue };
        let pack = Pack::open(Box::new(bytes.clone()), foot.id, foot.generation).unwrap_or_else(|e| panic!("{name}: {e}"));
        looked.packs += 1;
        see("the start text of a pack", &name, pack.start());
        for frame in 0..pack.frames().len() {
            let texts = pack.frame(frame).unwrap_or_else(|e| panic!("{name}: frame {frame}: {e}"));
            for row in texts.rows() {
                looked.pack_rows += 1;
                see("a row of a pack", &name, texts.rest(row).unwrap());
                see("a row of a pack", &name, texts.output(row).unwrap());
            }
        }
        let mut words_seen = Vec::new();
        pack.all_lists(|word, _, _| words_seen.push(word.to_vec()), |_, _, _, _, _| {}).unwrap_or_else(|e| panic!("{name}: its lists: {e}"));
        for word in &words_seen {
            looked.pack_words += 1;
            see("a word of a pack", &name, word);
        }
    }
    let live = magpiedb::internals::live_folder(root).unwrap();
    for (what, folder) in [("spans", live.clone()), ("traces", live.join("traces"))] {
        let Ok(index) = magpiedb::internals::open_index(&folder) else { continue };
        let schema = index.schema();
        let reader: tantivy::IndexReader = index.reader_builder().reload_policy(tantivy::ReloadPolicy::Manual).try_into().unwrap();
        for seg in reader.searcher().segment_readers() {
            let name = format!("{what}/{}", seg.segment_id().uuid_string());
            let store = seg.get_store_reader(1).unwrap();
            for doc in 0..seg.max_doc() {
                looked.documents += 1;
                let doc: tantivy::TantivyDocument = store.get(doc).unwrap();
                see("a stored document", &name, format!("{:?}", doc).as_bytes());
            }
            for (field, entry) in schema.fields().filter(|(_, e)| e.is_indexed()) {
                let inverted = seg.inverted_index(field).unwrap();
                let mut stream = inverted.terms().stream().unwrap();
                while stream.advance() {
                    looked.terms += 1;
                    see(&format!("a word of the field {}", entry.name()), &name, stream.key());
                }
            }
        }
    }
    (out, looked)
}

// ---- the spans ----

/// A run whose rows share in every way: a step takes a prefix of the input of ANY earlier step (cut after a plain sign,
/// inside a word, or whole) and adds to it, or has the same input, or none. Each step has planted words of its own.
fn tree_run(rng: &mut Rng, trace: &str, steps: usize, at: i64) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for i in 0..steps {
        let mut s = Span::new(trace, format!("{trace}-s{i:02}"), if i % 3 == 2 { "tool_call" } else { "model_generation" }, at + i as i64 * 1000);
        s.ended_at = Some(s.started_at + 9);
        s.name = format!("step{}", i % 3);
        s.session_id = Some(format!("s{}", rng.below(3)));
        s.parent_span_id = (i > 0).then(|| format!("{trace}-s00"));
        let n = 2 + rng.below(40);
        let own = format!("{} {} {}", words(rng, "tr", n), new_word(rng), ["", "end.", "a tail ", "\u{e9}"][rng.below(4)]);
        s.input = match rng.below(10) {
            _ if i == 0 => own,
            0 => own,           // a new root
            1 => String::new(), // no input
            2 | 3 => out[rng.below(i)].input.clone(), // two equal inputs
            4 => {
                let of = &out[rng.below(i)].input; // a cut at any character
                let mut to = rng.below(of.len() + 1);
                while !of.is_char_boundary(to) {
                    to -= 1;
                }
                format!("{}{own}", &of[..to])
            }
            5 => {
                let of = &out[rng.below(i)].input; // a cut after a blank, and nothing or little after it
                let back = of.len() - of.len().min(rng.below(200));
                let to = of.as_bytes()[..back].iter().rposition(|b| *b == b' ').map_or(0, |n| n + 1);
                if rng.one_in(3) { of[..to].to_string() } else { format!("{}{own}", &of[..to]) }
            }
            _ => format!("{}{own}", out[rng.below(i)].input), // the whole input of an earlier step and more
        };
        if !rng.one_in(6) {
            let n = rng.below(30);
            s.output = format!("{}{} said", words(rng, "ou", n), new_word(rng));
        }
        if rng.one_in(6) {
            (s.status, s.error) = (Status::Error, Some(format!("failed: {}", new_word(rng))));
        }
        s.attributes = rng.one_in(5).then(|| serde_json::json!({ "note": new_word(rng) }));
        out.push(s);
    }
    out
}

#[derive(Default, Debug)]
struct Did {
    schedules: u64,
    steps: u64,
    jobs: u64,
    again: u64,
    let_go: u64,
    emptied: u64,
    purges: u64,
    purge_again: u64,
    looks: u64,
    looks_dead_words: u64,
    seen_before_a_purge: u64,
    replaced_packed: u64,
    drops: u64,
    opens: u64,
    next_to: u64,
    most_generation: u32,
    pack_rows_read: u64,
}

fn drop_model(m: &mut Model, cutoff: i64) {
    for copies in m.spans.values_mut() {
        copies.retain(|c| c.started_at >= cutoff);
    }
    m.spans.retain(|_, c| !c.is_empty());
}

fn schedule(seed: u64, did: &mut Did) {
    let mut rng = Rng(0x9E37_79B9 ^ (seed + 1).wrapping_mul(0x2545_F491_4F6C_DD1D));
    let (pieces, cut_all) = (seed % 2 == 0, seed % 4 < 2);
    let opts = Options { durability: if seed % 5 == 0 { Durability::Os } else { Durability::None }, ..options(pieces) };
    let mut p = Pair::with(&format!("g8-{seed}"), opts, None, cut_all);
    let root = p.dirs[0].clone();
    let mut ever: HashSet<String> = HashSet::new();
    let mut cutoff = 0i64;
    let steps = 14 + rng.below(12);
    did.schedules += 1;
    let mut tale: Vec<String> = Vec::new(); // GATE8_TALE=1: each step is printed
    for step in 0..steps {
        did.steps += 1;
        let when = format!("seed {seed}, step {step}");
        let mut look = true;
        let what = if step < 2 { 0 } else { rng.below(20) };
        if std::env::var_os("GATE8_TALE").is_some() {
            tale.push(format!("{what}"));
            println!("step {step}: {what}; generations {:?}; segments {:?}", testing::packs(p.packed()).iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), p.packed().segments().unwrap().iter().map(|s| (s.index, s.docs, s.deleted_docs)).collect::<Vec<_>>());
        }
        match what {
            0..=2 => {
                for t in 0..1 + rng.below(3) {
                    let hour = cutoff / HOUR + rng.below(6) as i64;
                    let (id, n) = (format!("x{step}y{t}"), 1 + rng.below(12));
                    let late = if rng.one_in(4) { HOUR - 3000 } else { 0 };
                    let spans = tree_run(&mut rng, &id, n, hour * HOUR + late);
                    p.write(spans, false);
                }
                ever.extend(live_words(&p.model));
                look = false;
            }
            3..=5 => {
                p.commit();
                let all = p.model.traces();
                let of: Vec<String> = all.iter().filter(|_| !rng.one_in(3)).cloned().collect();
                let plan = if rng.one_in(3) { plan() } else { plan_of(&of) };
                match testing::pack_now(p.packed(), &plan, None).unwrap() {
                    PackOutcome::Done(_) => did.jobs += 1,
                    PackOutcome::Nothing(..) => {}
                    other => panic!("{when}: {other:?}"),
                }
            }
            6..=8 => {
                // Some spans are replaced: with other texts, with a part of their own, with none.
                let known: Vec<_> = p.model.spans.keys().cloned().collect();
                for _ in 0..1 + rng.below(4) {
                    if known.is_empty() { break }
                    let mut s = p.model.spans[&known[rng.below(known.len())]][0].clone();
                    match rng.below(5) {
                        0 => (s.input, s.output) = (String::new(), String::new()),
                        1 => s.output = format!("again {}", new_word(&mut rng)),
                        2 => s.input = format!("{} more {}", s.input, new_word(&mut rng)),
                        3 => {
                            let to = s.input.rfind(' ').map_or(0, |n| n + 1);
                            s.input.truncate(to);
                        }
                        _ => {}
                    }
                    (s.error, s.attributes) = (None, None);
                    p.write(vec![s], true);
                    did.replaced_packed += 1;
                }
                ever.extend(live_words(&p.model));
            }
            9..=11 => {
                for _ in 0..1 + rng.below(3) {
                    let all = p.model.traces();
                    if all.is_empty() { break }
                    p.delete(&all[rng.below(all.len())].clone());
                }
            }
            12 | 13 => {
                cutoff += HOUR * rng.below(3) as i64;
                for st in p.stores.as_ref().unwrap() {
                    st.drop_before(cutoff).unwrap();
                }
                drop_model(&mut p.model, cutoff);
                did.drops += 1;
            }
            14 | 15 => {
                p.commit(); // else the commit of what waits, inside the round, makes new dead rows
                let which = if rng.one_in(2) { PackWhich::Rule } else { PackWhich::EveryDead };
                let r = testing::pack_again(p.packed(), which, Some(small_shape())).unwrap();
                assert!(r.skipped.is_empty(), "{when}: {r:?}");
                did.again += r.again.len() as u64;
                did.let_go += r.let_go.len() as u64;
                did.emptied += r.rows_emptied;
                only_named_files(&when, &p);
                assert!(testing::pack_again(p.packed(), which, Some(small_shape())).unwrap() == Default::default(), "{when}: a second round has work");
            }
            16 => {
                p.reopen();
                did.opens += 1;
                only_named_files(&when, &p);
            }
            17 => {
                // A round next to a delete, a drop or a write of another thread; the answers after both.
                let st = p.packed();
                let all = p.model.traces();
                let (what, wait) = (rng.below(3), rng.below(4000) as u64);
                let gone = all.first().cloned();
                let to = cutoff + HOUR;
                let round = std::thread::scope(|scope| {
                    let round = scope.spawn(|| testing::pack_again(st, PackWhich::EveryDead, Some(small_shape())).unwrap());
                    std::thread::sleep(Duration::from_micros(wait));
                    match (&gone, what) {
                        (Some(id), 0) => drop(st.delete_trace(id).unwrap()),
                        (_, 1) => drop(st.drop_before(to).unwrap()),
                        _ => st.commit().map(drop).unwrap(),
                    }
                    round.join().unwrap()
                });
                match (&gone, what) {
                    (Some(id), 0) => {
                        p.control().delete_trace(id).unwrap();
                        p.model.spans.retain(|k, _| &k.0 != id);
                    }
                    (_, 1) => {
                        p.control().drop_before(to).unwrap();
                        cutoff = to;
                        drop_model(&mut p.model, to);
                    }
                    _ => {}
                }
                did.again += round.again.len() as u64;
                did.next_to += 1;
                p.commit();
                only_named_files(&when, &p);
            }
            _ => purge_and_look(&mut p, &root, &ever, &when, did, rng.one_in(3)),
        }
        if look && rng.one_in(2) {
            p.commit();
            p.same(&when);
        }
        did.most_generation = did.most_generation.max(testing::packs(p.packed()).iter().map(|n| n.1).max().unwrap_or(0));
    }
    let when = format!("seed {seed}, the end");
    purge_and_look(&mut p, &root, &ever, &when, did, true);
    p.same(&when);
    p.reopen();
    p.same(&format!("{when}, opened again"));
    let live = live_words(&p.model);
    let dead: Vec<String> = ever.iter().filter(|w| !live.contains(*w)).cloned().collect();
    let (places, _) = found_many(&root, &dead);
    assert!(places.is_empty(), "{when}: opened again: {places:#?}");
}

fn purge_and_look(p: &mut Pair, root: &std::path::Path, ever: &HashSet<String>, when: &str, did: &mut Did, look_before: bool) {
    let live = live_words(&p.model);
    let dead: Vec<String> = ever.iter().filter(|w| !live.contains(*w)).cloned().collect();
    let look_before = look_before && std::env::var_os("GATE8_NO_LOOK").is_none();
    if look_before {
        did.seen_before_a_purge += found_many(root, &dead).0.iter().filter(|x| x.starts_with("a row of a pack")).count() as u64;
    }
    // GATE8_CONTROL_FIRST: the control is purged first (is a fault of the packs, or of the purge of before?).
    if std::env::var_os("GATE8_CONTROL_FIRST").is_some() {
        p.control().purge_deleted().unwrap();
        let left = found_many(&p.dirs[1], &dead).0.len();
        assert!(left == 0, "{when}: CONTROL: a deleted text is in {left} places of the store with no packs after its purge");
    }
    let r = p.packed().purge_deleted().unwrap();
    p.control().purge_deleted().unwrap();
    did.purges += 1;
    did.purge_again += r.packs_made_again;
    did.let_go += r.packs_removed;
    did.emptied += r.pack_rows_emptied;
    let (places, looked) = found_many(root, &dead);
    if !places.is_empty() {
        let meta = std::fs::read_to_string(magpiedb::internals::live_folder(root).unwrap().join("meta.json")).unwrap();
        let ids: Vec<&str> = meta.split("segment_id\"").skip(1).map(|x| &x[..42.min(x.len())]).collect();
        println!("look before {look_before}; {when}: {r:?}; the segments of the commit {ids:?}; the control: {} places", found_many(&p.dirs[1], &dead).0.len());
        for wait in [50, 500, 3000] {
            std::thread::sleep(Duration::from_millis(wait));
            println!("  after {wait} ms more: {} places", found_many(root, &dead).0.len());
        }
    }
    assert!(places.is_empty(), "{when}: a deleted text is in a file after a purge: {places:#?}");
    did.looks += 1;
    did.looks_dead_words += dead.len() as u64;
    did.pack_rows_read += looked.pack_rows as u64;
    only_named_files(when, p);
    let st = testing::pack_status(p.packed()).unwrap();
    assert_eq!(st.rows_dead, 0, "{when}: {st:?}");
}

#[test]
fn random_schedules_against_the_control() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    let mut did = Did::default();
    for seed in seeds() {
        schedule(seed, &mut did);
    }
    println!("GATE8 SCHEDULES {:?}: {did:?}", seeds());
    if std::env::var_os("GATE8_SEEDS").is_none() {
        assert!(did.again + did.purge_again > 30 && did.let_go > 5 && did.seen_before_a_purge > 20, "{did:?}");
    }
}

// ---- made moments ----

fn in_hour(rng: &mut Rng, trace: &str, hour: i64, steps: usize) -> Vec<Span> {
    tree_run(rng, trace, steps, hour * HOUR)
}

struct Release(Arc<testing::Hold>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release.store(true, Relaxed);
    }
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..20_000 {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("{what}: not in 20 s");
}

/// The builder's planted bug 18: a drop lets a pack go between the snapshot of a round and its commit. The drop stands
/// between its two commits while the round takes its snapshot (the one of before) and makes both packs again. Then
/// the drop ends, and the round's message is next: pack 0 is not in the list any more.
#[test]
fn a_drop_between_the_snapshot_of_a_round_and_its_commit() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    for purge in [false, true] {
        let mut p = Pair::new(&format!("between-{purge}"), true, true);
        let mut rng = Rng(77);
        for (tag, hour) in [("a", 0), ("b", 20)] {
            let mut ids = Vec::new();
            for t in 0..4 {
                let id = format!("{tag}{t}");
                let spans = in_hour(&mut rng, &id, hour + t, 6);
                p.write(spans, false);
                ids.push(id);
            }
            p.commit();
            assert!(matches!(testing::pack_now(p.packed(), &plan_of(&ids), None).unwrap(), PackOutcome::Done(_)));
        }
        let ever = live_words(&p.model);
        let root = p.dirs[0].clone();
        p.delete("a1");
        p.delete("b1");
        p.commit();
        let hold = Arc::new(testing::Hold::default());
        let folder = pack_folder(&p);
        let packed = p.packed();
        let report = std::thread::scope(|scope| {
            let _release = Release(hold.clone());
            // The purge takes its steps before the packs with the writer: so only the round can start under a drop.
            testing::hold_between_commits(packed, hold.clone());
            let drop_ = scope.spawn(|| packed.drop_before(10 * HOUR).unwrap());
            wait_for("the drop stands", || hold.waiting.load(Relaxed));
            let round = scope.spawn(|| testing::pack_again(packed, PackWhich::EveryDead, Some(small_shape())).unwrap());
            let new = |id: &str| std::fs::read_dir(&folder).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(id));
            wait_for("both packs are made", || new("0-1-") && new("1-1-"));
            std::thread::sleep(Duration::from_millis(200)); // the check of the second one, and the message
            hold.release.store(true, Relaxed);
            drop_.join().unwrap();
            round.join().unwrap()
        });
        assert_eq!((report.again.clone(), report.skipped.len()), (vec![(1, 1)], 1), "{report:?}");
        p.control().drop_before(10 * HOUR).unwrap();
        drop_model(&mut p.model, 10 * HOUR);
        assert_eq!(testing::packs(p.packed()).iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), vec![(1, 1)]);
        only_named_files("a drop between", &p);
        p.same("a drop between");
        if purge {
            p.packed().purge_deleted().unwrap();
            let live = live_words(&p.model);
            let dead: Vec<String> = ever.iter().filter(|w| !live.contains(*w)).cloned().collect();
            assert!(found_many(&root, &dead).0.is_empty());
        }
        p.reopen();
        p.same("a drop between, opened again");
    }
}

/// The thread of the jobs makes a pack again when more than a third of its rows are dead, with no purge and no call of
/// a test. (My planted bug R9: with `tick` turned off every test of the gate passes. `PackStatus::packs_again`, which
/// the race test prints as "made again by the thread", counts the packs of the purges too.)
#[test]
fn the_thread_makes_a_pack_again_with_no_purge() {
    testing::PACK_PERIOD_MS.store(2, Relaxed);
    for (i, n) in [0, 0, 6_000, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Relaxed);
    }
    let base = options(true);
    let mut p = Pair::with("thread", base.clone(), Some(Options { pack_after: Some(Duration::ZERO), ..base }), true);
    let mut rng = Rng(81);
    for t in 0..3 {
        let spans = in_hour(&mut rng, &format!("a{t}"), t, 6);
        p.write(spans, false);
    }
    p.commit();
    wait_for("the thread packs every span", || testing::pack_rule(p.packed()).unwrap().packed == 18);
    let before = testing::packs(p.packed());
    for t in 0..3 {
        // Two of the six spans of each run stay: every pack has more than a third of its rows dead.
        for i in 0..4 {
            let mut s = p.model.spans[&(format!("a{t}"), format!("a{t}-s{i:02}"))][0].clone();
            s.output = format!("another output {i}");
            p.write(vec![s], true);
        }
    }
    p.commit();
    wait_for("the thread makes every old pack again", || {
        let now = testing::packs(p.packed());
        before.iter().all(|b| now.iter().all(|n| n.0 != b.0 || n.1 > b.1))
    });
    assert!(testing::packs(p.packed()).iter().any(|n| n.1 > 0), "a pack has a new generation");
    // (Added with the repairs: the status counts them as packs of a round of the rule.)
    // The round writes its counts after its commit: wait for them.
    wait_for("the status counts the packs of the round", || testing::pack_status(p.packed()).unwrap().packs_again_rule >= 1);
    let st = testing::pack_status(p.packed()).unwrap();
    assert_eq!(st.packs_again_rule, st.packs_again, "{st:?}");
    p.same("made again by the thread");
}

/// A drop keeps a span that starts exactly AT the cutoff. A pack whose only live row after the drop is that one stays,
/// with its text. (My planted bug R12: with `>` for `>=` in `packs_without_rows` a live text is lost.)
#[test]
fn a_drop_keeps_a_pack_whose_only_live_row_starts_at_the_cutoff() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    let mut p = Pair::new("at-cutoff", true, true);
    let mut spans = tree_run(&mut Rng(80), "edge", 6, 0);
    for (i, s) in spans.iter_mut().enumerate() {
        s.started_at = 10 * HOUR - (5 - i as i64) * 1000; // the last one at the cutoff
        s.ended_at = Some(s.started_at + 9);
    }
    spans[5].output = "the text at the cutoff".into();
    p.write(spans, false);
    p.commit();
    assert!(matches!(testing::pack_now(p.packed(), &plan(), None).unwrap(), PackOutcome::Done(_)));
    for st in p.stores.as_ref().unwrap() {
        assert_eq!(st.drop_before(10 * HOUR).unwrap().spans_dropped, 5);
    }
    drop_model(&mut p.model, 10 * HOUR);
    assert_eq!(testing::packs(p.packed()).len(), 1, "the pack has a live row");
    p.same("a drop at the cutoff");
    p.packed().purge_deleted().unwrap();
    p.reopen();
    p.same("purged and opened again");
}

/// One pack whose file is damaged (a byte of its first frame), and a second pack that is whole; both have dead rows.
/// What do a round and a purge do with the other? `broken`: which of the two is damaged. (1: the round makes pack 0
/// again, whole and checked, and then throws the new file away, at each round of the background.)
#[test]
fn a_damaged_pack_does_not_keep_the_text_of_another_pack() {
    let left: Vec<usize> = (0..2).map(damaged).collect();
    assert_eq!(left, [0, 0], "places of the deleted text of the WHOLE pack after a purge, with pack 0 and with pack 1 damaged");
}

fn damaged(broken: usize) -> usize {
    testing::PACK_THREAD[3].store(1, Relaxed);
    let mut p = Pair::new(&format!("damaged-{broken}"), true, true);
    let mut rng = Rng(78);
    for tag in ["a", "b"] {
        let mut ids = Vec::new();
        for t in 0..3 {
            let id = format!("{tag}{t}");
            let spans = in_hour(&mut rng, &id, t, 6);
            p.write(spans, false);
            ids.push(id);
        }
        p.commit();
        assert!(matches!(testing::pack_now(p.packed(), &plan_of(&ids), None).unwrap(), PackOutcome::Done(_)));
    }
    let before = live_words(&p.model);
    p.delete(["b1", "a1"][broken]);
    let live = live_words(&p.model);
    let dead: Vec<String> = before.iter().filter(|w| !live.contains(*w)).cloned().collect();
    p.delete(["a1", "b1"][broken]);
    p.commit();
    let named = testing::packs(p.packed());
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let path = magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs").join(&named[broken].2);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[40] ^= 0x55;
    std::fs::write(&path, bytes).unwrap();
    let st = Store::open(&p.dirs[0], p.opts[0].clone()).unwrap();
    for round in 0..3 {
        assert!(testing::pack_again(&st, PackWhich::EveryDead, Some(small_shape())).is_err());
        // (Changed with the repair of finding 3, review/pack-fixes-78.md: the review wrote "nothing changed" here,
        // for the code that stopped at the damaged pack. Now the whole pack is made again by the first round, and
        // the damaged one stays as the commit named it.)
        let now = testing::packs(&st);
        assert_eq!(now[broken], named[broken], "round {round}: the damaged pack changed");
        assert_eq!((now[1 - broken].0, now[1 - broken].1), (named[1 - broken].0, 1), "round {round}: the whole pack is made again once");
        // The folder has the named files and no other: a round that failed left none.
        let mut files: Vec<String> = std::fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        files.sort();
        let mut want: Vec<String> = now.iter().map(|n| n.2.clone()).collect();
        want.sort();
        assert_eq!(files, want, "a failed round left a file");
    }
    let first = st.purge_deleted();
    println!("DAMAGED: the purge says {:?}", first.as_ref().map(|r| r.packs_made_again).map_err(|e| e.to_string()));
    assert!(first.is_err(), "the purge must say that a pack was not made again");
    drop(st);
    std::fs::remove_file(&path).unwrap(); // the look cannot read the damaged file
    let (places, _) = found_many(&p.dirs[0], &dead);
    places.iter().filter(|x| x.contains(&format!("packs/{}-", 1 - broken))).count()
}

/// The old file of a pack cannot be removed (a mark of the file system, as root with `chattr +i`). The purge says so.
/// The caller does it again: does the second purge say "done" with the text on disk?
#[test]
fn a_purge_that_is_done_again_after_a_file_that_could_not_be_removed() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    let mut p = Pair::new("stuck", true, true);
    let mut rng = Rng(79);
    let mut ids = Vec::new();
    for t in 0..3 {
        let id = format!("a{t}");
        let spans = in_hour(&mut rng, &id, t, 6);
        p.write(spans, false);
        ids.push(id);
    }
    p.commit();
    assert!(matches!(testing::pack_now(p.packed(), &plan_of(&ids), None).unwrap(), PackOutcome::Done(_)));
    let ever = live_words(&p.model);
    p.delete("a1");
    p.commit();
    let live = live_words(&p.model);
    let dead: Vec<String> = ever.iter().filter(|w| !live.contains(*w)).cloned().collect();
    let path = pack_folder(&p).join(&testing::packs(p.packed())[0].2);
    let chattr = |flag: &str| std::process::Command::new("chattr").arg(flag).arg(&path).status().is_ok_and(|s| s.success());
    if !chattr("+i") {
        println!("STUCK: not run, this file system has no chattr +i");
        return;
    }
    let first = p.packed().purge_deleted();
    let second = p.packed().purge_deleted();
    let (places, _) = found_many(&p.dirs[0].clone(), &dead);
    chattr("-i");
    println!("STUCK: first {:?}; second {:?}; places {}", first.as_ref().map(|_| "ok").map_err(|e| e.to_string()), second.as_ref().map(|_| "ok").map_err(|e| e.to_string()), places.len());
    assert!(first.is_err());
    assert!(second.is_err() || places.is_empty(), "the second purge says that it is done, and the deleted text is in {} places, the first {:?}", places.len(), places.first());
}

// ---- Added with the repairs of findings 2 and 3 (review/pack-fixes-78.md) ----

/// Two packs of three runs each, with one run of each deleted: both have dead rows. Gives the pair and the names.
fn two_packs_with_dead_rows(tag: &str, opts: Option<Options>) -> Pair {
    let base = options(true);
    let mut p = Pair::with(tag, base, opts, true);
    let mut rng = Rng(90);
    for name in ["a", "b"] {
        let mut ids = Vec::new();
        for t in 0..3 {
            let id = format!("{name}{t}");
            let spans = in_hour(&mut rng, &id, t, 6);
            p.write(spans, false);
            ids.push(id);
        }
        p.commit();
        assert!(matches!(testing::pack_now(p.packed(), &plan_of(&ids), None).unwrap(), PackOutcome::Done(_)));
    }
    p
}

/// Finding 2: at its end a purge removes every name in `packs/` that the commit does not name, also when it has no
/// pack to make again: a file that an earlier purge or round left, a folder of a job that stopped.
#[test]
fn a_purge_removes_every_name_that_no_commit_names() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    let mut p = two_packs_with_dead_rows("sweep", None);
    let folder = pack_folder(&p);
    let leave = |tag: &str| {
        std::fs::write(folder.join(format!("9-0-{tag:0>16}.pack")), "a text of a user that a purge left").unwrap();
        std::fs::create_dir_all(folder.join(format!("pack-{tag}.tmp"))).unwrap();
        std::fs::write(folder.join(format!("pack-{tag}.tmp")).join("texts"), "a text of a job that stopped").unwrap();
    };
    // 1. A purge with packs to make again.
    p.delete("a1");
    p.commit();
    leave("aa");
    assert_eq!(pack_files(&p).len(), 4);
    assert_eq!(p.packed().purge_deleted().unwrap().packs_made_again, 1);
    only_named_files("a purge that made a pack again", &p);
    // 2. A purge that finds no dead row: it still looks at the folder.
    leave("bb");
    assert_eq!(p.packed().purge_deleted().unwrap().packs_made_again, 0);
    only_named_files("a purge with no pack to make again", &p);
    p.same("after the purges");
    // Finding 4: the pack of a purge is not counted as one of a round of the rule.
    let st = testing::pack_status(p.packed()).unwrap();
    assert_eq!((st.packs_again, st.packs_again_rule), (1, 0), "{st:?}");
}

/// Finding 3: of three packs with dead rows two are damaged. A round makes the whole one again and commits it,
/// and its error names both that failed. The purge says the same, and the deleted text of the whole pack is gone.
#[test]
fn a_round_with_two_damaged_packs_makes_the_third_again() {
    testing::PACK_THREAD[3].store(1, Relaxed);
    let mut p = two_packs_with_dead_rows("two-damaged", None);
    let mut rng = Rng(91);
    let ids: Vec<String> = (0..3).map(|t| format!("c{t}")).collect();
    for (t, id) in ids.iter().enumerate() {
        let spans = in_hour(&mut rng, id, t as i64, 6);
        p.write(spans, false);
    }
    p.commit();
    assert!(matches!(testing::pack_now(p.packed(), &plan_of(&ids), None).unwrap(), PackOutcome::Done(_)));
    let before = live_words(&p.model);
    p.delete("c1");
    let live = live_words(&p.model);
    let dead: Vec<String> = before.iter().filter(|w| !live.contains(*w)).cloned().collect();
    p.delete("a1");
    p.delete("b1");
    p.commit();
    let named = testing::packs(p.packed());
    assert_eq!(named.len(), 3);
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let folder = magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs");
    for n in &named[..2] {
        let mut bytes = std::fs::read(folder.join(&n.2)).unwrap();
        bytes[40] ^= 0x55;
        std::fs::write(folder.join(&n.2), bytes).unwrap();
    }
    let st = Store::open(&p.dirs[0], p.opts[0].clone()).unwrap();
    let e = testing::pack_again(&st, PackWhich::EveryDead, Some(small_shape())).unwrap_err().to_string();
    println!("TWO DAMAGED: the round says {e}");
    assert!(e.contains("2 packs were not made again (packs [0, 1])"), "{e}");
    let now = testing::packs(&st);
    assert_eq!((&now[..2], now[2].1), (&named[..2], 1), "the damaged packs stay, the whole one has a new generation");
    let e = st.purge_deleted().unwrap_err().to_string();
    assert!(e.contains("2 packs were not made again (packs [0, 1])"), "{e}");
    drop(st);
    for n in &named[..2] {
        std::fs::remove_file(folder.join(&n.2)).unwrap(); // the look cannot read a damaged file
    }
    let (places, looked) = found_many(&p.dirs[0], &dead);
    assert!(looked.packs > 0 && places.is_empty(), "the deleted text of the whole pack is still in {places:?}");
}

/// Finding 3: after a round that failed the thread of the jobs waits before its next round, and each time twice
/// as long. The whole pack was made again by the first round. A purge does not wait.
#[test]
fn the_thread_waits_after_a_round_that_failed() {
    const WAIT_MS: u64 = 400;
    testing::PACK_PERIOD_MS.store(2, Relaxed);
    testing::PACK_AGAIN_WAIT_MS.store(WAIT_MS, Relaxed);
    for (i, n) in [0, 0, 6_000, 1].into_iter().enumerate() {
        testing::PACK_THREAD[i].store(n, Relaxed);
    }
    let mut p = two_packs_with_dead_rows("thread-waits", None);
    // More than a third of the rows of each pack are dead.
    for id in ["a1", "a2", "b1", "b2"] {
        p.delete(id);
    }
    p.commit();
    let named = testing::packs(p.packed());
    for st in p.stores.take().unwrap() {
        st.close().unwrap();
    }
    let path = magpiedb::internals::live_folder(&p.dirs[0]).unwrap().join("packs").join(&named[0].2);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[40] ^= 0x55;
    std::fs::write(&path, bytes).unwrap();
    // The thread starts with the open.
    let st = Store::open(&p.dirs[0], Options { pack_after: Some(Duration::ZERO), ..p.opts[0].clone() }).unwrap();
    let status = || testing::pack_status(&st).unwrap();
    wait_for("the first round fails", || status().again_failed == 1);
    let (first, jobs) = (std::time::Instant::now(), status().jobs_nothing);
    let now = testing::packs(&st);
    assert_eq!((now[0].clone(), now[1].1), (named[0].clone(), 1), "the whole pack is made again by the round that failed");
    wait_for("the second round fails", || status().again_failed == 2);
    let (second, jobs_between) = (first.elapsed(), status().jobs_nothing - jobs);
    wait_for("the third round fails", || status().again_failed == 3);
    let third = first.elapsed();
    println!("THREAD WAITS: the second round {second:?} after the first, the third {third:?}; {jobs_between} jobs of the thread between the first two");
    // The thread looks every 2 ms: with no wait, the second round would come at once.
    // (The test sees a failure some time after it: so the bounds are loose. The count of jobs is the sharp one.)
    assert!(jobs_between > 5, "the thread did no job while it waited: {jobs_between}");
    assert!(second >= Duration::from_millis(WAIT_MS / 2), "the second round came {second:?} after the first");
    assert!(third - second >= Duration::from_millis(WAIT_MS * 3 / 2), "the third round came {:?} after the second: not twice the wait", third - second);
    assert!(st.purge_deleted().is_err(), "a purge tries at once, and says that a pack was not made again");
    testing::PACK_AGAIN_WAIT_MS.store(60_000, Relaxed);
}
