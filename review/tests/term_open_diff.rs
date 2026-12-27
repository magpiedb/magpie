//! Review of `claude/s3-term-requests`: the answers of text searches on many made-up stores, as lines of text.
//!
//! Copy this file to `crates/core/tests/` of two trees (plain `origin/main`, and main with the branch merged) and run
//! in each: `TERM_DIFF_OUT=<file> cargo test --release -p magpiedb --test term_open_diff -- --nocapture`.
//! Then `diff` the two files: a line that differs is a wrong answer of one of the two open paths.
//! Each question is asked three ways: on the writer store, on a new read-only open for that one question (so the word
//! lists are opened by that question alone), and as a list of rows on one more new open (a list opens them in another order).
use magpiedb::{DeleteTraces, Durability, Filter, Options, Sort, Span, Store, Text};
use std::fmt::Write as _;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 24
    }
    fn words(&mut self, n: usize, vocab: u64) -> String {
        let mut t = String::new();
        for _ in 0..n {
            let _ = write!(t, "w{:x} ", self.next() % vocab);
        }
        t
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    Several,   // 5 segments, both fields, chats that repeat
    NoOutput,  // the output of every span is empty
    NoInput,   // the input of every span is empty
    InputOnly, // no output, no attributes, one segment
    BigDict,   // one segment, about 400,000 different words
    Deletes,   // 3 segments, a third of the traces deleted after the commits
    Attributes, // a large word list of attributes between the others
    OneEmptySegment, // 3 segments, the middle one has no text at all
}

fn build(dir: &std::path::Path, shape: Shape, pieces: bool) -> Store {
    let store = Store::open(dir, Options { durability: Durability::None, commit_interval: None, pieces, ..Default::default() }).unwrap();
    let mut rng = Rng(11 + shape as u64);
    let (parts, traces, steps, words, vocab): (u64, u64, i64, usize, u64) = match shape {
        Shape::Several => (5, 8, 5, 120, 3000),
        Shape::NoOutput | Shape::NoInput => (3, 8, 4, 120, 3000),
        Shape::InputOnly => (1, 10, 4, 150, 3000),
        Shape::BigDict => (1, 40, 5, 2200, u64::MAX),
        Shape::Deletes => (3, 9, 4, 120, 3000),
        Shape::Attributes => (3, 8, 4, 120, 3000),
        Shape::OneEmptySegment => (3, 8, 4, 120, 3000),
    };
    for part in 0..parts {
        let mut spans = Vec::new();
        for t in 0..traces {
            let trace = format!("t{part}-{t}");
            let mut chat = format!("needle{part} common words here refund policy. ");
            for i in 0..steps {
                let (ask, answer) = (rng.words(words, vocab), format!("{} answer{} common reply", rng.words(words, vocab), t % 3));
                chat.push_str(&ask);
                let mut s = Span::new(trace.clone(), format!("s{i}"), if i % 2 == 0 { "agent_run" } else { "llm" }, 1_700_000_000_000 + part as i64 * 1000 + t as i64 * 10 + i);
                (s.input, s.output) = (chat.clone(), answer.clone());
                match shape {
                    Shape::NoOutput | Shape::InputOnly => s.output = String::new(),
                    Shape::NoInput => s.input = String::new(),
                    Shape::OneEmptySegment if part == 1 => (s.input, s.output) = (String::new(), String::new()),
                    _ => {}
                }
                if shape == Shape::Attributes {
                    s.attributes = Some(serde_json::json!({"a": rng.words(300, u64::MAX).split_whitespace().collect::<Vec<_>>()}));
                }
                spans.push(s);
                chat.push_str(&answer);
            }
        }
        store.write(spans).unwrap();
        store.commit().unwrap();
    }
    if shape == Shape::Deletes {
        let ids: Vec<String> = (0..parts).flat_map(|p| (0..traces).filter(|t| t % 3 == 1).map(move |t| format!("t{p}-{t}"))).collect();
        store.delete_traces(&DeleteTraces::TraceIds(ids)).unwrap();
        store.commit().unwrap();
    }
    store
}

