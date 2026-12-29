//! Gate F of the upgrade design (docs/DESIGN-UPGRADE.md A4, Linear ANU-82): stores of each release format, checked
//! into `testdata/stores/`, and the tests that every later build must pass on them. Made-up data only.
//!
//! Two formats have fixtures: `v14-*` (releases 0.1.0 to 0.4.0) and `v15-*` (release 0.5.0, the tight pack; made by
//! this file at the format step, D-pack-fs-2). The same writes made both, so their expected files are byte for byte
//! the same, but the `format` of `seed.json`. A build of 15 upgrades a `v14` fixture in place at its open (a relink);
//! a build of the test format 16 upgrades both (a rebuild).
//!
//! - `v14-clean`: closed clean.
//! - `v14-damaged`: the same writes, but the process stopped between the two commits of its last commit
//!   (`testing::ABORT_BETWEEN_COMMITS`): the traces index is a commit ahead, the write log holds records that no
//!   commit of the span index holds (spans, scores, a delete by filter that matched nothing), and its last log file
//!   ends in a cut record, as a power cut leaves it.
//! - `v14-newer`: `v14-clean` as a later build would leave it: its record and both commit payloads say 4294967295 (a
//!   number that no build reaches), and its spool holds a file. Every open path must refuse it and change no byte.
//!
//! Next to `clean` and `damaged`: `expected.jsonl` (every live span and score, as `export` and `export_scores` write
//! them, in byte order: a multiset), `expected-traces.jsonl` (`find_traces` with `preview_chars` 200 and 201), and
//! `seed.json`. `testdata/stores/SHA256SUMS`: the hash of every file, so that no fixture changes by accident.
//!
//! The fixtures are made by `make_the_fixtures`, an ignored test of this file, into a NEW folder:
//!
//! ```sh
//! MAGPIE_FIXTURES_OUT=/tmp/stores cargo test --release -p magpiedb --test fixtures make_the_fixtures -- --ignored --exact
//! ```
//!
//! A fixture or an expected answer changes only by a decision in `docs/PLAN.md` (D255): before release 1, when the
//! format number changes (the fixtures are made again, with the new number in their names); after release 1, never.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;

use magpiedb::{
    testing, DeleteTraces, Durability, ExportQuery, Options, Result, Score, ScoreExportQuery, ScoreType, Span, Status, Store, TraceFilter, TraceQuery,
};
use serde_json::{json, Value};
use tantivy::directory::MmapDirectory;

mod folder;
use folder::{changes, copy_dir, files};

/// The fixtures that the maker of this file makes: `testdata/stores/<RELEASE>-<case>`, the format of the release
/// that this source is (a build with the test feature `test-next-format` makes them in its own format, under this
/// name: only their expected files are compared).
const RELEASE: &str = "v15";
/// Every release format with fixtures, the oldest first. A later build must keep all of them.
const RELEASES: [&str; 2] = ["v14", RELEASE];
/// The number in the record and the payloads of `newer`.
const LATER: u64 = u32::MAX as u64;
const T0: i64 = 1_764_000_000_000;
const HOUR: i64 = 3_600_000;
/// The maker fails above this size for one fixture (DESIGN-UPGRADE A4).
const MAX_FIXTURE_BYTES: u64 = 300 << 10;

/// One test of this file at a time: `make` starts a child process, and a child gets a copy of every open file of
/// this process, also of the writer lock of a store that another test has open (`crates/core/AGENTS.md`, "Tests").
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores")
}

fn fixture(case: &str) -> PathBuf {
    fixture_of(RELEASE, case)
}

fn fixture_of(release: &str, case: &str) -> PathBuf {
    root().join(format!("{release}-{case}"))
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("magpie-fixtures-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// In a build of a later format than a fixture has, an open for writing upgrades the fixture in place first
/// (`Upgrade::Auto`): "whatever its upgrade is, with no step of a person". (A store of this build's format: the
/// option does nothing.)
fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, pieces: false, upgrade: magpiedb::Upgrade::Auto, ..Options::default() }
}

// ---------------------------------------------------------------- the writes

