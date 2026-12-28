//! Which stores against rule I4 does the rule NOT see (review of gate 3)? The documents are written by hand into the
//! span index of a closed store. Every case prints what the rule says and what a reader gets.
#![cfg(feature = "test-next-format")]
use magpiedb::*;
use tantivy::schema::{Field, OwnedValue, TantivyDocument, Term, Value};

fn made(tag: &str) -> (std::path::PathBuf, Vec<Span>) {
    let dir = std::env::temp_dir().join(format!("rev-gap-{}-{tag}", std::process::id()));
    let spans: Vec<Span> = (0..6)
        .map(|i| {
            let mut s = Span::new("t0", format!("s{i}"), "agent", i * 10);
            (s.input, s.output) = (format!("the input of {i}"), format!("the output of {i}"));
            s
        })
        .collect();
    let st = Store::open(&dir, opts()).unwrap();
    st.write(spans.clone()).unwrap();
    testing::publish_packs(&st, &["t0".into()], None).unwrap();
    st.close().unwrap();
    (dir, spans)
}

fn opts() -> Options {
    Options { commit_interval: None, durability: Durability::None, pieces: false, ..Default::default() }
}

/// Writes the document of span `s2` again, with the two numbers and `has_input` as the case wants them.
fn again(dir: &std::path::Path, row: Option<u64>, has: [bool; 2]) {
    let index = internals::open_index(dir).unwrap();
    let schema = index.schema();
    let g = |n: &str| -> Field { schema.get_field(n).unwrap() };
    let s = index.reader().unwrap().searcher();
    let q = tantivy::query::TermQuery::new(Term::from_field_text(g("span_id"), "s2"), tantivy::schema::IndexRecordOption::Basic);
    let a = *s.search(&q, &tantivy::collector::DocSetCollector).unwrap().iter().next().unwrap();
    let old: TantivyDocument = s.doc(a).unwrap();
    let ff = s.segment_reader(a.segment_ord).fast_fields();
    let mut new = TantivyDocument::default();
    for (f, v) in old.field_values() {
        new.add_field_value(f, &OwnedValue::from(v));
    }
    for n in ["doc_type", "trace_num", "duration_ms", "total_tokens"] {
        if let Some(v) = ff.u64(n).unwrap().first(a.doc_id) {
            new.add_u64(g(n), v);
        }
    }
    new.add_bool(g("is_root"), true);
    new.add_bool(g("has_error"), false);
    new.add_bool(g("has_input"), has[0]);
    new.add_bool(g("has_output"), has[1]);
    if let Some(row) = row {
        new.add_u64(g("pk_pack"), 0);
        new.add_u64(g("pk_row"), row);
    }
    let payload = index.load_metas().unwrap().payload.unwrap();
    let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 20_000_000).unwrap();
    w.delete_term(Term::from_field_text(g("span_id"), "s2"));
    w.add_document(new).unwrap();
    let mut c = w.prepare_commit().unwrap();
    c.set_payload(&payload);
    c.commit().unwrap();
    w.wait_merging_threads().unwrap();
}

fn ask(what: &str, dir: &std::path::Path) -> (bool, Option<(String, String)>) {
    let st = Store::open(dir, Options { read_only: true, ..opts() }).unwrap();
    let rule = testing::pack_rule(&st);
    let got = st.get_span("t0", "s2").map(|s| s.map(|s| (s.input, s.output)).unwrap());
    println!("review gap: {what}: rule {:?}, get_span {:?}", rule.as_ref().map_err(|e| e.to_string()), got.as_ref().map_err(|e| e.to_string()));
    (rule.is_ok(), got.ok())
}

/// The tool of this file is right: the same document written again passes the rule and reads right.
#[test]
fn control() {
    let (dir, spans) = made("control");
    again(&dir, Some(2), [true, true]);
    assert_eq!(ask("nothing wrong", &dir), (true, Some((spans[2].input.clone(), spans[2].output.clone()))));
}

/// Both numbers are lost: `has_input` and `has_output` say "has a text", and the document has none.
#[test]
fn a_document_that_lost_both_numbers() {
    let (dir, _) = made("lost");
    again(&dir, None, [true, true]);
    ask("both numbers lost", &dir);
}

/// The flags say "no text" and the row has one.
#[test]
fn a_document_whose_flags_are_not_its_row() {
    let (dir, _) = made("flags");
    again(&dir, Some(2), [false, false]);
    ask("the flags say no text, the row has two", &dir);
}

/// The next id of the payload is an id that a pack has: "never used again" (section 4).
#[test]
fn a_next_pack_that_is_used() {
    let (dir, _) = made("next");
    let meta = internals::live_folder(&dir).unwrap().join("meta.json");
    let mut m: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
    let mut p: serde_json::Value = serde_json::from_str(m["payload"].as_str().unwrap()).unwrap();
    p["next_pack"] = 0.into();
    m["payload"] = p.to_string().into();
    std::fs::write(&meta, serde_json::to_vec(&m).unwrap()).unwrap();
    ask("next_pack is the id of a pack that is there", &dir);
    let st = Store::open(&dir, opts()).unwrap();
    let mut s = Span::new("t1", "x", "agent", 1);
    s.input = "new".into();
    st.write(vec![s]).unwrap();
    let e = testing::publish_packs(&st, &["t1".into()], None);
    println!("review gap: the next publish then: {:?}", e.map_err(|e| e.to_string()));
}
