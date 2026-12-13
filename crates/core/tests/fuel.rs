//! B3 of the review of gates 4 and 4b (2026-12-03, `~/magpie-reviews/magpie-g4-review-b.md`): every primitive of the
//! direct path is paid BEFORE its work, by a bound of that work.
//!
//! 1. The trace id of a candidate when the key is not a trace id: the reviewer's case (20,000 similar trace ids in
//!    one segment with a chat of a user): no charge of the dictionary of `trace_id` may be under the work it pays
//!    for, counted here from the dictionary itself (its entries and key bytes, its blocks by the public index).
//! 2. A sweep of the fuel: at every value, the reads of Tantivy of the call (counted AT the read) are at most the
//!    charges paid for them: the look-up of a column in the directory, the offsets of a multi-valued column, the
//!    head of a positions range, as T13 does for cursors and positions.

use magpiedb::*;

fn dir(tag: &str) -> std::path::PathBuf {
    // Every store of this thread cuts every long text, also one that nothing repeats (`src/seen.rs`): these tests are
    // about what comes after the cut.
    magpiedb::testing::CUT_ALL.set(true);
    let d = std::env::temp_dir().join(format!("magpie-fuel-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn words(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag}w{i} ")).collect()
}

/// 20,000 spans of similar trace ids and a chat of user `u` (its second call points to the first): one segment.
fn store(tag: &str) -> Result<(Store, std::path::PathBuf)> {
    let d = dir(tag);
    let st = Store::open(&d, Options { pieces: true, commit_interval: None, durability: Durability::None, ..Default::default() })?;
    let mut spans: Vec<Span> = (0..20_000).map(|i| Span::new(&format!("trace-{i:06}"), "s", "model_generation", i)).collect();
    let history = words("h", 400);
    for (i, input) in [history.clone(), format!("{history}{}", words("next", 20))].into_iter().enumerate() {
        let mut s = Span::new("chat", &format!("c{i}"), "model_generation", 100_000 + i as i64);
        (s.input, s.output, s.user_id) = (input, "an answer".into(), Some("u".into()));
        spans.push(s);
    }
    st.write(spans)?;
    st.commit()?;
    Ok((st, d))
}

/// The bytes of a VInt (7 bits a byte, tantivy-sstable `vint.rs`).
fn vint_len(v: u64) -> u64 {
    (u64::BITS - v.leading_zeros()).div_ceil(7).max(1) as u64
}

/// The dictionary of `trace_id` in each span segment, read with Tantivy, not with the code under test: (its entries,
/// the bytes of its keys, the decompressed bytes of each of its blocks). A block is its entries one after the other,
/// each a header (one byte when the kept prefix and the added suffix are both under 16, else a mode byte and two
/// VInts) and the suffix; the first key of a block keeps nothing (`delta.rs` `encode_keep_add`, `lib.rs`
/// `insert_value`: the previous key is cleared at each block); a dictionary of ids has no value bytes.
fn dictionaries(d: &std::path::Path) -> Vec<(u64, u64, Vec<u64>)> {
    let index = magpiedb::internals::open_index(d).unwrap(); // the folder that reads the packed .idx and .pos files (schema 14)
    let searcher = magpiedb::internals::searcher(&index).unwrap();
    let mut out = Vec::new();
    for seg in searcher.segment_readers() {
        let Some(col) = seg.fast_fields().str("trace_id").unwrap() else { continue };
        let dict = col.dictionary();
        let (mut entries, mut bytes) = (0u64, 0u64);
        let mut blocks: std::collections::BTreeMap<u64, u64> = Default::default();
        let (mut prev, mut prev_block): (Vec<u8>, Option<u64>) = (Vec::new(), None);
        let mut stream = dict.stream().unwrap();
        while stream.advance() {
            let key = stream.key();
            entries += 1;
            bytes += key.len() as u64;
            let at = dict.sstable_index.get_block_with_key(key).expect("a block").byte_range.start as u64;
            if prev_block != Some(at) {
                prev.clear();
                prev_block = Some(at);
            }
            let keep = prev.iter().zip(key).take_while(|(a, b)| a == b).count() as u64;
            let add = key.len() as u64 - keep;
            let head = if keep < 16 && add < 16 { 1 } else { 1 + vint_len(keep) + vint_len(add) };
            *blocks.entry(at).or_default() += head + add;
            prev = key.to_vec();
        }
        out.push((entries, bytes, blocks.into_values().collect()));
    }
    out
}

