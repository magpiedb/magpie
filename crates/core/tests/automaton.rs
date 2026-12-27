//! A `contains` or `prefix` of one piece builds the automaton of its pattern ONCE for a query (D711, F213;
//! `contains::automaton`, `fast::Part::pattern`). Before, today's query built it for each text field and the fast
//! search of pieces built it again for each field where it is active: two builds without pieces, three or four
//! with (three in the store of this test), and a build was most of a `prefix` of one piece.
//!
//! The count is of the process (`testing::FAST_DONE`), so this file has ONE test: no other thread asks a text.

use std::sync::atomic::Ordering::Relaxed;

use magpiedb::*;

#[test]
fn a_contains_or_a_prefix_of_one_piece_builds_its_automaton_once() -> Result<()> {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`).
    testing::CUT_ALL.set(true);
    let built = testing::FAST_NAMES.iter().position(|n| n.starts_with("automatons built")).expect("the count");
    let built = || testing::FAST_DONE[built].load(Relaxed);
    for pieces in [true, false] {
        let dir = std::env::temp_dir().join(format!("magpie-automaton-{pieces}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = Store::open(&dir, Options { pieces, commit_interval: None, durability: Durability::None, ..Default::default() })?;
        // A chat: the second input holds the first input and its answer, so with pieces it has a pointer, and the
        // fast search of pieces answers its segment.
        let text = |tag: &str| (0..400).map(|i| format!("{tag}word{i} ")).collect::<String>();
        let (first, answer) = (text("alpha"), text("beta"));
        let mut spans = Vec::new();
        for (i, (input, output)) in [(first.clone(), answer.clone()), (format!("{first}{answer}{}", text("gamma")), text("delta"))].into_iter().enumerate() {
            let mut s = Span::new("t1", &format!("s{i}"), "model_generation", 1_000 + i as i64);
            (s.input, s.output, s.error) = (input, output, Some("timeoutword in the tool".into()));
            spans.push(s);
        }
        st.write(spans)?;
        st.commit()?;
        let cases = [
            (Filter { text: Some(Text::Contains("phaword39".into())), ..Default::default() }, 2),
            (Filter { text: Some(Text::Prefix("betaword39".into())), ..Default::default() }, 2),
            (Filter { error_text: Some(Text::Contains("meoutwor".into())), ..Default::default() }, 2),
        ];
        for (f, want) in cases {
            let before = built();
            assert_eq!(st.count(&f)?, want, "pieces {pieces}: {f:?}");
            assert_eq!(built() - before, 1, "pieces {pieces}: {f:?}: one automaton for the query");
        }
        // With pieces the fast search answered the text of the span with a pointer: it has the same automaton.
        let fast = testing::FAST_NAMES.iter().position(|n| n.starts_with("segments answered by the fast search: contains")).expect("the count");
        assert_eq!(testing::fast_counts(&st)[fast] > 0, pieces, "pieces {pieces}: the fast search of one piece");
        st.close()?;
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}
