//! The order of an export, for a comparison of two stores with the same spans (G6-D27, F179):
//! one line per exported line, `startedAt <tab> kind <tab> the first 16 hex digits of the sha256 of the line`. No text.
//!
//!   cargo run --release -p magpie-bench --example export_order -- <store> <out.tsv>
//!   python3 results/gate6-export-order/compare.py <off.tsv> <on.tsv>
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let st = magpiedb::Store::open(&a[1], magpiedb::Options { read_only: true, ..Default::default() }).unwrap();
    let mut out = std::io::BufWriter::new(std::fs::File::create(&a[2]).unwrap());
    for chunk in st.export(&magpiedb::ExportQuery::default()).unwrap() {
        for line in chunk.unwrap().split_terminator('\n') {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let d = ring::digest::digest(&ring::digest::SHA256, line.as_bytes());
            let h: String = d.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect();
            writeln!(out, "{}\t{}\t{}", v["startedAt"], v["kind"].as_str().unwrap_or("-"), h).unwrap();
        }
    }
}
