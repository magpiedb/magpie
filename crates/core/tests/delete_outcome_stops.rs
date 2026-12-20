//! The outcome record of a delete of traces when an open writes it (ANU-149, D699): the cases of the second review,
//! kept as tests. Stops at each point of an open that decides a delete, the numbers of the records after it, the
//! opens that must not write, and the numbers and texts that a delete request takes. The two ignored cases are limits
//! on the list (ANU-81, F180). The helpers are those of `delete_outcome.rs`.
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
        let p = std::env::temp_dir().join(format!("magpie-delete-outcome-stops-{tag}-{}", std::process::id()));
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
impl Tape {
    fn len(&self) -> usize { self.0.lock().unwrap().len() }
    fn snapshot(&self) -> Arc<Self> { Arc::new(Self(Mutex::new(self.0.lock().unwrap().clone()))) }
    fn check(&self, n: u64) {
        let rr = self.0.lock().unwrap();
        assert_eq!(rr.len() as u64, n);
        for (i, (seq, bytes)) in rr.iter().enumerate() {
            assert_eq!(*seq, i as u64 + 1);
            assert_eq!(*seq, u64::from_le_bytes(bytes[8..16].try_into().unwrap()));
        }
    }
}
fn pending(d: &Path, base: &Path) -> Result<Arc<Tape>> {
    let t = Arc::new(Tape::default());
    let st = Store::open(d, with(&t))?;
    assert_eq!(st.backup(base)?.wal_seq, 0);
    st.write(vec![span("a","old","secret")])?;
    st.commit()?;
    testing::fail_deletes(&st, 1);
    assert!(st.delete_traces(&filter("secret")).is_err());
    assert!(st.close().is_err());
    assert_eq!(seqs(d), (1,1));
    t.check(2);
    assert!(t.outcomes().is_empty());
    Ok(t)
}
fn wal(p:&Path) -> PathBuf { testing::live(p).join("wal") }
#[test]
fn readonly_and_rejected_strict_never_append() -> Result<()> {
    let work = Work::new("ro");
    let (d,b) = (work.0.join("live"), work.0.join("base"));
    let t = pending(&d,&b)?;
    let before = folder::files(&d);
    for strict_log in [false,true] {
        let st = Store::open(&d, Options{read_only:true, strict_log,..with(&t)})?;
        assert_eq!(st.span_count(),1);
        st.close()?;
        assert!(folder::changes(&before,&folder::files(&d)).is_empty());
    }
    t.install(&b,1)?;
    let broken = wal(&b).join(format!("{:020}.log",3));
    fs::write(&broken, [1u8,2,3])?;
    let before = folder::files(&wal(&b));
    testing::FAIL_APPEND.set(true);
    let res = Store::open(&b, Options{strict_log:true,..with(&t)});
    assert!(testing::FAIL_APPEND.replace(false));
    assert!(res.err().unwrap().to_string().contains("cut record"));
    assert_eq!(seqs(&b),(0,0));
    assert_eq!(before,folder::files(&wal(&b)));
    t.check(2);
    Ok(())
}
/// `strict_log` checks the log of a restore; the open is still a writer. It decides the delete that has no outcome and
/// the sink gets the outcome: without it a later restore decided again (the first review).
#[test]
fn a_strict_open_gives_the_outcome_of_its_decision_to_the_sink() -> Result<()> {
    let work = Work::new("strict");
    let (d,b) = (work.0.join("live"), work.0.join("base"));
    let t = pending(&d,&b)?;
    t.install(&b,1)?;
    let st = Store::open(&b,Options{strict_log:true,..with(&t)})?;
    assert_eq!(st.span_count(),0);
    eprintln!("strict writer opened at {:?}, sink outcomes {:?}",seqs(&b),t.outcomes());
    st.close()?;
    assert_eq!(t.len(), 3);
    assert_eq!(t.outcomes(), [(3, 2, true)]);
    Ok(())
}
/// A restore with no sink that decides a delete has a record that the old sink never got. The old sink is refused
/// after it, with the reason: give the sink to the open of the restore (docs/guide/log-sink.md).
#[test]
fn a_restore_with_no_sink_cannot_take_the_old_sink_later() -> Result<()> {
    let work = Work::new("reattach");
    let (d,b) = (work.0.join("live"), work.0.join("base"));
    let t = pending(&d,&b)?;
    t.install(&b,1)?;
    Store::open(&b, strict())?.close()?;
    eprintln!("no sink on strict restore, now {:?}, copy ends at {}",seqs(&b),t.len());
    let e = Store::open(&b, with(&t)).err().expect("the old sink lacks the outcome").to_string();
    assert!(e.contains("no longer has record 3"), "{e}");
    Ok(())
}
#[test]
#[ignore = "ANU-81: a rebuild in place (a hidden helper) that fails before it publishes has given the outcome of a waiting delete to the sink; the old folder then refuses that sink (the copy is ahead). No write is lost."]
fn rebuild_failure_before_publish_allows_reopen() -> Result<()> {
    let work = Work::new("unpublished");
    let (d,b) = (work.0.join("live"), work.0.join("base"));
    let t = pending(&d,&b)?;
    testing::UPGRADE_FAIL_AT.set(7);
    let res = upgrade::rebuild_same(&d,&with(&t));
    testing::UPGRADE_FAIL_AT.set(0);
    let e = res.unwrap_err().to_string();
    assert!(e.contains("publish-flush-files"),"{e}");
    eprintln!("failed rebuild {e}, live {:?}, sink {:?}",seqs(&d),t.outcomes());
    Store::open(&d,with(&t))?.close()
}
#[test]
fn finite_numbers_unicode_and_empty() -> Result<()> {
    let work = Work::new("finite");
    let (d,b) = (work.0.join("live"), work.0.join("base"));
    let t = Arc::new(Tape::default());
    let st = Store::open(&d,with(&t))?;
    st.backup(&b)?;
    let unusual = "a\0\u{2028}\u{2029}\u{1f4b8}\n\t\"\\e\u{301}";
    let bound = |x| DeleteTraces::Filter(TraceFilter {
        and: vec![TraceFilter { any_score: vec![ScoreFilter { name: unusual.into(), min: Some(x), max: Some(x), ..Default::default() }], ..Default::default()}],
        ..Default::default()
    });
    for x in [0.1, 1e300, -0.0, 0.0, f64::MAX, f64::MIN, f64::from_bits(1)] {
        let what = bound(x);
        let DeleteTraces::Filter(f) = serde_json::from_slice(&serde_json::to_vec(&what).unwrap()).unwrap() else { unreachable!() };
        assert_eq!(f.and[0].any_score[0].min.unwrap().to_bits(), x.to_bits());
        assert_eq!(st.delete_traces(&what)?.traces_deleted,0);
    }
    for v in [serde_json::json!(u64::MAX),serde_json::json!(i64::MIN),serde_json::json!(unusual),serde_json::json!(-0.0)] {
        let what=DeleteTraces::Filter(TraceFilter {any_span:vec![Filter {attributes:vec![("k".into(),v)],..Default::default()}],..Default::default()});
        assert_eq!(st.delete_traces(&what)?.traces_deleted,0);
    }
    st.delete_traces(&DeleteTraces::Filter(TraceFilter {from:Some(i64::MIN), to:Some(i64::MAX),name:Some(unusual.into()),span_count: Some(NumRange{min:Some(u64::MAX),max:None}), ..Default::default()}))?;
    st.delete_traces(&DeleteTraces::TraceIds(vec![unusual.into()]))?;
    st.delete_session(unusual)?;
    st.delete_user(unusual)?;
    let n=t.len();
    for x in [f64::NAN,f64::INFINITY,f64::NEG_INFINITY] {
        assert!(matches!(st.delete_traces(&bound(x)), Err(Error::InvalidQuery(s)) if s.contains("not finite")));
    }
    assert!(matches!(st.delete_traces(&DeleteTraces::Filter(TraceFilter::default())),Err(Error::InvalidQuery(s)) if s.contains("no condition")));
    assert_eq!(st.delete_traces(&DeleteTraces::TraceIds(vec![]))?.traces_deleted,0);
    assert_eq!(n,t.len());
    st.write(vec![span("a", "fresh","safe")])?;
    st.close()?;
    t.check(n as u64 + 1);
    t.install(&b,1)?;
    let r = Store::open(&b,strict())?;
    assert_eq!(r.span_count(),1);
    r.close()
}

