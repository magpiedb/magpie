//! The child of `review/crash.sh`: a store that is stopped while it publishes a pack. Three steps, by REVIEW_CRASH:
//! `make <dir>` writes a store with one pack and more traces; `publish <dir>` publishes the second pack (this process
//! is killed at one system call); `look <dir>` opens the store and compares every text. Without the variable: nothing.
#![cfg(feature = "test-next-format")]
use magpiedb::*;

fn spans() -> Vec<Span> {
    let mut out = Vec::new();
    for t in 0..6i64 {
        let mut h: String = (0..200).map(|w| format!("p{t}w{w} ")).collect();
        for i in 0..5i64 {
            let mut s = Span::new(format!("t{t}"), format!("t{t}s{i}"), "agent", t * 1_000_000 + i);
            (s.input, s.output) = (h.clone(), format!("answer {t} {i}. "));
            h.push_str(&s.output);
            out.push(s);
        }
    }
    out
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::Disk, ..Default::default() }
}

#[test]
fn child() {
    let Ok(v) = std::env::var("REVIEW_CRASH") else { return };
    let (what, dir) = v.split_once(' ').unwrap();
    match what {
        "make" => {
            let st = Store::open(dir, opts()).unwrap();
            st.write(spans()).unwrap();
            testing::publish_packs(&st, &["t0".into(), "t1".into()], None).unwrap();
            // A write that no commit has: the log holds it at the stop.
            let mut late = Span::new("t2", "late", "agent", 2_000_100);
            late.input = "a late text".into();
            st.write(vec![late]).unwrap();
            std::process::exit(0);
        }
        "publish" => {
            let st = Store::open(dir, opts()).unwrap();
            std::fs::write(format!("{dir}.mark"), "now").unwrap();
            testing::publish_packs(&st, &["t2".into(), "t3".into(), "t4".into()], None).unwrap();
            println!("published");
            std::process::exit(0);
        }
        _ => {
            for read_only in [true, false, false] {
                let st = Store::open(dir, Options { read_only, ..opts() }).unwrap();
                let rule = testing::pack_rule(&st).unwrap();
                for s in spans() {
                    let g = st.get_span(&s.trace_id, &s.span_id).unwrap().expect("a span is gone");
                    assert!(g.input == s.input && g.output == s.output, "another text");
                }
                let n = st.export(&ExportQuery::default()).unwrap().collect::<Result<String>>().unwrap().lines().count();
                assert!(n == 31 || read_only && n == 30, "{n} spans");
                if !read_only {
                    assert_eq!(st.get_span("t2", "late").unwrap().unwrap().input, "a late text");
                    let live = internals::live_folder(dir).unwrap().join("packs");
                    let files = std::fs::read_dir(live).unwrap().count();
                    println!("look: packs {} packed {} files {files}", rule.packs, rule.packed);
                }
                st.close().unwrap();
            }
            // The store goes on: the next pack takes the traces that are left.
            let st = Store::open(dir, opts()).unwrap();
            testing::publish_packs(&st, &(0..6).map(|t| format!("t{t}")).collect::<Vec<_>>(), None).unwrap();
            assert_eq!(testing::pack_rule(&st).unwrap().packed, 31);
            st.close().unwrap();
        }
    }
}
