//! The outcome record of a delete of traces (ANU-149, D699): cases of the review, kept as tests. The cases with the
//! real word limit and a restore are in `tests/refused_delete.rs` (section "a restore from a copy of the log").
mod folder;
use magpiedb::*;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{atomic::Ordering::SeqCst, Arc, Mutex},
    time::{Duration, Instant},
};

struct Work(PathBuf);
impl Work {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("magpie-review-anu149-{tag}-{}", std::process::id()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[derive(Default)]
struct Tape(Mutex<Vec<(u64, Vec<u8>)>>);
impl LogSink for Tape {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(self.0.lock().unwrap().last().map_or(SinkHolds::Nothing, |r| SinkHolds::UpTo(r.0)))
    }
    fn keep(&self, _: u64, _: u64, rr: &LogRecords<'_>) -> std::io::Result<()> {
        let mut v = self.0.lock().unwrap();
        for r in rr.iter() {
            if let Some((last, _)) = v.last() {
                assert_eq!(last + 1, r.seq());
            }
            v.push((r.seq(), r.blocks().flatten().copied().collect()));
        }
        Ok(())
    }
}
impl Tape {
    fn install(&self, to: &Path, first: u64) -> Result<()> {
        let wal = testing::live(to).join("wal");
        fs::create_dir_all(&wal)?;
        for (seq, bytes) in self.0.lock().unwrap().iter().filter(|r| r.0 >= first) {
            fs::write(wal.join(format!("{seq:020}.log")), bytes)?;
        }
        Ok(())
    }
    fn outcomes(&self) -> Vec<(u64, u64, bool)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(seq, bytes)| {
                let json = serde_json::from_slice::<serde_json::Value>(&bytes[16..]).unwrap();
                let ans = json.get("DeleteOutcome")?;
                Some((*seq, ans["of"].as_u64().unwrap(), ans["ran"].as_bool().unwrap()))
            })
            .collect()
    }
}
fn opts() -> Options {
    Options {
        pieces: false,
        max_queued_bytes: 1 << 20,
        durability: Durability::Disk,
        commit_interval: None,
        ..Default::default()
    }
}
fn with(tape: &Arc<Tape>) -> Options {
    Options {
        log_sink: Some(tape.clone()),
        ..opts()
    }
}
fn strict() -> Options {
    Options {
        strict_log: true,
        ..opts()
    }
}
fn span(t: &str, id: &str, input: &str) -> Span {
    let mut s = Span::new(t, id, "model_generation", 1000);
    s.input = input.into();
    s
}
fn half(t: &str) -> Span {
    let mut input: String = (0..8500).map(|i| format!("{t}{i}x ")).collect();
    input.push_str("stop");
    span(t, "s", &input)
}
fn filter(needle: &str) -> DeleteTraces {
    DeleteTraces::Filter(TraceFilter {
        any_span: vec![Filter {
            text: Some(Text::contains(needle)),
            ..Default::default()
        }],
        ..Default::default()
    })
}
fn wait(mut f: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < until, "the requested point was not reached");
        std::thread::sleep(Duration::from_millis(2));
    }
}
struct Release(Arc<testing::Hold>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release.store(true, SeqCst);
    }
}
fn seqs(d: &Path) -> (u64, u64) {
    let at = |p: &str| {
        let m: serde_json::Value = serde_json::from_slice(&fs::read(testing::live(d).join(p)).unwrap()).unwrap();
        let p: serde_json::Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
        p["wal_seq"].as_u64().unwrap()
    };
    (at("meta.json"), at("traces/meta.json"))
}

/// An outcome that is not the next record after its delete: the writer waits before the delete (`hold_between_commits`),
/// a write to the same trace comes into the log behind the delete, and the outcome comes after it. Then a stop
/// between the two commits of the delete (a copy of the folder there). `repair` alone, the stopped copy, a restore
/// from the first backup, and one from a backup made in the middle with a new sink: each ends with the new span
/// alone, at commit 4. The new sink gets records 3 and 4 byte for byte.
#[test]
fn separated_outcome_repair_backup_and_new_sink() -> Result<()> {
    let work = Work::new("apart");
    let (live, stopped, mid, base) = (work.0.join("live"), work.0.join("stopped"), work.0.join("mid"), work.0.join("base"));
    let tape = Arc::new(Tape::default());
    let st = Store::open(&live, with(&tape))?;
    assert_eq!(st.backup(&base)?.wal_seq, 0);
    st.write(vec![span("a", "old", "obsolete")])?;
    let before = Arc::new(testing::Hold::default());
    let during = Arc::new(testing::Hold::default());
    testing::hold_between_commits(&st, before.clone());
    std::thread::scope(|scope| -> Result<()> {
        let b = Release(before.clone());
        let d = Release(during.clone());
        let call = scope.spawn(|| st.delete_traces(&filter("obsolete")));
        wait(|| before.waiting.load(SeqCst));
        st.write(vec![span("a", "new", "retained")])?;
        testing::hold_between_commits(&st, during.clone());
        drop(b);
        wait(|| during.waiting.load(SeqCst) && tape.0.lock().unwrap().len() == 4);
        assert_eq!(seqs(&live), (1, 2));
        folder::copy_dir(&live, &stopped);
        drop(d);
        assert_eq!(call.join().unwrap()?.traces_deleted, 1);
        Ok(())
    })?;
    assert_eq!(tape.outcomes(), [(4, 2, true)]);
    assert_eq!(backup(&live, &mid)?.wal_seq, 2);
    st.close()?;
    assert_eq!(seqs(&live), (4, 4));
    internals::repair(&stopped, &opts())?;
    assert_eq!(seqs(&stopped), (2, 2));
    tape.install(&base, 1)?;
    tape.install(&mid, 3)?;
    let late = Arc::new(Tape::default());
    for path in [&stopped, &base, &mid] {
        let src = if path == &mid {
            Options {
                strict_log: true,
                ..with(&late)
            }
        } else {
            strict()
        };
        let r = Store::open(path, src)?;
        assert_eq!(r.span_count(), 1);
        assert_eq!(r.get_trace("a")?[0].span_id, "new");
        assert_eq!(seqs(path), (4, 4));
        r.close()?;
    }
    assert_eq!(*late.0.lock().unwrap(), tape.0.lock().unwrap()[2..]);
    Ok(())
}