/// Article 1 of the Universal Declaration of Human Rights in five scripts, as `tests/languages.rs` has them (the
/// source and its terms are there).
const TEXTS: [&str; 5] = [
    "มนุษย์ทั้งหลายเกิดมามีอิสระและเสมอภาคกันในเกียรติศักด[เกียรติศักดิ์]และสิทธิ ต่างมีเหตุผลและมโนธรรม และควรปฏิบัติต่อกันด้วยเจตนารมณ์แห่งภราดรภาพ",
    "人人生而自由，在尊严和权利上一律平等。他们赋有理性和良心，并应以兄弟关系的精神相对待。",
    "すべての人間は、生まれながらにして自由であり、かつ、尊厳と権利とについて平等である。人間は、理性と良心とを授けられており、互いに同胞の精神をもって行動しなければならない。",
    "모든 인간은 태어날 때부터 자유로우며 그 존엄과 권리에 있어 동등하다. 인간은 천부적으로 이성과 양심을 부여받았으며 서로 형제애의 정신으로 행동하여야 한다.",
    "يولد جميع الناس أحرارًا متساوين في الكرامة والحقوق. وقد وهبوا عقلاً وضميرًا وعليهم أن يعامل بعضهم بعضًا بروح الإخاء.",
];

/// A text of `n` characters that starts with `head` (made-up words after it).
fn long(head: &str, n: usize) -> String {
    let mut s = head.to_string();
    let mut i = 0;
    while s.chars().count() < n {
        s.push_str(&format!(" word{i}"));
        i += 1;
    }
    s.chars().take(n).collect()
}

fn span(t: &str, s: &str, parent: Option<&str>, at: i64, input: &str) -> Span {
    let mut x = Span::new(t, s, if parent.is_none() { "agent_run" } else { "model_generation" }, at);
    x.parent_span_id = parent.map(Into::into);
    x.name = format!("step {s}");
    x.ended_at = Some(at + 40);
    x.input = input.into();
    x.output = format!("answer of {s}");
    x
}

/// A value of `levels` objects, one inside the other.
fn nested(levels: usize) -> Value {
    (0..levels).fold(json!("the bottom"), |v, _| json!({ "in": v }))
}