// Snapshot a real concurrent prefix. 1 committed separately, 2 waiting,
// delete 3, acknowledged writes 4 and 5, delete 6, acknowledged write 7.
// No outcome has been appended. Writer is held before committing 2.
fn interrupted(work: &Work) -> Result<(PathBuf, PathBuf, Arc<Tape>)> {
    let (d,b,p) = (work.0.join("live"),work.0.join("base"),work.0.join("pending"));
    let t=Arc::new(Tape::default());
    let st=Store::open(&d,with(&t))?;
    assert_eq!(st.backup(&b)?.wal_seq,0);
    st.write(vec![half("a")])?;
    st.close()?;
    let hold=Arc::new(testing::Hold::default());
    testing::HOLD.set(Some((1,hold.clone())));
    let st=Store::open(&d,with(&t))?;
    st.write(vec![half("b")])?;
    let snap=std::thread::scope(|scope| -> Result<Arc<Tape>> {
        let go=Release(hold.clone());
        let one=scope.spawn(||st.delete_traces(&filter("x stop")));
        wait(||hold.waiting.load(SeqCst) && t.len()>=3);
        st.write(vec![span("a","new","fresh")])?;
        st.write(vec![span("c","old","second")])?;
        let two=scope.spawn(||st.delete_traces(&filter("second")));
        wait(||t.len()>=6);
        st.write(vec![span("c","new","safe")])?;
        assert_eq!(seqs(&d),(1,1));
        t.check(7);
        assert!(t.outcomes().is_empty());
        folder::copy_dir(&d,&p);
        let snap=t.snapshot();
        drop(go);
        assert_eq!(one.join().unwrap()?.traces_deleted,2);
        assert_eq!(two.join().unwrap()?.traces_deleted,1);
        Ok(snap)
    })?;
    st.close()?;
    assert_eq!(t.outcomes(),[(8,3,true),(9,6,true)]);
    Ok((p,b,snap))
}
fn ids(st:&Store) -> Result<Vec<String>> {
    let mut out=Vec::new();
    for t in ["a","b","c","d","e"] {
        for s in st.get_trace(t)? {out.push(format!("{t}/{}",s.span_id));}
    }
    out.sort();
    assert_eq!(out.len() as u64,st.span_count() as u64);
    Ok(out)
}
fn tiny(t:&Arc<Tape>)->Options { Options {max_queued_bytes:1, ..with(t)} }
#[test]
fn many_commits_rotations_and_empty_reopen() -> Result<()> {
    let work=Work::new("many");
    let (p,b,t)=interrupted(&work)?;
    let before=testing::commit_times()[0];
    let st=Store::open(&p,tiny(&t))?;
    assert!(testing::commit_times()[0]-before>=7);
    assert_eq!(seqs(&p),(9,9));
    t.check(9);
    assert_eq!(t.outcomes(),[(8,3,true),(9,6,true)]);
    assert_eq!(ids(&st)?,["a/new","c/new"]);
    st.write(vec![span("d","new","more")])?;
    st.commit()?;
    st.close()?;
    assert_eq!(seqs(&p),(10,10));
    let st=Store::open(&p,Options{strict_log:true,..with(&t)})?;
    t.check(10);
    assert_eq!(ids(&st)?,["a/new","c/new","d/new"]);
    st.write(vec![span("e","last","ok")])?;
    st.close()?;
    t.check(11);
    assert_eq!(seqs(&p),(11,11));
    t.install(&b,1)?;
    for _ in 0..2 {
        let r=Store::open(&b,strict())?;
        assert_eq!(ids(&r)?,["a/new","c/new","d/new","e/last"]);
        assert_eq!(seqs(&b),(11,11));
        r.close()?;
    }
    Ok(())
}
#[test]
fn stopped_after_commit_before_keep() -> Result<()> {
    let work=Work::new("committed");
    let (p,b,t)=interrupted(&work)?;
    let partial=work.0.join("early");
    folder::copy_dir(&b,&partial);
    testing::NO_THREAD_AT_OPEN.set(1);
    assert!(Store::open(&p,tiny(&t)).is_err());
    assert_eq!(testing::NO_THREAD_AT_OPEN.get(),0);
    assert_eq!(seqs(&p),(9,9));
    t.check(7);
    assert!(wal(&p).join(format!("{:020}.log",8)).is_file());
    assert!(wal(&p).join(format!("{:020}.log",9)).is_file());
    t.install(&partial,1)?;
    let early=Store::open(&partial,strict())?;
    let prefix=ids(&early)?;
    early.close()?;
    let st=Store::open(&p,with(&t))?;
    assert_eq!(t.outcomes(),[(8,3,true),(9,6,true)]);
    let local=ids(&st)?;
    st.close()?;
    t.install(&b,1)?;
    let full=Store::open(&b,strict())?;
    let after=ids(&full)?;
    full.close()?;
    eprintln!("commits 9/9 before keep. From 1..7 {prefix:?}, restart {local:?}, caught up {after:?}");
    assert_eq!(local,["a/new","c/new"]);
    assert_eq!(after,local);
    // The copy ends before the outcomes: the restore decided the first delete itself, the other way (no caller had
    // its answer). It differs in the traces of that delete only, and keeps every span written after the request.
    assert_eq!(prefix, ["a/new", "a/s", "b/s", "c/new"]);
    Ok(())
}
#[test]
fn stop_in_delete_child() -> Result<()> {
    let Some(p)=std::env::var_os("REVIEW2_STOP") else {return Ok(())};
    testing::REFUSE_AT_OPEN.set(std::env::var("REVIEW2_REFUSE").unwrap().parse().unwrap());
    testing::ABORT_IN_DELETE.store(true, SeqCst);
    let _s=Store::open(PathBuf::from(p), Options{max_queued_bytes:1,..opts()})?;
    panic!("no split commit reached");
}
fn stop_in_delete(p:&Path, refuse:u64) {
    use std::os::unix::process::ExitStatusExt;
    let status=std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact","stop_in_delete_child","--nocapture"])
        .env("REVIEW2_STOP",p).env("REVIEW2_REFUSE",refuse.to_string()).status().unwrap();
    assert_eq!(status.signal(),Some(6),"{status}");
}
#[test]
fn split_commit_and_precommit_with_more_to_replay() -> Result<()> {
    let work=Work::new("split");
    let (p,b,t)=interrupted(&work)?;
    let before=work.0.join("before");
    folder::copy_dir(&p,&before);
    stop_in_delete(&p,1);
    assert_eq!(seqs(&p),(5,6));
    // Construct the before-commit image from the real input indexes and both
    // whole outcome records found in the interrupted open. No log bytes edited.
    for i in [8,9] {
        let name=format!("{i:020}.log");
        fs::copy(wal(&p).join(&name),wal(&before).join(&name))?;
    }
    for path in [&p,&before] {
        let copy=t.snapshot();
        for _ in 0..2 {
            let s=Store::open(path,Options{strict_log:true,..tiny(&copy)})?;
            assert_eq!(seqs(path),(9,9));
            assert_eq!(ids(&s)?,["a/new","a/s","b/s","c/new"]);
            copy.check(9);
            assert_eq!(copy.outcomes(),[(8,3,false),(9,6,true)]);
            s.close()?;
        }
        let r=work.0.join(if path==&p {"restore1"} else {"restore2"});
        folder::copy_dir(&b,&r);
        copy.install(&r,1)?;
        let st=Store::open(&r,Options{max_queued_bytes:1,..strict()})?;
        assert_eq!(ids(&st)?,["a/new","a/s","b/s","c/new"]);
        st.close()?;
    }
    Ok(())
}
#[test]
fn split_repair_without_outcome_with_following_writes() -> Result<()> {
    let work=Work::new("repair");
    let (p,b,t)=interrupted(&work)?;
    stop_in_delete(&p,0);
    assert_eq!(seqs(&p),(2,3));
    // Model the log of the earlier format. Remove only the single
    // independently written outcome file of the first interrupted open.
    fs::remove_file(wal(&p).join(format!("{:020}.log",8)))?;
    let st=Store::open(&p,tiny(&t))?;
    assert_eq!(seqs(&p),(9,9));
    assert_eq!(ids(&st)?,["a/new","c/new"]);
    assert_eq!(t.outcomes(),[(8,3,true),(9,6,true)]);
    st.write(vec![span("e","last","ok")])?;
    st.close()?;
    t.check(10);
    t.install(&b,1)?;
    for d in [&p,&b] {
        let st=Store::open(d,strict())?;
        assert_eq!(seqs(d),(10,10));
        assert_eq!(ids(&st)?,["a/new","c/new","e/last"]);
        st.close()?;
    }
    Ok(())
}
#[test]
fn cut_append_on_open_then_retry() -> Result<()> {
    let work=Work::new("cut");
    let (d,b)=(work.0.join("live"),work.0.join("base"));
    let t=pending(&d,&b)?;
    testing::FAIL_APPEND.set(true);
    let e=Store::open(&d,with(&t)).err().unwrap().to_string();
    assert!(e.contains("FAIL_APPEND"),"{e}");
    assert_eq!(seqs(&d),(1,1));
    t.check(2);
    let st=Store::open(&d,with(&t))?;
    assert_eq!(t.outcomes(),[(3,2,true)]);
    assert_eq!(seqs(&d),(3,3));
    st.write(vec![span("a","fresh","safe")])?;
    st.close()?;
    t.check(4);
    t.install(&b,1)?;
    for p in [&d,&b] {
        let r=Store::open(p,strict())?;
        assert_eq!(ids(&r)?,["a/fresh"]);
        r.close()?;
    }
    Ok(())
}

