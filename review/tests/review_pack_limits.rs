//! What a store with packs does today where a later gate is not built yet (review of gate 3). Each test prints what
//! happens next to the control; none of them can be reached with a public option (only the test publish makes a pack).
#![cfg(feature = "test-next-format")]
use magpiedb::*;

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Os, ..Default::default() }
}

fn dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("rev-lim-{}-{tag}", std::process::id()))
}

fn two(tag: &str) -> [Store; 2] {
    ["p", "c"].map(|n| {
        let st = Store::open(dir(&format!("{tag}-{n}")), opts()).unwrap();
        for t in 0..4i64 {
            let mut s = Span::new(format!("t{t}"), "a", "agent", t * 10);
            s.input = if t < 3 { "please keep this run".into() } else { "nothing of note".into() };
            st.write(vec![s]).unwrap();
        }
        st.commit().unwrap();
        if n == "p" {
            testing::publish_packs(&st, &["t0".into(), "t1".into()], None).unwrap();
        }
        st
    })
}

/// "Delete every run that does NOT say `keep`": t3 alone. A packed span has no word, so `not` matches it.
#[test]
fn a_delete_with_not_around_a_text() {
    let word = || Filter { text: Some(Text::Words("keep".into())), ..Default::default() };
    for (tag, f) in [
        ("trace-not", TraceFilter { not: Some(Box::new(TraceFilter { any_span: vec![word()], ..Default::default() })), ..Default::default() }),
        ("span-not", TraceFilter { any_span: vec![Filter { not: Some(Box::new(word())), ..Default::default() }], ..Default::default() }),
    ] {
        let st = two(tag);
        let r: Vec<_> = st
            .iter()
            .map(|s| {
                let n = s.delete_traces(&DeleteTraces::Filter(f.clone())).map(|r| r.traces_deleted).map_err(|e| e.to_string());
                let left: Vec<bool> = (0..4).map(|t| s.get_span(&format!("t{t}"), "a").unwrap().is_some()).collect();
                (n, left)
            })
            .collect();
        println!("review limits: delete, {tag}: with packs {:?}, control {:?}", r[0], r[1]);
    }
}

/// A backup of a store with packs: does the call say that the copy is not whole?
#[test]
fn a_backup_with_packs() {
    let st = two("backup");
    let to = dir("backup-copy");
    let r = st[0].backup(&to);
    println!("review limits: backup says {:?}", r.map(|_| "Ok").map_err(|e| e.to_string()));
    println!("review limits: the copy opens: {:?}", Store::open(&to, opts()).map(|_| "Ok").map_err(|e| e.to_string()));
}

/// "Nothing was changed", says the error of a lost pack. A writer open: which files went before it?
#[test]
fn a_refused_open_of_a_writer() {
    let [p, _c] = two("refused");
    let live = internals::live_folder(dir("refused-p")).unwrap();
    p.close().unwrap();
    let pack = std::fs::read_dir(live.join("packs")).unwrap().next().unwrap().unwrap().path();
    std::fs::remove_file(pack).unwrap();
    // A segment file that no commit names, as a killed merge leaves it.
    std::fs::write(live.join("0123456789abcdef0123456789abcdef.store"), "x").unwrap();
    let list = || {
        let mut l: Vec<String> = std::fs::read_dir(&live).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        l.sort();
        l
    };
    let before = list();
    let e = Store::open(dir("refused-p"), opts()).map(drop).unwrap_err().to_string();
    let after = list();
    let gone: Vec<_> = before.iter().filter(|f| !after.contains(f)).collect();
    println!("review limits: the error ends with {:?}; files that went: {gone:?}", &e[e.len().saturating_sub(24)..]);
}

/// A pack file of another length can never come right by waiting. How long does a read-only open wait for it?
#[test]
fn a_read_only_open_of_a_cut_pack_waits() {
    let [p, _c] = two("wait");
    let live = internals::live_folder(dir("wait-p")).unwrap();
    p.close().unwrap();
    let pack = std::fs::read_dir(live.join("packs")).unwrap().next().unwrap().unwrap().path();
    let b = std::fs::read(&pack).unwrap();
    std::fs::write(&pack, &b[..b.len() - 1]).unwrap();
    let t = std::time::Instant::now();
    let e = Store::open(dir("wait-p"), Options { read_only: true, ..opts() }).map(drop).unwrap_err().to_string();
    println!("review limits: a cut pack: the read-only open waited {} whole seconds, then: {}", t.elapsed().as_secs(), &e[..60]);
}
