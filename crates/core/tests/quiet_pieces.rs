//! What a store with pieces remembers, and when it gives it back (ANU-72 step C; D676 to D680, F173.5): the memory of the
//! texts that were seen and the tables of the open traces, after a replay of the log, with commits by hand, with tables
//! that were pushed out, and in a random run next to a store with no pieces. Found or asked for by the review of step C.
//! And what every store caches of its traces: a store that let it go answers like one that did not.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use magpiedb::*;

#[path = "shared/invariants.rs"]
mod invariants;

/// The "minute" of the quiet timer is of the process: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

fn minute(ms: u64) -> MutexGuard<'static, ()> {
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    testing::REST_MINUTE_MS.store(ms, Relaxed);
    one
}

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("magpie-quiet-pieces-{tag}-{}", std::process::id()));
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

/// `push`: the tables of all traces leave the memory after so many batches (0: never).
fn open(dir: &Path, o: Options, push: u64) -> Store {
    testing::PUSH_OUT.set(push);
    let st = Store::open(dir, Options { durability: Durability::Os, load_memory_bytes: Some(0), ..o }).unwrap();
    testing::PUSH_OUT.set(0);
    st
}

/// The commits are the calls of the test.
fn by_hand(pieces: bool) -> Options {
    Options { pieces, commit_interval: None, ..Default::default() }
}

fn span(trace: &str, id: &str, at: i64, input: &str, output: &str) -> Span {
    Span { input: input.into(), output: output.into(), ..Span::new(trace, id, "llm_call", at) }
}

/// Two spans with one text of about 6 KB: the second one points to the first.
fn pair(trace: &str) -> Vec<Span> {
    let text = "a text that comes two times, word7 ".repeat(180);
    ["a", "b"].map(|id| span(trace, id, 77, &text, "")).to_vec()
}

const POINTERS: usize = 3;
const HARD: usize = 16;
const LOADS: usize = 24;

/// The bytes of the texts that were seen, and those of the writer's account.
fn held(st: &Store) -> (usize, usize) {
    (testing::seen_bytes(st), testing::reload_accounts(st)[0])
}

