//! Writes one fixed store, for the proof that a build with packs off writes the bytes of `main` (ANU-157, gate 3;
//! docs/agent-pack-docs.md, "Packs off"). Not in the package. It uses the public calls only, so the same file builds
//! against `main`: `results/pack-gate3/bytes.sh` builds it in both trees and compares the files of the two stores.
//!
//! `cargo run --release -p magpiedb --example pack-off-bytes -- <folder> <on|off>` (pieces on or off)
//!
//! One indexing thread, no groups of a load, no timer, four commits: the same input gives the same segments of the span
//! index. The traces index is another matter: the summaries of one commit are written in the order of a hash map, so
//! its files differ from run to run of ONE build. For it the program writes what the store answers (`<folder>.reads`).
use magpiedb::{Durability, ExportQuery, Options, SessionQuery, Span, Status, Store, TraceQuery};

/// Made-up words from a counter: no clock, no random number.
fn words(tag: &str, n: usize, seed: &mut u64) -> String {
    let mut t = String::new();
    for _ in 0..n {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        match (*seed >> 33) % 23 {
            0 => t.push_str("Stra\u{df}e caf\u{e9} \u{4f60}\u{597d} "),
            1 => t.push_str("{\"key\": \"line\\nnext\"} "),
            _ => t.push_str(&format!("{tag}w{} ", (*seed >> 40) % 3000)),
        }
    }
    t
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (dir, pieces) = (&args[1], args[2] == "on");
    let opts = Options { commit_interval: None, durability: Durability::Disk, pieces, indexing_threads: 1, load_memory_bytes: Some(0), ..Default::default() };
    let store = Store::open(dir, opts).unwrap();
    let mut seed = 42u64;
    for batch in 0..4 {
        for t in 0..12 {
            let trace = format!("b{batch}t{t:02}");
            let mut history = words("sys", 300, &mut seed);
            let mut spans = Vec::new();
            for i in 0..7i64 {
                let start = batch * 3_600_000 + t * 60_000 + i * 1_000;
                let mut s = Span::new(trace.clone(), format!("{trace}-s{i}"), if i % 3 == 2 { "tool_call" } else { "model_generation" }, start);
                s.ended_at = Some(start + 40 + i);
                s.name = format!("step{}", i % 3);
                s.parent_span_id = (i > 0).then(|| format!("{trace}-s0"));
                s.session_id = Some(format!("s{}", t % 4));
                s.user_id = Some(format!("u{}", t % 3));
                (s.input_tokens, s.output_tokens) = (100 + i as u64 * 7, 20 + i as u64);
                if i == 5 && t % 4 == 0 {
                    (s.status, s.error) = (Status::Error, Some("the tool failed with code 7".into()));
                }
                let said = words(&format!("{trace}m{i}"), 60, &mut seed);
                (s.input, s.output) = (history.clone(), said.clone());
                history.push_str(&said);
                s.attributes = Some(serde_json::json!({"tool": format!("t{}", i % 3), "n": i}));
                spans.push(s);
            }
            store.write(spans).unwrap();
        }
        // A span replaced and a trace deleted in each commit: delete files too.
        if batch > 0 {
            let mut again = Span::new(format!("b{}t03", batch - 1), format!("b{}t03-s2", batch - 1), "tool_call", (batch - 1) * 3_600_000 + 3 * 60_000 + 2_000);
            (again.input, again.output) = ("written again".into(), words("again", 40, &mut seed));
            store.upsert(vec![again]).unwrap();
            store.delete_trace(&format!("b{}t07", batch - 1)).unwrap();
        }
        store.commit().unwrap();
    }
    store.close().unwrap();
    // What the store answers, for the files that cannot be compared byte for byte (the summaries of one commit are
    // written in the order of a hash map, which is another one in each process): every trace, session and span.
    let store = Store::open(dir, Options { read_only: true, ..Options::default() }).unwrap();
    let mut reads = String::new();
    reads.push_str(&format!("{:?}\n", store.find_traces(&TraceQuery { limit: 1000, preview_chars: Some(300), ..Default::default() }).unwrap()));
    reads.push_str(&format!("{:?}\n", store.find_sessions(&SessionQuery { limit: 1000, ..Default::default() }).unwrap()));
    let mut lines: Vec<String> = store.export(&ExportQuery::default()).unwrap().collect::<Result<String, _>>().unwrap().lines().map(str::to_string).collect();
    lines.sort_unstable();
    reads.push_str(&lines.join("\n"));
    std::fs::write(format!("{dir}.reads"), reads).unwrap();
}