/// Every write of a fixture, in order. `crash`: the last commit stops between its two commits (the child that
/// makes `damaged`); else the store is closed clean.
fn write_all(st: Store, crash: bool) -> Result<()> {
    // A span with every field of `Span` set, in a trace of a user and a session.
    let mut full = span("t-full", "root", None, T0, &long("every field of a span", 260));
    full.model = Some("model-x".into());
    full.user_id = Some("user-a".into());
    full.session_id = Some("session-1".into());
    full.service = Some("checkout".into());
    full.environment = Some("test".into());
    full.tags = vec!["red".into(), "blue".into()];
    full.input_tokens = 1_000;
    full.output_tokens = 300;
    full.cache_read_tokens = 400;
    full.cache_write_tokens = 100;
    full.reasoning_tokens = 50;
    full.time_to_first_token_ms = Some(12);
    full.cost = Some(0.012_345_678);
    full.input_cost = Some(0.01);
    full.output_cost = Some(0.002_345_678);
    full.status = Status::Error;
    full.error = Some("a made-up error".into());
    full.attributes = Some(json!({"a": 1, "b": [true, null, 2.5], "c": {"d": "e"}}));
    full.events = Some(json!([{"name": "first token", "at": T0 + 12}]));
    let mut child = span("t-full", "child", Some("root"), T0 + 5, "a child");
    child.user_id = Some("user-a".into());
    // A cost above 2 million dollars: its nano-dollars do not come back through a float.
    child.cost = Some(2_500_000.123_456_789);
    st.write(vec![full, child])?;
    // Text of five scripts; inputs longer than 200 characters, so that previews of 200 and 201 differ.
    let langs: Vec<Span> = TEXTS.iter().enumerate().map(|(i, t)| span("t-langs", &format!("s{i}"), (i > 0).then_some("s0"), T0 + HOUR + i as i64, &long(t, 230))).collect();
    st.write(langs)?;
    // A span of 64 levels: the deepest that a span may be (`MAX_JSON_DEPTH`); 65 is refused.
    let mut deep = span("t-deep", "root", None, T0 + 2 * HOUR, "deep");
    deep.attributes = Some(nested(magpiedb::MAX_JSON_DEPTH));
    let mut too_deep = deep.clone();
    too_deep.attributes = Some(nested(magpiedb::MAX_JSON_DEPTH + 1));
    assert!(st.write(vec![too_deep]).is_err(), "a span of 65 levels was taken");
    st.write(vec![deep])?;
    // Copies of one span id with other text: with one start (root A and root B), and with two starts.
    st.write(vec![span("t-copies", "root", None, T0 + 3 * HOUR, &long("copy A, one start", 210))])?;
    st.write(vec![span("t-copies", "root", None, T0 + 3 * HOUR, &long("copy B, one start", 210))])?;
    st.write(vec![span("t-copies", "kid", Some("root"), T0 + 3 * HOUR + 7, &long("copy C, first start", 205))])?;
    st.write(vec![span("t-copies", "kid", Some("root"), T0 + 3 * HOUR + 9, &long("copy D, second start", 205))])?;
    // An upsert: the second version replaces the first.
    st.write(vec![span("t-upsert", "root", None, T0 + 4 * HOUR, "first version")])?;
    st.commit()?;
    st.upsert(vec![span("t-upsert", "root", None, T0 + 4 * HOUR, "second version")])?;
    // Scores on a trace (every field of `Score`), on a span, on a session.
    st.write_scores(vec![
        Score {
            span_id: None,
            session_id: None,
            label: Some("pass".into()),
            source: Some("human".into()),
            comment: Some("a made-up comment".into()),
            score_type: Some(ScoreType::Category),
            author_id: Some("author-1".into()),
            eval_id: Some("eval-1".into()),
            ..Score::new("t-full", "verdict", 1.0, T0 + 100)
        },
        Score { span_id: Some("child".into()), ..Score::new("t-full", "quality", 0.75, T0 + 101) },
        Score { session_id: Some("session-1".into()), ..Score::new("", "session-rating", 4.0, T0 + 102) },
    ])?;
    // A deleted trace that is not purged: its bytes are still in the segment files.
    st.write(vec![span("t-gone", "root", None, T0 + 5 * HOUR, "a trace that is deleted")])?;
    st.commit()?;
    st.delete_trace("t-gone")?;
    st.commit()?;
    // From here on: the end of `damaged`. A delete by user id that matches commits at once (L3).
    st.write(vec![with_user(span("t-user-b", "root", None, T0 + 6 * HOUR, "spans of user b"), "user-b")])?;
    st.write_scores(vec![Score::new("t-user-b", "quality", 0.1, T0 + 103)])?;
    let gone = st.delete_traces(&DeleteTraces::UserId("user-b".into()))?;
    assert_eq!(gone.traces_deleted, 1);
    st.write(vec![span("t-tail", "root", None, T0 + 7 * HOUR, &long("a trace of the tail", 220)), span("t-tail", "kid", Some("root"), T0 + 7 * HOUR + 1, "kid of the tail")])?;
    st.write_scores(vec![Score::new("t-tail", "quality", 0.5, T0 + 104), Score::new("t-full", "verdict", 0.0, T0 + 105)])?;
    // A delete by filter that matches nothing: it commits what came before it, and its own record stays in the tail.
    let none = st.delete_traces(&DeleteTraces::Filter(TraceFilter { service: Some("no-such-service".into()), ..Default::default() }))?;
    assert_eq!(none.traces_deleted, 0);
    // Spans, an upsert and scores after it: in `damaged` the span index holds none of them.
    st.write(vec![span("t-late", "root", None, T0 + 8 * HOUR, &long(TEXTS[1], 240))])?;
    st.upsert(vec![span("t-tail", "kid", Some("root"), T0 + 7 * HOUR + 1, "kid of the tail, replaced")])?;
    st.write_scores(vec![Score::new("t-late", "quality", 0.9, T0 + 106), Score { span_id: Some("kid".into()), ..Score::new("t-tail", "quality", 0.25, T0 + 107) }])?;
    if crash {
        testing::ABORT_BETWEEN_COMMITS.store(true, Relaxed);
        st.commit()?;
        unreachable!("the commit did not stop the process");
    }
    st.close()
}

fn with_user(mut s: Span, user: &str) -> Span {
    s.user_id = Some(user.into());
    s
}

/// The child process that makes `damaged`: it runs only with `MAGPIE_FIXTURE_CHILD` set, and ends by `abort`.
#[test]
fn damaged_child() -> Result<()> {
    let Ok(d) = std::env::var("MAGPIE_FIXTURE_CHILD") else { return Ok(()) };
    magpiedb::testing::GEN_LAYOUT.set(0); // as `make`
    write_all(Store::open(&d, opts())?, true)
}