/// Two deletes by filter in one log, one refused by the real limit and one that ran, then an upgrade that writes the
/// tail again. A restore on smaller segments keeps both traces of the refusal and removes the third. The upgrade
/// keeps each outcome and its number, writes each delete as a delete of no ids, and the next record is 9.
#[test]
fn two_filter_decisions_and_upgrade() -> Result<()> {
    let work = Work::new("multiple");
    let (live, base, rewritten) = (work.0.join("live"), work.0.join("base"), work.0.join("rewritten"));
    let tape = Arc::new(Tape::default());
    let st = Store::open(&live, with(&tape))?;
    assert_eq!(st.backup(&base)?.wal_seq, 0);
    st.write(vec![half("a")])?;
    st.write(vec![half("b")])?;
    let refused = st.delete_traces(&filter("x stop")).unwrap_err().to_string();
    assert!(refused.contains("16384"));
    st.write(vec![span("c", "s", "lone")])?;
    assert_eq!(st.delete_traces(&filter("lone"))?.traces_deleted, 1);
    st.write(vec![span("d", "s", "other")])?;
    st.close()?;
    assert_eq!(tape.outcomes(), [(4, 3, false), (7, 6, true)]);
    tape.install(&base, 1)?;
    folder::copy_dir(&base, &rewritten);
    let r = Store::open(
        &base,
        Options {
            max_queued_bytes: 40 << 10,
            ..strict()
        },
    )?;
    assert_eq!(r.span_count(), 3);
    assert_eq!(r.get_trace("c")?.len(), 0);
    assert_eq!(
        r.count(&Filter {
            text: Some(Text::contains("x stop")),
            ..Default::default()
        })?,
        2
    );
    r.close()?;
    testing::QUERIES_CHANGE.set(true);
    let report = upgrade::rebuild_same(&rewritten, &strict());
    testing::QUERIES_CHANGE.set(false);
    let report = report?;
    assert_eq!((report.tail_records, report.deletes_by_filter, report.deletes_not_run), (8, 2, 2));
    assert_eq!(seqs(&rewritten), (8, 8));
    let u = Store::open(&rewritten, strict())?;
    assert_eq!(u.span_count(), 4);
    assert_eq!(u.get_trace("c")?.len(), 1);
    u.write(vec![span("e", "s", "later")])?;
    u.close()?;
    assert_eq!(seqs(&rewritten), (9, 9));
    Ok(())
}

#[derive(Default)]
struct Capped(Mutex<Vec<(usize, u64)>>);
impl LogSink for Capped {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(SinkHolds::Nothing)
    }
    fn ready_at(&self) -> Option<Instant> {
        Some(Instant::now() + Duration::from_millis(150))
    }
    fn keep(&self, _: u64, _: u64, r: &LogRecords<'_>) -> std::io::Result<()> {
        self.0.lock().unwrap().push((r.iter().count(), r.bytes()));
        Ok(())
    }
}

/// OPEN, in the backlog (not ANU-149): the outcome record is not counted in the room of the log sink
/// (`max_sink_bytes`): one delete gave the sink two records of 94 bytes in one call with a limit of 64.
#[test]
#[ignore = "OPEN: the outcome record is not counted in max_sink_bytes (backlog)"]
fn the_sink_limit_also_applies_to_outcomes() -> Result<()> {
    let work = Work::new("limit");
    let sink = Arc::new(Capped::default());
    let st = Store::open(
        &work.0,
        Options {
            max_sink_bytes: 64,
            log_sink: Some(sink.clone()),
            ..opts()
        },
    )?;
    st.delete_user("u")?;
    st.close()?;
    let calls = sink.0.lock().unwrap();
    assert!(
        calls.iter().all(|&(count, n)| count == 1 || n <= 64),
        "max_sink_bytes=64, got {calls:?} (count, bytes)"
    );
    Ok(())
}

