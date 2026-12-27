//! The engine alone (no pack): a run whose id has 65,530 or 65,531 bytes, written in two commits, then deleted.
use magpiedb::*;
fn main() {
    for pieces in [false, true] { for n in [10usize, 65_530, 65_531] {
        let d = format!("{}/longid", std::env::var("TMPDIR").unwrap());
        let _ = std::fs::remove_dir_all(&d);
        let s = Store::open(&d, Options { pieces, commit_interval: None, ..Default::default() }).unwrap();
        let t = "x".repeat(n);
        let big = "a shared word list that is long enough to be a piece of its own, again and again. ".repeat(80);
        for i in 0..2 { let mut a = Span::new(t.clone(), format!("s{i}"), "generation", 1 + i); a.input = format!("{big} paid {i}"); s.write(vec![a]).unwrap(); s.commit().unwrap(); }
        let q = || TraceQuery { any_span: vec![Filter { text: Some(Text::Words("paid".into())), ..Default::default() }], limit: 10, ..Default::default() };
        let show = |r: Result<TraceList, Error>| r.map_or_else(|e| { let e = e.to_string().replace(&t, "<ID>"); e }, |l| format!("total {} listed {}", l.count, l.traces.len()));
        let one = show(s.find_traces(&q()));
        let got = s.get_trace(&t).map_or_else(|e| e.to_string().replace(&t, "<ID>"), |x| format!("{} spans", x.len()));
        let del = s.delete_traces(&DeleteTraces::TraceIds(vec![t.clone()])).and_then(|x| { s.commit()?; Ok(x) }).map_or_else(|e| e.to_string().replace(&t, "<ID>"), |x| format!("{x:?}").replace(&t, "<ID>"));
        println!("store once {pieces}, id of {n} bytes: {one}; get_trace: {got}; delete: {del}; after it: {}", show(s.find_traces(&q())));
        s.close().unwrap(); let _ = std::fs::remove_dir_all(&d);
    } }
}