// ---------------------------------------------------------------- the maker

/// What a store answers, as the expected files hold it: (expected.jsonl, expected-traces.jsonl).
fn answers(st: &Store) -> Result<(String, String)> {
    let mut lines: Vec<String> = Vec::new();
    for chunk in st.export(&ExportQuery::default())?.chain(st.export_scores(&ScoreExportQuery::default())?) {
        lines.extend(chunk?.lines().map(String::from));
    }
    lines.sort();
    let mut traces = String::new();
    for preview in [200, 201] {
        for t in st.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(preview), ..Default::default() })?.traces {
            traces.push_str(&json!({"previewChars": preview, "trace": t}).to_string());
            traces.push('\n');
        }
    }
    Ok((lines.iter().map(|l| format!("{l}\n")).collect(), traces))
}

/// Sets the number of the payload of the last commit of one index.
fn set_payload(meta: &Path, n: u64) {
    let mut m: Value = serde_json::from_slice(&std::fs::read(meta).unwrap()).unwrap();
    let mut p: Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
    p["schema_version"] = n.into();
    m["payload"] = p.to_string().into();
    std::fs::write(meta, serde_json::to_vec(&m).unwrap()).unwrap();
}

fn bytes(d: &Path) -> u64 {
    files(d).values().flatten().map(|b| b.len() as u64).sum()
}

