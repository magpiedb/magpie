cargo new --quiet my-rust-app && cd my-rust-app
cargo add --quiet magpiedb
cat > src/main.rs <<'EOF'
use magpiedb::{Filter, Options, Span, Store, Text, TraceQuery};

fn main() -> Result<(), magpiedb::Error> {
    let store = Store::open("traces", Options::default())?;

    let mut span = Span::new("trace-1", "span-1", "tool_call", 1_700_000_000_000);
    span.input = "look up the refund policy".into();
    span.error = Some("timeout".into());
    store.upsert(vec![span])?; // write it again when the span ends: it replaces this version
    store.commit()?;           // or wait: the store commits on a timer (0.5 s)

    let hits = store.count(&Filter { text: Some(Text::phrase("refund policy")), ..Default::default() })?;
    let failed = store.find_traces(&TraceQuery {
        any_span: vec![Filter { kind: Some("tool_call".into()), has_error: Some(true), ..Default::default() }],
        limit: 50,
        ..Default::default()
    })?;
    println!("{hits} span with the phrase; failed tool calls in {} trace: {}", failed.count, failed.traces[0].trace_id);
    store.close()
}
EOF
cargo run --quiet --release
cd ..