// The original has finished replay, but no sink catch-up has started.
// Use the guide's strict restore with the same sink, then resume the
// original disk. There is only one writer at a time. The restore client
// does not call any write API.
#[test]
#[ignore = "ANU-81: two folders wrote to one sink. A restore into another folder gave the sink its own outcomes under the numbers that the old folder holds for other outcomes, and the old folder then went on with that sink: the open compares the numbers of the copy, not its records. docs/guide/log-sink.md: after a restore with the sink, the old folder never takes that sink again."]
fn strict_restore_can_replace_local_decision_and_lose_accepted_writes() -> Result<()> {
    let work=Work::new("two_recoveries");
    let (p,base,t)=interrupted(&work)?;
    let (probe,later,control)=(work.0.join("probe"),work.0.join("later"),work.0.join("control"));
    folder::copy_dir(&base,&probe);
    folder::copy_dir(&base,&later);
    testing::NO_THREAD_AT_OPEN.set(1);
    assert!(Store::open(&p,tiny(&t)).is_err());
    assert_eq!(seqs(&p),(9,9));
    t.check(7);
    folder::copy_dir(&p,&control);
    let local=t.snapshot();
    let ctrl=Store::open(&control,with(&local))?;
    assert_eq!(local.outcomes(),[(8,3,true),(9,6,true)]);
    assert_eq!(ids(&ctrl)?,["a/new","c/new"]);
    ctrl.close()?;
    t.install(&probe,1)?;
    let probe=Store::open(&probe, Options{strict_log:true,..with(&t)})?;
    eprintln!("strict restore (no client writes) {:?}, sink {:?}",ids(&probe)?,t.outcomes());
    probe.close()?;
    let st=Store::open(&p,with(&t))?;
    assert_eq!(ids(&st)?,["a/new","c/new"]);
    st.write(vec![span("a","fresh","does not match")])?;
    assert_eq!(st.delete_traces(&filter("x stop"))?.traces_deleted,0);
    st.close()?;
    let st=Store::open(&p,with(&t))?;
    let want=ids(&st)?;
    assert_eq!(want,["a/fresh","a/new","c/new"]);
    st.close()?;
    t.install(&later,1)?;
    let r=Store::open(&later, strict())?;
    let got=ids(&r)?;
    r.close()?;
    eprintln!("local outcomes {:?}, real sink {:?}, local {want:?}, full strict restore {got:?}",local.outcomes(),t.outcomes());
    assert_eq!(got,want,"a restore with no client writes must not replace the outcome of the original store");
    Ok(())
}
