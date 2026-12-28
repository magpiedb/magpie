//! One span id written twice, both texts with the same first 200 characters: which copy gives a long preview of the
//! trace? The rule: the copy that the summary took its preview from (the one that starts first; at one start the copy
//! order). Public calls only in the first test, so it also runs on main (review/bytes.sh made a tree of it).
use magpiedb::*;

fn copy(start: i64, end: &str) -> Span {
    let mut s = Span::new("t", "x", "agent", start);
    s.input = format!("{}{end}", "the same prompt ".repeat(20));
    s
}

fn long_preview(st: &Store) -> String {
    let l = st.find_traces(&TraceQuery { limit: 10, preview_chars: Some(1000), ..Default::default() }).unwrap();
    l.traces[0].input_preview.clone().unwrap()[320..].to_string()
}

fn store(tag: &str, spans: &[Span]) -> Store {
    let d = std::env::temp_dir().join(format!("rev-two-{}-{tag}", std::process::id()));
    let st = Store::open(d, Options { commit_interval: None, durability: Durability::None, ..Default::default() }).unwrap();
    for s in spans {
        st.write(vec![s.clone()]).unwrap();
        st.commit().unwrap();
    }
    st
}

/// 20 stores with the same two writes. Which copy gives the preview?
#[test]
fn no_packs() {
    for (what, spans) in [("one start (10, 20)", [copy(10, "FIRST"), copy(20, "SECOND")]), ("the other order (20, 10)", [copy(20, "SECOND"), copy(10, "FIRST")])] {
        let got: Vec<String> = (0..20).map(|i| long_preview(&store(&format!("{}-{i}", &what[..5].replace(' ', "-")), &spans))).collect();
        println!("review copies: no pack, {what}: FIRST {} of 20, SECOND {} of 20; the rule: FIRST", got.iter().filter(|g| *g == "FIRST").count(), got.iter().filter(|g| *g == "SECOND").count());
    }
}

#[cfg(feature = "test-next-format")]
#[test]
fn with_a_pack() {
    for (tag, spans) in [("starts 10, 20", [copy(10, "FIRST"), copy(20, "SECOND")]), ("starts 20, 10", [copy(20, "SECOND"), copy(10, "FIRST")]), ("one start, long then short", [copy(10, "B and more"), copy(10, "A")]), ("one start, short then long", [copy(10, "A"), copy(10, "B and more")])] {
        let st = store(&tag.replace([' ', ','], "-"), &spans);
        let before = long_preview(&st);
        testing::publish_packs(&st, &["t".into()], None).unwrap();
        println!("review copies: {tag}: before the pack {before}; after it {}", long_preview(&st));
    }
}
