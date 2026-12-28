//! The reviewer's input for "packs off writes the bytes of main" (review/bytes.sh). Public calls only.
//! Unlike the input of the builder: ONE trace in each commit (so the files of `traces/` are the same in two runs too),
//! scores, a drop, a delete by a filter, masking, a reopen that applies the log, a purge, replaced owners of pieces.
use magpiedb::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dir, pieces, load) = (&a[1], a[2] == "on", a[3] == "load");
    let mask = serde_json::from_value(serde_json::json!({"rules": [{"builtin": "email"}, {"name": "id", "pattern": "ID-[0-9]+"}], "dropAttributes": ["secret"]})).unwrap();
    let o = || Options { commit_interval: None, durability: Durability::Os, pieces, indexing_threads: 1, merge_threads: Some(1), load_memory_bytes: if load { Options::default().load_memory_bytes } else { Some(0) }, mask: Some(serde_json::from_value::<MaskPolicy>(serde_json::to_value::<&MaskPolicy>(&mask).unwrap()).unwrap()), ..Default::default() };
    let mut st = Store::open(dir, o()).unwrap();
    let mut x = 7u64;
    let mut w = |n: usize| -> String { (0..n).map(|_| { x = x.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F); match (x >> 40) % 19 { 0 => "a@example.com ID-77 ".to_string(), 1 => "\u{130}\u{df}\u{1f600}\n".into(), 2 => "y".repeat(280) + " ", k => format!("q{k}z{} ", (x >> 45) % 999) } }).collect() };
    for t in 0..14i64 {
        let id = format!("run-{t}");
        let mut h = w(400);
        for i in 0..8i64 {
            let mut s = Span::new(id.clone(), format!("{id}.{i}"), ["agent", "tool_call"][(i % 2) as usize], t * 1_800_000 + i * 700_000);
            (s.ended_at, s.name) = (Some(s.started_at + 5 + i), format!("n{}", i % 3));
            (s.session_id, s.user_id, s.model) = (Some("one".into()), Some(format!("u{}", t % 3)), (i % 2 == 0).then(|| "m".into()));
            (s.input_tokens, s.output_tokens) = (i as u64 * 3, 5);
            s.attributes = Some(serde_json::json!({"secret": "x", "a": {"b": t}}));
            if i == 6 { (s.status, s.error) = (Status::Error, Some("bad thing".into())); }
            (s.input, s.output) = (h.clone(), if i == 3 { String::new() } else { w(70) });
            h.push_str(&s.output);
            st.write(vec![s]).unwrap();
        }
        let mut again = Span::new(id.clone(), format!("{id}.0"), "agent", t * 1_800_000);
        again.input = w(90); // the owner of the prompt is replaced: its hour is written again
        st.commit().unwrap();
        if t % 3 == 0 { st.upsert(vec![again]).unwrap(); st.commit().unwrap(); }
        if t % 4 == 1 { st.write_scores(vec![Score::new(id.clone(), "good", 0.5, 9)]).unwrap(); st.commit().unwrap(); }
        if t == 9 { st.delete_traces(&DeleteTraces::TraceIds(vec!["run-7".into()])).unwrap(); }
        if t == 10 { st.drop_before(3_600_000).unwrap(); }
        if t % 5 == 4 {
            let mut late = Span::new(id.clone(), "late", "agent", t * 1_800_000 + 3);
            late.input = h.clone();
            st.write(vec![late]).unwrap();
            drop(st); // not closed: the open applies the log
            st = Store::open(dir, o()).unwrap();
            st.commit().unwrap();
        }
        if t == 12 { st.purge_deleted().unwrap(); }
    }
    st.close().unwrap();
    let st = Store::open(dir, Options { read_only: true, ..o() }).unwrap();
    let mut out = format!("{:?}\n{:?}\n", st.find_traces(&TraceQuery { limit: 100, preview_chars: Some(900), ..Default::default() }).unwrap(), st.get_session("one").unwrap());
    for t in 0..14 { out += &format!("{:?}\n{:?}\n", st.get_trace(&format!("run-{t}")).unwrap(), st.get_scores(&format!("run-{t}")).unwrap()); }
    for q in ["q3z5", "bad", "EMAIL"] { out += &format!("{}\n", st.count(&Filter { text: Some(Text::Words(q.into())), ..Default::default() }).unwrap()); }
    out += &st.export(&ExportQuery::default()).unwrap().collect::<Result<String>>().unwrap();
    std::fs::write(format!("{dir}.reads"), out).unwrap();
}