struct FailOutcome {
    kept: Tape,
    gate: Arc<testing::Hold>,
}
impl LogSink for FailOutcome {
    fn start(&self) -> std::io::Result<SinkHolds> {
        self.kept.start()
    }
    fn keep(&self, first: u64, last: u64, r: &LogRecords<'_>) -> std::io::Result<()> {
        if first == 3 && !self.gate.release.load(SeqCst) {
            self.gate.waiting.store(true, SeqCst);
            wait(|| self.gate.release.load(SeqCst));
            return Err(std::io::Error::other("did not keep the outcome"));
        }
        self.kept.keep(first, last, r)
    }
}
/// A refusal waits for its outcome in the sink: the sink holds the outcome back, and a commit that another call asks
/// for does not answer the delete. When `keep` then fails, the caller gets that error, not the refusal. The next open
/// gives the sink the outcome, and a restore keeps both spans.
#[test]
fn a_refusal_waits_for_its_outcome_and_reports_its_sink_error() -> Result<()> {
    let work = Work::new("ack");
    let (live, base) = (work.0.join("live"), work.0.join("base"));
    let before = Arc::new(testing::Hold::default());
    let gate = Arc::new(testing::Hold::default());
    let sink = Arc::new(FailOutcome {
        kept: Tape::default(),
        gate: gate.clone(),
    });
    let cfg = Options {
        log_sink: Some(sink.clone()),
        ..opts()
    };
    let st = Store::open(&live, cfg.clone())?;
    st.backup(&base)?;
    st.close()?;
    testing::HOLD.set(Some((1, before.clone())));
    let st = Store::open(&live, cfg.clone())?;
    st.write(vec![half("a"), half("b")])?;
    std::thread::scope(|scope| {
        let b = Release(before.clone());
        let g = Release(gate.clone());
        let call = scope.spawn(|| st.delete_traces(&filter("x stop")));
        wait(|| before.waiting.load(SeqCst) && sink.kept.0.lock().unwrap().len() == 2);
        drop(b);
        wait(|| gate.waiting.load(SeqCst) && seqs(&live) == (3, 3));
        st.commit().unwrap();
        assert!(!call.is_finished());
        drop(g);
        let e = call.join().unwrap().unwrap_err();
        assert!(
            matches!(e, Error::Io(_)) && e.to_string().contains("did not keep the outcome"),
            "{e:?}"
        );
    });
    assert!(st.close().is_err());
    let st = Store::open(&live, cfg)?;
    assert_eq!(st.span_count(), 2);
    st.close()?;
    assert_eq!(sink.kept.outcomes(), [(3, 2, false)]);
    sink.kept.install(&base, 1)?;
    let r = Store::open(&base, strict())?;
    assert_eq!(r.span_count(), 2);
    r.close()
}

/// An append of the outcome that stops halfway (`testing::FAIL_APPEND`, set on the writer thread by the callback of the
/// retention drop): the call gets the error, the store fails and takes no write. The next open applies the delete
/// (it has no outcome: the cut record ends its file), decides it, and appends its outcome as record 4 (the review of
/// ANU-149: every decision is in the log before a commit holds it). The sink gets it, then the next write.
#[test]
fn partial_append_of_the_outcome_stops_the_writer() -> Result<()> {
    let work = Work::new("partial");
    let tape = Arc::new(Tape::default());
    let st = Store::open(&work.0, with(&tape))?;
    let mut current = span("current", "s", "match");
    current.started_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    st.write(vec![span("expired", "s", "old"), current])?;
    st.close()?;
    let (sent, ready) = std::sync::mpsc::channel();
    let callback = OnRetentionDrop::new(move |_| {
        testing::FAIL_APPEND.set(true);
        sent.send(()).unwrap();
    });
    let st = Store::open(
        &work.0,
        Options {
            retention: Some(Duration::from_secs(3600)),
            on_retention_drop: Some(callback),
            ..with(&tape)
        },
    )?;
    ready.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(seqs(&work.0), (2, 2));
    let err = st.delete_traces(&filter("match")).unwrap_err();
    assert!(matches!(err, Error::Io(_)) && err.to_string().contains("FAIL_APPEND"), "{err:?}");
    assert!(matches!(st.health(), Health::Failed(_)));
    assert!(st.write(vec![span("no", "s", "not accepted")]).is_err());
    assert!(st.close().is_err());
    assert_eq!(tape.0.lock().unwrap().len(), 3);
    let r = Store::open(&work.0, with(&tape))?;
    assert_eq!(r.span_count(), 0);
    assert_eq!(seqs(&work.0), (4, 4));
    assert_eq!(tape.outcomes(), [(4, 3, true)]);
    r.write(vec![span("yes", "s", "accepted")])?;
    r.close()?;
    assert_eq!(seqs(&work.0), (5, 5));
    assert_eq!(tape.0.lock().unwrap().len(), 5);
    Ok(())
}