/// Makes the three fixtures in `out` (a new folder), and their expected files.
fn make(out: &Path) -> Result<()> {
    // A fixture is a store as a release makes it: its files in its own folder, also in a run of the suite in the
    // generation layout (MAGPIE_TESTING_GEN_LAYOUT=1).
    magpiedb::testing::GEN_LAYOUT.set(0);
    assert!(!out.exists(), "{} is there: the maker writes only into a new folder", out.display());
    let at = |case: &str| out.join(format!("{RELEASE}-{case}"));
    // clean
    let clean = at("clean");
    write_all(Store::open(&clean, opts())?, false)?;
    // damaged: a child process that stops between the two commits, then a cut record at the end of its last log file
    let damaged = at("damaged");
    let child = Command::new(std::env::current_exe()?)
        .args(["damaged_child", "--exact", "--test-threads=1", "--nocapture"])
        .env("MAGPIE_FIXTURE_CHILD", &damaged)
        .output()?;
    assert!(!child.status.success(), "the child did not stop: {}", String::from_utf8_lossy(&child.stderr));
    let mut logs: Vec<PathBuf> = std::fs::read_dir(magpiedb::testing::live(&damaged).join("wal"))?.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    logs.sort();
    let last = logs.last().expect("a log file");
    let mut cut = std::fs::read(last)?;
    // The head of a record (length 1000, a checksum, a record number) and 10 bytes of its body.
    cut.extend(1000u32.to_le_bytes());
    cut.extend(0u32.to_le_bytes());
    cut.extend(u64::MAX.to_le_bytes());
    cut.extend(b"{\"Spans\":{");
    std::fs::write(last, cut)?;
    // The expected answers: of a copy (an open of the fixture itself would change it).
    for case in ["clean", "damaged"] {
        let copy = dir(&format!("answers-{case}"));
        copy_dir(&at(case), &copy);
        let st = Store::open(&copy, opts())?;
        let (spans, traces) = answers(&st)?;
        st.close()?;
        std::fs::remove_dir_all(&copy)?;
        std::fs::write(at(case).join("expected.jsonl"), spans)?;
        std::fs::write(at(case).join("expected-traces.jsonl"), traces)?;
    }
    // newer: clean, as a later build leaves it
    let newer = at("newer");
    copy_dir(&clean, &newer);
    for f in ["expected.jsonl", "expected-traces.jsonl"] {
        std::fs::remove_file(magpiedb::testing::live(&newer).join(f))?;
    }
    std::fs::write(newer.join("store.json"), format!(r#"{{"format":"magpie-store","compat":{LATER}}}"#))?;
    set_payload(&magpiedb::testing::live(&newer).join("meta.json"), LATER);
    set_payload(&magpiedb::testing::live(&newer).join("traces").join("meta.json"), LATER);
    std::fs::create_dir_all(magpiedb::testing::live(&newer).join("spool"))?;
    std::fs::write(magpiedb::testing::live(&newer).join("spool").join("00000000000000000099.log"), b"spans that a later build had accepted and not committed")?;
    for (case, what) in [
        ("clean", "closed clean"),
        ("damaged", "stopped between the two commits of its last commit, with a tail in the log and a cut record at its end"),
        ("newer", "clean, with the number 4294967295 in its record and both payloads, and a file in its spool"),
    ] {
        let seed = json!({"case": case, "format": RELEASE, "what": what, "maker": "crates/core/tests/fixtures.rs make_the_fixtures"});
        std::fs::write(at(case).join("seed.json"), format!("{seed:#}\n"))?;
        let n = bytes(&at(case));
        assert!(n <= MAX_FIXTURE_BYTES, "{case}: {n} bytes, more than {MAX_FIXTURE_BYTES}");
    }
    // The hash of every file.
    let mut sums = String::new();
    for (p, b) in files(out) {
        if let Some(b) = b {
            sums.push_str(&format!("{}  {}\n", hex(&b), p.display()));
        }
    }
    std::fs::write(out.join("SHA256SUMS"), sums)?;
    Ok(())
}

fn hex(b: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, b).as_ref().iter().map(|x| format!("{x:02x}")).collect()
}

/// The tool: makes the fixtures into `MAGPIE_FIXTURES_OUT`. Not a test.
#[test]
#[ignore]
fn make_the_fixtures() -> Result<()> {
    let _one = one();
    let out = std::env::var("MAGPIE_FIXTURES_OUT").expect("MAGPIE_FIXTURES_OUT=<a new folder>");
    make(Path::new(&out))
}

// ---------------------------------------------------------------- the tests

/// The checked-in fixtures are the ones that were made: every file has the hash of `SHA256SUMS`, and no file is
/// there that it does not list.
#[test]
fn fixtures_are_not_changed() {
    let sums = std::fs::read_to_string(root().join("SHA256SUMS")).expect("testdata/stores/SHA256SUMS");
    let want: BTreeMap<PathBuf, String> = sums.lines().map(|l| {
        let (h, p) = l.split_once("  ").expect("<hash>  <path>");
        (PathBuf::from(p), h.to_string())
    }).collect();
    let mut got: BTreeMap<PathBuf, String> = files(&root()).into_iter().filter_map(|(p, b)| Some((p, hex(&b?)))).collect();
    got.remove(Path::new("SHA256SUMS"));
    got.retain(|p, _| !p.ends_with(".DS_Store"));
    assert_eq!(got, want, "a fixture changed: a fixture is changed only by a decision in docs/PLAN.md (fixtures.rs)");
}

/// The maker makes the expected files that are checked in, byte for byte: the expected answers are what the
/// writes give, and two runs of the maker agree (the stop rule of gate F).
#[test]
fn fixtures_are_what_their_seed_makes() -> Result<()> {
    let _one = one();
    let out = dir("made");
    make(&out)?;
    for case in ["clean", "damaged"] {
        for f in ["expected.jsonl", "expected-traces.jsonl", "seed.json"] {
            let (made, kept) = (std::fs::read(out.join(format!("{RELEASE}-{case}")).join(f))?, std::fs::read(fixture(case).join(f))?);
            assert!(made == kept, "{case}/{f}: the maker gives other bytes than the fixture");
        }
    }
    assert_eq!(std::fs::read(out.join(format!("{RELEASE}-newer")).join("seed.json"))?, std::fs::read(fixture("newer").join("seed.json"))?);
    // The crash changes nothing that was accepted: the two stores give the same answers.
    assert_eq!(std::fs::read(fixture("clean").join("expected.jsonl"))?, std::fs::read(fixture("damaged").join("expected.jsonl"))?);
    assert_eq!(std::fs::read(fixture("clean").join("expected-traces.jsonl"))?, std::fs::read(fixture("damaged").join("expected-traces.jsonl"))?);
    std::fs::remove_dir_all(&out)?;
    Ok(())
}

/// THE TEST THAT EVERY LATER BUILD MUST PASS. Each fixture of the release format, on a copy: a plain open (in a
/// later build: whatever its upgrade is, with no step of a person) gives every expected span and score, and every
/// expected trace with previews of 200 and 201 characters; a read-only open and `open_on` of `clean` too. An
/// expected answer changes only by a decision in `docs/PLAN.md`, never to make this test pass.
#[test]
fn a_later_build_keeps_the_release_fixtures() -> Result<()> {
    let _one = one();
    for (release, case) in RELEASES.iter().flat_map(|r| ["clean", "damaged"].map(|c| (*r, c))) {
        let fixture = fixture_of(release, case);
        let want = (std::fs::read_to_string(fixture.join("expected.jsonl"))?, std::fs::read_to_string(fixture.join("expected-traces.jsonl"))?);
        let copy = dir(&format!("keep-{release}-{case}"));
        copy_dir(&fixture, &copy);
        let st = Store::open(&copy, opts()).unwrap_or_else(|e| panic!("{case}: the fixture of format {release} does not open: {e}. A build must open the fixtures of every release from `door::OLDEST_SOURCE` on, by an upgrade in place if their format is older."));
        let got = answers(&st)?;
        st.close()?;
        assert!(got.0 == want.0, "{release}-{case}: the spans and scores are not the expected ones:\n{}", got.0);
        assert!(got.1 == want.1, "{release}-{case}: the traces are not the expected ones:\n{}", got.1);
        std::fs::remove_dir_all(&copy)?;
        // A read-only open never upgrades: for a fixture of an older format it is `Error::NeedsUpgrade`
        // (`tests/fixtures_more.rs`, `with_never_a_release_fixture_needs_an_upgrade_and_no_byte_changes`).
        if case == "clean" && release == RELEASE && !testing::NEXT_FORMAT {
            let read = dir("keep-clean-read");
            copy_dir(&fixture, &read);
            let folder = |p: PathBuf| MmapDirectory::open(p).unwrap();
            for st in [Store::open(&read, Options { read_only: true, ..opts() })?, Store::open_on(folder(magpiedb::testing::live(&read)), folder(magpiedb::testing::live(&read).join("traces")))?] {
                assert!(answers(&st)? == want, "clean: a read-only open gives other answers");
            }
            std::fs::remove_dir_all(&read)?;
        }
    }
    // The two formats hold the same writes: the same answers.
    for (case, f) in ["clean", "damaged"].into_iter().flat_map(|c| ["expected.jsonl", "expected-traces.jsonl"].map(|f| (c, f))) {
        assert!(std::fs::read(fixture_of("v14", case).join(f))? == std::fs::read(fixture(case).join(f))?, "{case}/{f}: the fixtures of the two formats differ");
    }
    Ok(())
}

/// The fixture of a later build: a writer, a read-only open and `open_on` each refuse it, name both numbers, and
/// change not one byte of the folder (the spool and the write log too).
#[test]
fn every_open_refuses_the_newer_fixture_and_changes_no_byte() -> Result<()> {
    let _one = one();
    for release in RELEASES {
        refuses_the_newer_fixture(release)?;
    }
    Ok(())
}

fn refuses_the_newer_fixture(release: &str) -> Result<()> {
    let copy = dir(&format!("newer-{release}"));
    copy_dir(&fixture_of(release, "newer"), &copy);
    let before = files(&copy);
    assert_eq!(before, files(&fixture_of(release, "newer")), "the copy is not the fixture");
    let folder = |p: PathBuf| MmapDirectory::open(p).unwrap();
    let ways: [(&str, Box<dyn Fn() -> Result<()>>); 5] = [
        ("a writer", Box::new(|| Store::open(&copy, opts()).map(drop))),
        ("a read-only open", Box::new(|| Store::open(&copy, Options { read_only: true, ..opts() }).map(drop))),
        ("open_on", Box::new(|| Store::open_on(folder(magpiedb::testing::live(&copy)), folder(magpiedb::testing::live(&copy).join("traces"))).map(drop))),
        ("open_index of the store folder", Box::new(|| magpiedb::internals::open_index(&copy).map(drop))),
        ("open_index of traces/", Box::new(|| magpiedb::internals::open_index(copy.join("traces")).map(drop))),
    ];
    let mut problems = Vec::new();
    for (how, open) in ways {
        match open() {
            Ok(_) => problems.push(format!("{how} opened it")),
            Err(e) if !e.to_string().contains(&format!("format version {LATER}")) => problems.push(format!("{how}: the error does not name {LATER}: {e}")),
            Err(_) => {}
        }
        let changed = changes(&before, &files(&copy));
        if !changed.is_empty() {
            problems.push(format!("{how} changed the folder: {changed:?}"));
        }
    }
    std::fs::remove_dir_all(&copy)?;
    assert!(problems.is_empty(), "{release}: {}", problems.join("\n"));
    Ok(())
}
