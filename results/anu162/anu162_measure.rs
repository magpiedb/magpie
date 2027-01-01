// Run alone with cargo test --release -p magpiedb --test anu162_measure -- --nocapture
use magpiedb::{testing, Durability, Filter, Options, Sort, Span, Store};
use serde_json::{json, Value};
use std::time::Instant;

#[test]
fn counts() {
    let dir = std::env::temp_dir().join(format!("anu162-measure-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let st = Store::open(
        &dir,
        Options {
            durability: Durability::None,
            commit_interval: None,
            ..Default::default()
        },
    )
    .unwrap();
    let mut spans = vec![];
    let traces: Vec<_> = (0..256).map(|i| format!("t{i}")).collect();
    for t in &traces {
        let mut batch = vec![];
        for _ in 0..32 {
            let i = spans.len();
            let mut s = Span::new(t, format!("s{i}"), "model_generation", i as i64);
            s.input = format!(
                "{}{} input{i} {}",
                "agent history request context ".repeat(72),
                t,
                if i % 2 == 0 { "common" } else { "" }
            );
            s.output = format!(
                "{} reply{i} {}",
                "generated text ".repeat(12),
                if i % 2 == 1 { "common" } else { "" }
            );
            if i == 42 {
                s.input.push_str(" rareterm");
            }
            if i == 43 {
                s.output.push_str(" rareterm");
            }
            batch.push(s.clone());
            spans.push(s);
        }
        st.write(batch).unwrap();
    }
    st.commit().unwrap();
    let mut results = vec![];
    for packed in [false, true] {
        if packed {
            testing::publish_packs(&st, &traces, None).unwrap();
        }
        assert_eq!(
            testing::pack_rule(&st).unwrap().packed,
            if packed { spans.len() as u64 } else { 0 }
        );
        for term in ["common", "rareterm"] {
            let mut cases = vec![];
            for field in ["text", "inputText", "outputText"] {
                let f: Filter = serde_json::from_value(json!({field:{"words":term}})).unwrap();
                let expected: Vec<_> = spans
                    .iter()
                    .rev()
                    .filter(|s| {
                        (field != "outputText" && s.input.split_whitespace().any(|w| w == term))
                            || (field != "inputText"
                                && s.output.split_whitespace().any(|w| w == term))
                    })
                    .map(|s| s.span_id.clone())
                    .collect();
                let list = st.search(&f, Sort::Newest, spans.len()).unwrap();
                assert_eq!(
                    list.iter().map(|s| &s.span_id).collect::<Vec<_>>(),
                    expected.iter().collect::<Vec<_>>()
                );
                assert_eq!(st.count(&f).unwrap(), expected.len() as u64);
                cases.push((field, f, expected.len() as u64, vec![]));
            }
            for round in 0..15 {
                for i in 0..3 {
                    let (_, f, n, runs) = &mut cases[(round + i) % 3];
                    let before = testing::pack_search_counts();
                    let start = Instant::now();
                    let got = st.count(f);
                    let ns = start.elapsed().as_nanos() as u64;
                    let after = testing::pack_search_counts();
                    assert_eq!(got.unwrap(), *n);
                    assert_eq!(after[10], before[10]);
                    runs.push(json!({"ns":ns,"plainBytes":after[5]-before[5],"frames":after[4]-before[4],"refusals":after[10]-before[10]}));
                }
            }
            for (field, _, n, runs) in cases {
                let mut times: Vec<_> = runs
                    .iter()
                    .map(|r: &Value| r["ns"].as_u64().unwrap())
                    .collect();
                times.sort_unstable();
                results.push(json!({"packed":packed,"field":field,"term":term,"count":n,"medianNs":times[7],"runs":runs}));
            }
        }
    }
    st.close().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    println!("ANU162 {}", json!({"spans":spans.len(),"results":results}));
}