#[test]
fn the_dictionary_of_trace_ids_is_charged_its_work() -> Result<()> {
    let (st, d) = store("dict")?;
    let f = Filter { user_id: Some("u".into()), text: Some(Text::phrase("hw10 hw11 hw12")), ..Default::default() };
    testing::log_fuel(&st, true);
    let before = testing::fast_counts(&st);
    assert_eq!(st.count(&f)?, 2);
    // The charges and the reservations (`Room`), in order.
    let log = testing::fuel_log_all(&st);
    testing::log_fuel(&st, false);
    let n = testing::fast_counts(&st);
    assert!(n[15] > before[15] && n[22] > before[22], "the direct path ran and tested a span with a pointer by holds");
    let dicts = dictionaries(&d);
    let (entries, bytes) = dicts.iter().map(|x| (x.0, x.1)).max().expect("a segment with trace ids");
    assert!(entries >= 20_001, "the dictionary has {entries} ids");
    // TEXT: the block of the ordinal found in the index (a binary search over its blocks), decompressed (its bytes),
    // then decoded up to the ordinal (each header and suffix read once): at most 2 x its bytes + the search.
    let blocks = dicts.iter().map(|x| x.2.len() as u64).max().unwrap_or(0);
    let search = 16 + (u64::BITS - blocks.leading_zeros()) as u64;
    let block_work = dicts.iter().flat_map(|x| x.2.iter()).map(|c| 2 * c + search).max().unwrap_or(0);
    let mut bad = Vec::new();
    let mut seen = 0;
    for (p, c) in &log {
        match p.as_str() {
            // A walk of every entry (the longest id): at least one step for each entry and each byte of its key.
            "Keys" => {
                seen += 1;
                if *c < entries + bytes {
                    bad.push(format!("KEYS charged {c} steps for a walk of {entries} entries and {bytes} key bytes"));
                }
            }
            // The walk of the block headers: a length, a mode byte and a zstd frame header (at most 18 bytes) for
            // each block.
            "Blocks" => {
                seen += 1;
                if *c < 23 * blocks {
                    bad.push(format!("BLOCKS charged {c} steps for {blocks} block headers of up to 23 bytes"));
                }
            }
            "Text" if *c < block_work => bad.push(format!("TEXT charged {c} steps, the work of the largest block is {block_work}")),
            _ => {}
        }
    }
    assert!(seen > 0, "the dictionary of trace ids was read: {log:?}");
    // The buffers of a text are reserved before it is made (`Room` in the log: a reservation, not a charge): after
    // BLOCKS the buffer that a block decompresses into, after each TEXT the text; each at least the largest block,
    // counted here from the dictionary.
    let largest = dicts.iter().flat_map(|x| x.2.iter()).copied().max().unwrap_or(0);
    for (i, (p, _)) in log.iter().enumerate() {
        if p == "Blocks" || p == "Text" {
            match log.get(i + 1) {
                Some((r, n)) if r == "Room" && *n >= largest => {}
                next => bad.push(format!("after {p} (entry {i}) the next entry is {next:?}, not a reservation of at least the largest block ({largest} bytes)")),
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

#[test]
fn no_read_before_its_charge() -> Result<()> {
    let (st, d) = store("sweep")?;
    let f = Filter { user_id: Some("u".into()), text: Some(Text::phrase("hw10 hw11 hw12")), ..Default::default() };
    assert_eq!(st.count(&f)?, 2);
    let mut bad = Vec::new();
    let mut stops = 0;
    for steps in (200..200_000).step_by(1_997) {
        testing::narrow_fuel(&st, steps);
        testing::log_fuel(&st, true);
        let before = testing::fast_counts(&st);
        assert_eq!(st.count(&f)?, 2, "fuel {steps}: the answer");
        let log = testing::fuel_log(&st);
        let reads = testing::fuel_reads(&st);
        testing::log_fuel(&st, false);
        stops += testing::fast_counts(&st)[17] - before[17];
        let paid = |what: &str| log.iter().filter(|(p, _)| p == what).count() as u64;
        for (i, what) in [(2, "Directory"), (3, "Offsets"), (4, "Head")] {
            if reads[i] > paid(what) {
                bad.push(format!("fuel {steps}: {} reads of {what}, {} paid", reads[i], paid(what)));
            }
        }
    }
    testing::narrow_fuel(&st, 0);
    assert!(stops > 10, "the sweep stopped the direct path at many places: {stops}");
    assert!(bad.is_empty(), "{} reads before their charge, the first:\n{}", bad.len(), bad.iter().take(6).cloned().collect::<Vec<_>>().join("\n"));
    st.close()?;
    std::fs::remove_dir_all(&d)?;
    Ok(())
}

/// The gate 4c review (2026-12-04, finding 1): the slots that `Lists` makes for each different word of a phrase (a
/// cursor slot in the text field and in W, and its places) are reserved AND their setup is paid before they are
/// made: a GROW of at least one step a slot. A phrase of 3,000 absent words next to a key, with room enough (64
/// MiB): between the key's LOOK and the LOOK of the phrase's first word, the GROW charges cover 3 x 3,000 slots.
#[test]
fn the_setup_of_the_slots_of_a_phrase_is_paid() -> Result<()> {
    let dirs = [dir("slots-on"), dir("slots-off")];
    let opts = Options { commit_interval: None, durability: Durability::None, ..Default::default() };
    let mut stores = Vec::new();
    for (d, pieces) in dirs.iter().zip([true, false]) {
        let st = Store::open(d, Options { pieces: false, ..opts.clone() })?;
        st.write(vec![Span::new("plain", "seed", "gen", 0)])?;
        st.commit()?;
        st.close()?;
        let st = Store::open(d, Options { pieces, ..opts.clone() })?;
        let history = words("h", 600);
        let mut a = Span::new("chat", "c0", "gen", 1_000);
        a.input = history.clone();
        let mut b = Span::new("chat", "c1", "gen", 1_001);
        b.input = format!("{history}new words");
        let mut c = Span::new("plain", "long", "gen", 1_002);
        c.input = "alpha beta".into();
        st.write(vec![a, b, c])?;
        st.commit()?;
        stores.push(st);
    }
    let (on, off) = (&stores[0], &stores[1]);
    assert!(testing::pieces_of(on)?.iter().any(|p| p.span_id == "c1" && p.texts[0].has_recipe), "the chat points");
    let f = Filter { trace_id: Some("plain".into()), text: Some(Text::phrase(&words("missing", 3_000))), ..Default::default() };
    let want = off.count(&f)?;
    testing::narrow(on, testing::Narrow::Direct);
    testing::direct_budget(on, 64 << 20);
    testing::log_fuel(on, true);
    let got = on.count(&f);
    let log = testing::fuel_log(on);
    testing::log_fuel(on, false);
    testing::direct_budget(on, 0);
    testing::narrow(on, testing::Narrow::Adaptive);
    assert_eq!(got?, want, "the answer on Direct");
    let looks: Vec<usize> = log.iter().enumerate().filter(|(_, (p, _))| p == "Look").map(|(i, _)| i).collect();
    assert!(looks.len() >= 2, "the key's LOOK and a word's: {log:?}");
    let grow: u64 = log[looks[0]..looks[1]].iter().filter(|(p, _)| p == "Grow").map(|(_, n)| n).sum();
    assert!(grow >= 3 * 3_000, "the setup of 3 x 3,000 slots was paid {grow} steps of GROW before the first word's LOOK");
    for st in stores {
        st.close()?;
    }
    for d in dirs {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}
