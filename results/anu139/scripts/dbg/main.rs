use magpiedb::{Filter, Options, Span, Store, Text};

// A `not` around a phrase or a time range, in a build with no `--release`.
fn main() -> Result<(), magpiedb::Error> {
    let store = Store::open("traces-dbg", Options::default())?;
    let spans = (0..300).map(|i| {
        let mut s = Span::new(format!("t{i}"), format!("s{i}"), "tool_call", 1_700_000_000_000 + i);
        s.input = if i >= 20 && i % 3 == 0 { "look up the refund policy".into() } else { "policy for a refund".into() };
        s
    });
    store.upsert(spans)?;
    store.commit()?;
    let phrase = Filter { text: Some(Text::phrase("refund policy")), ..Default::default() };
    let late = Filter { from: Some(1_700_000_000_100), text: Some(Text::words("look")), ..Default::default() };
    for (name, not) in [("phrase", phrase), ("time range and a word", late)] {
        let f = Filter { not: Some(Box::new(not)), ..Default::default() };
        let n = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.count(&f)));
        match n { Ok(n) => println!("not {name}: {} spans", n?), Err(_) => println!("not {name}: PANIC") }
    }
    Ok(())
}