fn gets_quiet(what: &str, st: &Store) {
    let start = Instant::now();
    while held(st) != (0, 0) {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}: a quiet store still holds {:?} bytes", held(st));
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The replay of the log at an open fills the memory like writes do: a store that gets no write after it gives it back.
#[test]
fn a_store_that_replayed_its_log_and_gets_no_write_gives_its_memory_back() {
    let _one = minute(200);
    let d = Dir::new("replay");
    {
        let st = open(&d.0, by_hand(true), 0);
        st.write(pair("t")).unwrap();
        testing::fail_commits(&st, 1, 1);
        assert!(st.commit().is_err());
    }
    let st = open(&d.0, Options { pieces: true, ..Default::default() }, 0);
    assert_eq!(st.get_trace("t").unwrap().len(), 2);
    assert!(testing::piece_counts(&st)[POINTERS] > 0);
    gets_quiet("after a replay", &st);
}

/// A commit puts the tables of its traces into the memory. With commits by hand it can come long after the last write,
/// when the quiet timer has run already.
#[test]
fn a_commit_long_after_the_last_write_does_not_keep_the_memory() {
    let _one = minute(10);
    let d = Dir::new("by-hand");
    let st = open(&d.0, by_hand(true), 0);
    st.write(pair("t")).unwrap();
    testing::read_back(&st).unwrap();
    std::thread::sleep(Duration::from_millis(400)); // more than 15 "minutes" with no write
    st.commit().unwrap();
    assert!(testing::piece_counts(&st)[POINTERS] > 0);
    gets_quiet("after a commit by hand", &st);
}

/// The tables of a trace are out, its next write loads them, and the commit of that write fails before or between its two
/// commits. The open replays the log with the tables out once more: the owner of the shared text has another text now,
/// and the span that pointed to it keeps its own.
#[test]
fn a_replay_with_tables_that_were_pushed_out_keeps_every_text() {
    let _one = minute(60_000);
    for at in [0, 1] {
        let d = Dir::new(&format!("loaded-{at}"));
        let first = pair("t");
        let st = open(&d.0, by_hand(true), 1);
        st.write(first.clone()).unwrap();
        st.commit().unwrap();
        assert!(testing::piece_counts(&st)[POINTERS] > 0 && held(&st).1 > 0);
        st.write([Span::new("other", "u", "agent", 11)]).unwrap();
        st.commit().unwrap();
        assert_eq!(held(&st).1, 0, "the tables are out");
        st.upsert([Span { input: "short".into(), ..first[0].clone() }]).unwrap();
        st.write([Span { span_id: "c".into(), ..first[1].clone() }]).unwrap();
        testing::read_back(&st).unwrap();
        let n = testing::piece_counts(&st);
        assert!(n[LOADS] > 0 && n[HARD] > 0, "{n:?}");
        testing::fail_commits(&st, 1, at);
        assert!(st.commit().is_err());
        drop(st);

        let st = open(&d.0, by_hand(true), 1);
        let t = st.get_trace("t").unwrap();
        assert_eq!(t.len(), 3);
        for s in t {
            assert_eq!(s.input, if s.span_id == "a" { "short" } else { &first[1].input }, "{}, commit {at}", s.span_id);
        }
        invariants::check(&st).unwrap();
        // A trace whose tables are out is deleted and written again.
        st.write(pair("again")).unwrap();
        st.commit().unwrap();
        st.write([Span::new("other", "v", "agent", 12)]).unwrap();
        st.commit().unwrap();
        assert_eq!(held(&st).1, 0, "the tables are out");
        st.delete_trace("again").unwrap();
        st.write(pair("again")).unwrap();
        st.commit().unwrap();
        st.close().unwrap();
        let st = open(&d.0, by_hand(true), 0);
        assert_eq!(st.get_trace("again").unwrap().len(), 2);
        invariants::check(&st).unwrap();
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
    fn text(&mut self, bytes: usize) -> String {
        let mut t = String::new();
        while t.len() < bytes {
            t.push_str(&format!("w{:x} ", self.below(1 << 30)));
            if self.below(9) == 0 {
                t.push_str("the same words in every text. ");
            }
        }
        t
    }
    /// The next text of a trace: a new one, a chat that goes on, an earlier one, the second half of one, or a short one.
    fn next(&mut self, have: &mut Vec<String>) -> String {
        let old = |r: &mut Rng, have: &[String]| have[r.below(have.len())].clone();
        let k = if have.is_empty() { 0 } else { self.below(10) };
        let t = match k {
            0 => {
                let n = 1_500 + self.below(6_000);
                self.text(n)
            }
            1..=4 => {
                let n = 300 + self.below(3_000);
                format!("{}\n{}", have[have.len() - 1], self.text(n))
            }
            5..=7 => old(self, have),
            8 => {
                let e = old(self, have);
                format!("{}{}", self.text(700), &e[e.len() / 2..]) // (ASCII)
            }
            _ => "short".into(),
        };
        let t = if t.len() > 40_000 { self.text(2_000) } else { t };
        have.push(t.clone());
        t
    }
}

const TRACES: usize = 10;

fn same(when: &str, a: &Store, b: &Store) {
    for t in 0..TRACES {
        let read = |st: &Store| {
            let mut s = st.get_trace(&format!("t{t}")).unwrap();
            s.sort_by(|p, q| (&p.span_id, p.started_at).cmp(&(&q.span_id, q.started_at)));
            s
        };
        let (x, y) = (read(a), read(b));
        assert_eq!(x.len(), y.len(), "{when}: trace t{t} has another number of spans");
        for (p, q) in x.iter().zip(&y) {
            assert!(p == q, "{when}: trace t{t}, span {}: texts of {} and {} bytes, without pieces {} and {}", p.span_id, p.input.len(), p.output.len(), q.input.len(), q.output.len());
        }
    }
}

/// Two stores with pieces in one process, each next to one without. Tables are pushed out, quiet "minutes" of 1 ms pass
/// between the writes, commits fail and the log is replayed, stores are closed and opened. Every trace is the same in both.
fn random(seed: u64, ops: usize) {
    let dirs = ["on", "off", "two-on", "two-off"].map(|n| Dir::new(&format!("random-{seed}-{n}")));
    let push = [1, 2, 0, 5][seed as usize % 4];
    let mut on = open(&dirs[0].0, by_hand(true), push);
    let mut off = open(&dirs[1].0, by_hand(false), 0);
    let two = [open(&dirs[2].0, by_hand(true), 1), open(&dirs[3].0, by_hand(false), 0)];
    let mut r = Rng(seed);
    let mut texts: Vec<Vec<String>> = vec![Vec::new(); TRACES];
    let mut ids: Vec<Vec<(String, i64)>> = vec![Vec::new(); TRACES];
    let (mut next, mut commits, mut replays) = (0, 0, 0);
    // The other two stores get the same spans with a word more in each text.
    let more = |b: &[Span]| -> Vec<Span> { b.iter().map(|s| Span { input: format!("{} other", s.input), ..s.clone() }).collect() };
    for op in 0..ops {
        let t = r.below(TRACES);
        let trace = format!("t{t}");
        match r.below(100) {
            0..=44 => {
                let batch: Vec<Span> = (0..1 + r.below(3))
                    .map(|_| {
                        next += 1;
                        let at = 77 + next + if r.below(12) == 0 { 3_600_000 } else { 0 };
                        ids[t].push((format!("s{next}"), at));
                        let input = r.next(&mut texts[t]);
                        let output = if r.below(3) == 0 { r.next(&mut texts[t]) } else { String::new() };
                        span(&trace, &format!("s{next}"), at, &input, &output)
                    })
                    .collect();
                let write = r.below(2) == 0;
                for st in [&on, &off] {
                    if write { st.write(batch.clone()) } else { st.upsert(batch.clone()) }.unwrap();
                }
                two.iter().for_each(|st| drop(st.upsert(more(&batch)).unwrap()));
            }
            // A span that is there: the same texts or others, and sometimes sent two times.
            45..=69 if !ids[t].is_empty() => {
                let (id, at) = ids[t][r.below(ids[t].len())].clone();
                let input = r.next(&mut texts[t]);
                let output = if r.below(2) == 0 { r.next(&mut texts[t]) } else { String::new() };
                let s = [span(&trace, &id, at, &input, &output)];
                for _ in 0..1 + usize::from(r.below(3) == 0) {
                    [&on, &off].iter().for_each(|st| drop(st.upsert(s.clone()).unwrap()));
                }
                two.iter().for_each(|st| drop(st.upsert(more(&s)).unwrap()));
            }
            70..=72 => {
                [&on, &off].iter().for_each(|st| drop(st.delete_trace(&trace).unwrap()));
                ids[t].clear();
                texts[t].clear();
            }
            73..=76 => std::thread::sleep(Duration::from_millis(1 + r.below(40) as u64)),
            77..=79 => {
                let at = r.below(2);
                testing::fail_commits(&on, 1, at);
                let failed = on.commit().is_err(); // (a commit with nothing to do does not fail)
                testing::fail_commits(&on, 0, at);
                if failed {
                    drop(on);
                    on = open(&dirs[0].0, by_hand(true), push);
                    replays += 1;
                }
            }
            80..=81 => {
                for st in [on, off] {
                    st.commit().unwrap();
                    st.close().unwrap();
                }
                (on, off) = (open(&dirs[0].0, by_hand(true), push), open(&dirs[1].0, by_hand(false), 0));
            }
            _ => {}
        }
        if r.below(4) == 0 || op + 1 == ops {
            [&on, &off, &two[0], &two[1]].iter().for_each(|st| drop(st.commit().unwrap()));
            commits += 1;
            same(&format!("seed {seed}, step {op}"), &on, &off);
            same(&format!("seed {seed}, step {op}, the other two"), &two[0], &two[1]);
            if commits % 5 == 0 || op + 1 == ops {
                for st in [&on, &two[0]] {
                    invariants::check(st).unwrap_or_else(|e| panic!("seed {seed}, step {op}: {e}"));
                }
            }
        }
    }
    let n = testing::piece_counts(&two[0]);
    assert!(n[POINTERS] > 0 && n[LOADS] > 0 && (ops < 300 || replays > 0), "seed {seed} did not test it: {n:?}, {replays} replays");
}

/// `SEEDS=5,6,7 OPS=2000`: other runs, and longer ones.
#[test]
fn a_random_run_with_quiet_minutes_is_the_same_as_without_pieces() {
    let _one = minute(1);
    let seeds = std::env::var("SEEDS").unwrap_or("1,2,3,4".into());
    let ops = std::env::var("OPS").map_or(200, |n| n.parse().unwrap());
    seeds.split(',').for_each(|s| random(s.parse().unwrap(), ops));
}

/// A store that rests after 15 ms with no write, or (`rests` false) after 15 minutes.
fn open_resting(dir: &Path, o: Options, rests: bool) -> Store {
    testing::REST_MS.set(if rests { 1 } else { 60_000 });
    let st = open(dir, o, 0);
    testing::REST_MS.set(0);
    st
}

/// Waits for the rest of a store with every write in a commit.
fn wait_for_a_rest(st: &Store) {
    let start = Instant::now();
    while testing::cached(st) > 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "a quiet store still caches {} traces and rows", testing::cached(st));
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// All that a store says of the traces t0, t1 .. and of its sessions and sums.
fn answers(st: &Store) -> String {
    invariants::check(st).unwrap();
    let traces = st.find_traces(&TraceQuery { limit: 1_000, ..Default::default() }).unwrap();
    let spans: Vec<_> = (0..TRACES)
        .map(|t| {
            let mut spans = st.get_trace(&format!("t{t}")).unwrap();
            spans.sort_by(|a, b| (a.started_at, &a.span_id).cmp(&(b.started_at, &b.span_id)));
            (spans, st.get_scores(&format!("t{t}")).unwrap())
        })
        .collect();
    let sessions = st.find_sessions(&SessionQuery::default()).unwrap();
    let sums = st.aggregate(&Filter::default(), GroupBy::Field(StrField::UserId), &[Metric::DurationMs, Metric::CostNanos]).unwrap();
    serde_json::to_string(&(traces, spans, sessions, sums, st.span_count(), st.trace_count())).unwrap()
}

/// Appends, new versions, deletes and scores of a few old traces, with a rest after each commit or with none. Gives every
/// answer after each commit, and how many facts the commits read from the span index.
fn old_traces(pieces: bool, rests: bool) -> (Vec<String>, u64) {
    let d = Dir::new(&format!("old-{pieces}-{rests}"));
    let st = open_resting(&d.0, by_hand(pieces), rests);
    let (mut r, before, mut all) = (Rng(7), testing::work_now()[3], Vec::new());
    for op in 0..240 {
        let trace = format!("t{}", r.below(TRACES));
        let s = |r: &mut Rng, id: usize| Span {
            session_id: Some(format!("s{}", r.below(3))),
            user_id: Some(format!("u{}", r.below(3))),
            cost: Some(r.below(1000) as f64 / 1000.0),
            ended_at: Some((id % 40) as i64 * 600_000 + r.below(5_000) as i64),
            status: if r.below(5) == 0 { Status::Error } else { Status::Ok },
            ..span(&trace, &format!("{id}"), (id % 40) as i64 * 600_000, &format!("word{}", r.below(50)), "out")
        };
        match r.below(20) {
            0 => st.delete_trace(&trace).unwrap(),
            1..=2 => st.write_scores([Score::new(&trace, "quality", r.below(10) as f64, op as i64)]).map(drop).unwrap(),
            3..=9 => {
                let old = r.below(5); // most of the time a new version of a span that is there
                st.upsert([s(&mut r, old)]).map(drop).unwrap();
            }
            _ => st.write([s(&mut r, 1_000 + op)]).map(drop).unwrap(),
        }
        if op % 6 == 5 {
            st.commit().unwrap();
            if rests {
                wait_for_a_rest(&st);
            }
            all.push(answers(&st));
        }
    }
    (all, testing::work_now()[3] - before)
}

/// After 15 quiet minutes the facts of the traces are gone, with pieces and without. What comes later to an old trace is
/// planned with the facts of the index: the summaries, the sessions and the sums stay the same.
#[test]
fn a_store_that_rested_answers_like_one_that_did_not() {
    let _one = minute(60_000); // `work_now` is of the process
    for pieces in [true, false] {
        let (busy, few) = old_traces(pieces, false);
        let (rested, many) = old_traces(pieces, true);
        for (n, (a, b)) in busy.iter().zip(&rested).enumerate() {
            assert!(a == b, "pieces {pieces}, commit {n}: other answers after a quiet time\n{a}\n{b}");
        }
        eprintln!("pieces {pieces}: facts read from the span index: {few}, with quiet times {many}");
        assert!(many > few + 200, "the store let the facts go between the commits: {few} and {many} facts read from the index");
    }
}

/// A trace of 300 spans is a big one: its summary moves with each span and is not made again from all of them. After a rest
/// all of it is read from the index. It then gets a span before the first one, a new version of its first span, and a
/// delete with a new start.
#[test]
fn a_big_trace_that_gets_a_span_after_a_rest_is_exact() {
    let _one = minute(60_000); // `work_now` is of the process
    const SPANS: usize = 300;
    let text = "a text that comes many times, word7 ".repeat(40);
    let s = |id: usize, at: i64, cost: f64| Span {
        session_id: Some(format!("s{}", id % 2)),
        user_id: Some("u".into()),
        cost: Some(cost),
        ended_at: Some(at + 10),
        parent_span_id: (id > 0).then(|| "0".to_string()),
        ..span("t0", &id.to_string(), at, &format!("{text}{id}"), "out")
    };
    for pieces in [true, false] {
        let dirs = ["rests", "busy"].map(|n| Dir::new(&format!("big-{pieces}-{n}")));
        let stores = [open_resting(&dirs[0].0, by_hand(pieces), true), open_resting(&dirs[1].0, by_hand(pieces), false)];
        // Commits both, compares them, and gives the summary of the trace. The one that rested read `read` facts or more.
        let commit = |what: &str, read: usize| -> TraceRef {
            let facts = stores.each_ref().map(|st| {
                let before = testing::work_now()[3];
                st.commit().unwrap();
                (testing::work_now()[3] - before) as usize
            });
            assert!(facts[0] >= read && facts[1] == 0, "pieces {pieces}, {what}: facts read from the index: {facts:?}");
            let [rested, busy] = stores.each_ref().map(answers);
            assert!(rested == busy, "pieces {pieces}, {what}: other answers after a rest\n{rested}\n{busy}");
            wait_for_a_rest(&stores[0]);
            stores[0].find_traces(&TraceQuery::default()).unwrap().traces.remove(0)
        };
        let all = |what: &str, f: &dyn Fn(&Store)| (what.to_string(), stores.iter().for_each(f)).0;
        for part in (0..SPANS).collect::<Vec<_>>().chunks(100) {
            all("", &|st| st.write(part.iter().map(|&i| s(i, 1_000 + i as i64, 0.5)).collect::<Vec<_>>()).map(drop).unwrap());
            commit("the first spans", part[0]);
        }
        let what = all("a span before the first one", &|st| st.write([s(SPANS, 500, 0.25)]).map(drop).unwrap());
        let t = commit(&what, SPANS);
        assert_eq!((t.span_count, t.started_at, t.ended_at, t.cost_nanos), (301, 500, Some(1_309), 150_250_000_000), "pieces {pieces}, {what}");
        let what = all("a new version of the root, later than before", &|st| st.upsert([Span { name: "new".into(), ..s(0, 1_400, 1.5) }]).map(drop).unwrap());
        let t = commit(&what, SPANS + 1);
        assert_eq!((t.span_count, t.root_span_id.as_str(), t.ended_at, t.cost_nanos), (301, "0", Some(1_410), 151_250_000_000), "pieces {pieces}, {what}");
        let what = all("a delete and a new start", &|st| {
            st.delete_trace("t0").unwrap();
            st.write([s(7, 9_000, 0.75)]).unwrap();
        });
        let t = commit(&what, SPANS + 1);
        assert_eq!((t.span_count, t.started_at, t.cost_nanos), (1, 9_000, 750_000_000), "pieces {pieces}, {what}");
    }
}

/// The calls of a store that is killed, in parts. A commit comes only where `killed` makes one.
fn part(st: &Store, n: usize) {
    let s = |t: usize, id: &str, at: i64, word: &str| Span {
        session_id: Some(format!("s{}", t % 2)),
        cost: Some(0.5),
        ended_at: Some(at + 7),
        ..span(&format!("t{t}"), id, at, &format!("{} {word}", "a text that comes many times, word7 ".repeat(40)), "out")
    };
    match n {
        0 => (0..5).for_each(|t| st.write(["a", "b", "c"].map(|id| s(t, id, 100 + t as i64, id))).map(drop).unwrap()),
        1 => {
            st.write([s(0, "d", 50, "earlier"), s(6, "a", 60, "a new trace")]).unwrap();
            st.upsert([s(1, "a", 3_600_000, "another hour")]).unwrap();
            st.delete_trace("t2").unwrap();
            st.write_scores([Score::new("t3", "quality", 0.5, 1)]).unwrap();
        }
        _ => {
            st.upsert([s(0, "d", 55, "again"), s(3, "b", 40, "again")]).unwrap();
            st.write([s(2, "z", 70, "after its delete")]).unwrap();
        }
    }
}

/// Where the process is killed: right after a rest that found every write in a commit; after a quiet time with writes in no
/// commit; after a rest and writes in no commit; after a second rest. With the number of the parts that were accepted.
const KILLS: [(&str, usize); 4] = [("committed", 1), ("waiting", 2), ("written", 2), ("again", 3)];

/// The child half of `a_kill_right_after_a_rest_loses_no_accepted_write`: it ends with an abort.
#[test]
fn killed_after_a_rest_child() {
    let Ok(dir) = std::env::var("MAGPIE_QUIET_KILL_DIR") else { return };
    let (kill, pieces) = (std::env::var("MAGPIE_QUIET_KILL").unwrap(), std::env::var("MAGPIE_QUIET_PIECES").unwrap() == "true");
    let st = open_resting(Path::new(&dir), by_hand(pieces), true);
    part(&st, 0);
    st.commit().unwrap();
    if kill == "waiting" {
        part(&st, 1);
        // (With pieces the test sees the rest: the tables go. Without them nothing changes, so it waits for longer. The
        // facts can be gone: on a slow disk a rest comes between the commit and these writes.)
        gets_quiet("a store with writes in no commit", &st);
        std::thread::sleep(Duration::from_millis(100));
        std::process::abort();
    }
    wait_for_a_rest(&st);
    if kill != "committed" {
        part(&st, 1);
    }
    if kill == "again" {
        st.commit().unwrap();
        wait_for_a_rest(&st);
        part(&st, 2);
    }
    std::process::abort();
}

/// A process is killed right after a rest. The open gives every write that was accepted, as a store that had no rest and no
/// kill.
#[test]
fn a_kill_right_after_a_rest_loses_no_accepted_write() {
    let _one = minute(60_000);
    for pieces in [true, false] {
        for (kill, parts) in KILLS {
            let dirs = ["killed", "whole"].map(|n| Dir::new(&format!("{kill}-{pieces}-{n}")));
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "killed_after_a_rest_child", "--nocapture"])
                .envs([("MAGPIE_QUIET_KILL_DIR", dirs[0].0.to_str().unwrap()), ("MAGPIE_QUIET_KILL", kill), ("MAGPIE_QUIET_PIECES", if pieces { "true" } else { "false" })])
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success() && !said.contains("panicked"), "{kill}, pieces {pieces}: the child did not end with its abort: {said}");
            let [killed, whole] = dirs.each_ref().map(|d| open(&d.0, by_hand(pieces), 0));
            for n in 0..parts {
                part(&whole, n);
                whole.commit().unwrap();
            }
            let (a, b) = (answers(&killed), answers(&whole));
            assert!(a == b, "{kill}, pieces {pieces}: the open after the kill gives other answers\n{a}\n{b}");
        }
    }
}
