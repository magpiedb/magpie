//! Rule I4 of the tight pack (ANU-157; docs/pack-design.md 6.2; docs/agent-pack-docs.md): the check of a store with
//! packs must SEE a document that breaks the rule, and a reader must refuse it where it can.
//!
//! `cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_rule`
//!
//! The test publish writes wrong documents on purpose (`testing::publish_wrong`). That switch is for the whole process:
//! this file has ONE test, and no other file sets the switch.
#![cfg(feature = "test-next-format")]

use magpiedb::testing;
use magpiedb::*;

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn spans() -> Vec<Span> {
    let mut out = Vec::new();
    for t in 0..3 {
        for i in 0..4i64 {
            let mut s = Span::new(format!("t{t}"), format!("t{t}-s{i}"), "model_generation", t * 3_600_000 + i * 1_000);
            s.input = (0..60).map(|w| format!("in{t}x{i}w{w} ")).collect();
            s.output = (0..30).map(|w| format!("out{t}x{i}w{w} ")).collect();
            out.push(s);
        }
    }
    out
}

/// Each way to break the rule: what `testing::pack_rule` says, how many spans a reader refuses, and how many spans
/// come back with ANOTHER text. Only one way gives another text: two documents that name one row. No reader can see
/// that; rule I4 is the one check of it (and step 6 of the check before a publish, gate 5).
const WAYS: [(u64, &str, usize, usize); 6] = [
    (1, "is packed and has a stored value of input", 1, 0),
    (2, "another live document names the same row", 0, 1),
    (3, "the pack has 12 rows", 1, 0),
    (4, "has 0 values of pk_pack and 1 of pk_row", 1, 0),
    (5, "is packed and is in a word list of w_in", 0, 0),
    (6, "is packed and has a value in the column p_in", 0, 0),
];

#[test]
fn a_document_against_rule_i4_is_seen_by_the_rule_and_refused_by_a_reader() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = Dir(std::env::temp_dir().join(format!("magpie-pack-rule-{}-{nanos:x}", std::process::id())));
    let opts = Options { commit_interval: None, durability: Durability::None, pieces: false, ..Default::default() };
    let all = spans();
    for (way, says, refused, other_text) in [(0, "", 0, 0)].into_iter().chain(WAYS) {
        let st = Store::open(dir.0.join(format!("way{way}")), opts.clone()).unwrap();
        st.write(all.clone()).unwrap();
        st.commit().unwrap();
        testing::publish_wrong(way);
        let done = testing::publish_packs(&st, &["t0".to_string(), "t1".to_string(), "t2".to_string()], None);
        testing::publish_wrong(0);
        assert_eq!(done.unwrap().rows, 12, "way {way}");
        // The rule.
        match (way, testing::pack_rule(&st)) {
            (0, rule) => assert_eq!(rule.unwrap().packed, 12),
            (_, Ok(rule)) => panic!("way {way}: rule I4 passed a store that breaks it: {rule:?}"),
            (_, Err(e)) => assert!(e.to_string().contains("I4") && e.to_string().contains(says), "way {way}: {e}"),
        }
        // The readers: a span is as it was written, or its read is an error that says the store is damaged.
        let (mut errors, mut others) = (0, 0);
        for s in &all {
            match st.get_span(&s.trace_id, &s.span_id) {
                Ok(got) => {
                    let got = got.unwrap_or_else(|| panic!("way {way}: span {} is gone", s.span_id));
                    assert!(!got.input.is_empty() && !got.output.is_empty(), "way {way}: span {} came back with an empty text", s.span_id);
                    others += usize::from(got.input != s.input || got.output != s.output);
                }
                Err(e) => {
                    assert!(e.to_string().contains("the store is damaged"), "way {way}: {e}");
                    errors += 1;
                }
            }
        }
        assert_eq!((errors, others), (refused, other_text), "way {way}: spans refused, spans with another text");
        // A search of the packs refuses a store where two live documents name one row (D-pack-6b-10), a row that the
        // pack does not have, or no pack. Without it one row would count for two documents.
        let word: Filter = serde_json::from_value(serde_json::json!({"text": {"words": "in0x0w0"}})).unwrap();
        match (way, st.count(&word)) {
            (2, Err(e)) => assert!(e.to_string().contains("two live documents name its row 0"), "way 2: {e}"),
            (3, Err(e)) => assert!(e.to_string().contains("a document names its row 4000000000"), "way 3: {e}"),
            (4, Err(e)) => assert!(e.to_string().contains("a document has a row of a pack and names no pack"), "way 4: {e}"),
            (2..=4, Ok(n)) => panic!("way {way}: a search gave {n} spans of a store that breaks rule I4"),
            (_, n) => assert_eq!(n.unwrap(), 1, "way {way}"),
        }
        // A whole trace: every span as written, or an error. Never a trace with a part of its texts.
        for t in ["t0", "t1", "t2"] {
            if let Ok(got) = st.get_trace(t) {
                assert_eq!(got.len(), 4);
                let wrong = got.iter().filter(|g| !all.iter().any(|s| s.span_id == g.span_id && s.input == g.input && s.output == g.output)).count();
                assert!(wrong <= other_text, "way {way}: get_trace of {t} gave {wrong} spans with another text");
            }
        }
    }
}