fn questions() -> Vec<(String, Filter)> {
    let texts = [
        Text::words("common"), Text::words("common here"), Text::words("answer1"), Text::words("reply needle2"), Text::words("nosuchword"),
        Text::phrase("common words"), Text::phrase("refund policy"), Text::phrase("common reply"), Text::phrase("words common"),
        Text::contains("eedle1"), Text::contains("nswer"), Text::contains("fund pol"), Text::contains("zzzq comm"), Text::contains("mmon repl"),
        Text::prefix("needl"), Text::prefix("refund pol"), Text::prefix("common rep"), Text::words("w1f"), Text::prefix("w1"), Text::contains("a1"),
    ];
    let mut out = Vec::new();
    for t in texts {
        let name = format!("{t:?}");
        out.push((name.clone(), Filter { text: Some(t.clone()), ..Default::default() }));
        out.push((format!("{name}+trace"), Filter { text: Some(t.clone()), trace_id: Some("t0-2".into()), ..Default::default() }));
        out.push((format!("{name}+kind"), Filter { text: Some(t.clone()), kind: Some("llm".into()), ..Default::default() }));
        out.push((format!("{name}+not"), Filter { not: Some(Box::new(Filter { text: Some(t.clone()), ..Default::default() })), ..Default::default() }));
        out.push((format!("{name}+or"), Filter { or: Some(vec![Filter { text: Some(t), ..Default::default() }, Filter { trace_id: Some("t0-3".into()), ..Default::default() }]), ..Default::default() }));
    }
    out.push(("trace only".into(), Filter { trace_id: Some("t0-2".into()), ..Default::default() }));
    out.push(("all".into(), Filter::default()));
    out
}

fn show<T: std::fmt::Debug, E: std::fmt::Display>(r: Result<T, E>) -> String {
    match r {
        Ok(v) => format!("{v:?}"),
        Err(e) => format!("ERROR {e}"),
    }
}

fn rows(store: &Store, f: &Filter, limit: usize) -> String {
    show(store.search(f, Sort::Newest, limit).map(|v| v.into_iter().map(|r| format!("{}/{}", r.trace_id, r.span_id)).collect::<Vec<_>>().join(",")))
}

#[test]
fn the_answers_of_text_searches_as_lines() {
    let Ok(out_path) = std::env::var("TERM_DIFF_OUT") else {
        eprintln!("NOT RUN: set TERM_DIFF_OUT=<file>");
        return;
    };
    let root = std::env::temp_dir().join(format!("term-open-diff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut out = String::new();
    let shapes = [Shape::Several, Shape::NoOutput, Shape::NoInput, Shape::InputOnly, Shape::BigDict, Shape::Deletes, Shape::Attributes, Shape::OneEmptySegment];
    for shape in shapes {
        for pieces in [false, true] {
            let dir = root.join(format!("{shape:?}-{pieces}"));
            let store = build(&dir, shape, pieces);
            eprintln!("{shape:?} pieces={pieces}: {} segments", store.segment_count());
            let qs = questions();
            for (name, f) in &qs {
                let _ = writeln!(out, "{shape:?} pieces={pieces} writer {name}: count {}", show(store.count(f)));
            }
            drop(store);
            let ro = || Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
            // The big store: fewer new opens (each one maps the files again), the same questions.
            for (i, (name, f)) in qs.iter().enumerate() {
                if shape == Shape::BigDict && i % 5 != 0 {
                    continue;
                }
                let _ = writeln!(out, "{shape:?} pieces={pieces} cold {name}: count {}", show(ro().count(f)));
                let s = ro();
                let _ = writeln!(out, "{shape:?} pieces={pieces} cold {name}: rows2 {} | rows1000 {}", rows(&s, f, 2), rows(&s, f, 1000));
            }
            // All questions on one open, backwards: the lists are opened by other questions first.
            let s = ro();
            for (name, f) in qs.iter().rev() {
                let _ = writeln!(out, "{shape:?} pieces={pieces} one-open {name}: count {} rows3 {}", show(s.count(f)), rows(&s, f, 3));
            }
        }
    }
    std::fs::write(out_path, out).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}
