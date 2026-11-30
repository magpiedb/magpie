// How much of the text of a data set is a repeat (ANU-69). Reads spans.ndjson only: no store, no times.
//   magpie-bench repeats <spans.ndjson> <out.json> [full-history]
//
// The text of a span is its `input` and its `output`. Each text is cut into pieces at three grains:
//   message: the whole text is one piece
//   line:    one piece per line (the line break is part of the piece)
//   chunk:   pieces cut where the content says so (see `chunks`), about 1 KB each
// A piece is a repeat when the same bytes were a piece before: in an earlier span of the same trace, earlier in the
// same span, or in another trace. "Store each different piece once" keeps the bytes of the first copies.
//
// `full-history`: a what-if, not a data set on disk. The model calls of bench/real hold only the messages that are
// new since the last reply. Real instrumentation (OpenTelemetry GenAI) records the whole context in every model
// call. With this switch the input of each `model_generation` span is made the whole context: every earlier model
// input and output of its trace, then its own input.
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader};

use serde_json::{json, Value};

/// Doc store settings to compress with: (zstd level, block bytes). Each block is compressed alone, as Tantivy's
/// doc store does it. The first is today's default.
const ZSTD: [(i32, usize); 2] = [(3, 16_384), (9, 262_144)];

fn hash(b: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new(); // SipHash with fixed keys: the same on every run
    b.hash(&mut h);
    h.finish()
}

/// Cuts text where the content says so: a gear hash (`h = (h << 1) + GEAR[byte]`) over the bytes, a cut where its
/// top 10 bits are zero (one byte in 1,024), no piece under 256 bytes or over 8,192. A cut depends only on the
/// bytes just before it, so the same text gives the same pieces wherever it stands.
fn chunks<'a>(gear: &'a [u64; 256], b: &'a [u8]) -> impl Iterator<Item = &'a [u8]> + 'a {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start == b.len() {
            return None;
        }
        let (mut h, mut end) = (0u64, b.len());
        for (i, byte) in b[start..].iter().enumerate() {
            h = (h << 1).wrapping_add(gear[*byte as usize]);
            if i + 1 >= 8192 || (i + 1 >= 256 && h >> 54 == 0) {
                end = start + i + 1;
                break;
            }
        }
        let piece = &b[start..end];
        start = end;
        Some(piece)
    })
}

/// A copy of the store's word rules, good enough to count: a word is a run of letters and digits (lower case); a
/// character from U+2E80 on (Han, kana, Korean) is a word of its own. Calls `f` with the hash of each word.
fn words(text: &[u8], mut f: impl FnMut(u64)) {
    let Ok(text) = std::str::from_utf8(text) else {
        // a chunk can end inside a character: count the valid parts
        let s = String::from_utf8_lossy(text);
        return words(s.as_bytes(), f);
    };
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut open = false;
    for c in text.chars() {
        let wide = c >= '\u{2E80}';
        if open && (wide || !c.is_alphanumeric()) {
            f(std::mem::take(&mut h).finish());
            open = false;
        }
        if wide {
            f(hash(c.encode_utf8(&mut [0; 4]).as_bytes()));
        } else if c.is_alphanumeric() {
            c.to_ascii_lowercase().hash(&mut h);
            open = true;
        }
    }
    if open {
        f(h.finish());
    }
}

/// (positions, span list entries) of one text: its words, and its different words.
fn count_words(text: &[u8], seen: &mut HashSet<u64>) -> (u64, u64) {
    seen.clear();
    let mut n = 0;
    words(text, |w| {
        n += 1;
        seen.insert(w);
    });
    (n, seen.len() as u64)
}

/// Bytes that go in, compressed in blocks of their own, counted.
struct Zstd {
    level: i32,
    block: Vec<u8>,
    block_bytes: usize,
    out: u64,
}

impl Zstd {
    fn all() -> Vec<Zstd> {
        ZSTD.iter().map(|(level, block_bytes)| Zstd { level: *level, block: Vec::new(), block_bytes: *block_bytes, out: 0 }).collect()
    }
    fn add(&mut self, b: &[u8]) {
        self.block.extend_from_slice(b);
        if self.block.len() > self.block_bytes {
            self.end();
        }
    }
    fn end(&mut self) {
        if !self.block.is_empty() {
            self.out += zstd::bulk::compress(&self.block, self.level).unwrap().len() as u64;
            self.block.clear();
        }
    }
    fn report(mut v: Vec<Zstd>) -> Value {
        v.iter_mut().for_each(Zstd::end);
        v.iter().map(|z| json!({"zstd_level": z.level, "block_bytes": z.block_bytes, "bytes": z.out})).collect()
    }
}

#[derive(Default)]
struct Grain {
    pieces: u64,
    /// The same piece was in an earlier span of this trace.
    in_earlier_span: u64,
    /// Not in an earlier span, but earlier in this span.
    in_same_span: u64,
    /// Not in this trace before, but in another trace.
    in_other_trace: u64,
    different_pieces: u64,
    different_bytes: u64,
    /// Words and (word, piece) pairs of the different pieces: what an index of each piece once would hold.
    positions: u64,
    entries: u64,
    /// piece -> the first span of this trace that has it
    trace: HashMap<u64, u64>,
    all: HashSet<u64>,
    zstd: Vec<Zstd>,
}

impl Grain {
    fn piece(&mut self, p: &[u8], span: u64, seen: &mut HashSet<u64>) {
        let h = hash(p);
        self.pieces += 1;
        let n = p.len() as u64;
        match self.trace.get(&h) {
            Some(first) if *first < span => self.in_earlier_span += n,
            Some(_) => self.in_same_span += n,
            None => {
                self.trace.insert(h, span);
                if self.all.insert(h) {
                    self.different_pieces += 1;
                    self.different_bytes += n;
                    let (positions, entries) = count_words(p, seen);
                    (self.positions, self.entries) = (self.positions + positions, self.entries + entries);
                    self.zstd.iter_mut().for_each(|z| z.add(p));
                } else {
                    self.in_other_trace += n;
                }
            }
        }
    }

    fn report(self, text_bytes: u64) -> Value {
        let share = |n: u64| (n as f64 / text_bytes.max(1) as f64 * 1e4).round() / 1e4;
        let repeats = self.in_earlier_span + self.in_same_span + self.in_other_trace;
        json!({
            "pieces": self.pieces, "different_pieces": self.different_pieces,
            "repeat_bytes": {"in_an_earlier_span_of_the_trace": self.in_earlier_span, "earlier_in_the_same_span": self.in_same_span, "only_in_another_trace": self.in_other_trace, "all": repeats},
            "repeat_share_of_text": {"in_an_earlier_span_of_the_trace": share(self.in_earlier_span), "earlier_in_the_same_span": share(self.in_same_span), "only_in_another_trace": share(self.in_other_trace), "all": share(repeats)},
            "bytes_if_each_piece_is_stored_once": self.different_bytes,
            "after_zstd_if_each_piece_is_stored_once": Zstd::report(self.zstd),
            "words_if_each_piece_is_indexed_once": {"positions": self.positions, "span_list_entries": self.entries},
        })
    }
}

pub fn run(file: &str, out: &str, full_history: bool) {
    // 256 fixed numbers for the gear hash (splitmix64 from 1)
    let mut x = 1u64;
    let gear: [u64; 256] = std::array::from_fn(|_| {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    });
    let mut r = BufReader::with_capacity(8 << 20, File::open(file).unwrap());
    let mut grains: [Grain; 3] = std::array::from_fn(|_| Grain { zstd: Zstd::all(), ..Default::default() });
    let mut all_text = Zstd::all();
    let (mut spans, mut traces, mut file_bytes, mut text_bytes, mut positions, mut entries) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut done: HashSet<String> = HashSet::new();
    let (mut trace, mut span_in_trace, mut context) = (String::new(), 0u64, String::new());
    let mut seen = HashSet::new();
    let mut line = String::new();
    while r.read_line(&mut line).unwrap() > 0 {
        let v: Value = serde_json::from_str(&line).expect("bad span line");
        file_bytes += line.len() as u64;
        line.clear();
        let id = v["traceId"].as_str().unwrap();
        if id != trace {
            assert!(done.insert(id.to_string()), "the spans of trace {id} are not together in the file");
            (trace, span_in_trace, traces) = (id.to_string(), 0, traces + 1);
            context.clear();
            grains.iter_mut().for_each(|g| g.trace.clear());
        }
        (spans, span_in_trace) = (spans + 1, span_in_trace + 1);
        let (mut input, output) = (v["input"].as_str().unwrap_or("").to_string(), v["output"].as_str().unwrap_or(""));
        if full_history && v["spanType"] == "model_generation" {
            context.push_str(&input);
            input.clone_from(&context);
            context.push('\n');
            context.push_str(output);
            context.push('\n');
        }
        for text in [input.as_bytes(), output.as_bytes()] {
            if text.is_empty() {
                continue;
            }
            text_bytes += text.len() as u64;
            let (p, e) = count_words(text, &mut seen);
            (positions, entries) = (positions + p, entries + e);
            all_text.iter_mut().for_each(|z| z.add(text));
            let [message, lines, chunk] = &mut grains;
            message.piece(text, span_in_trace, &mut seen);
            text.split_inclusive(|b| *b == b'\n').for_each(|l| lines.piece(l, span_in_trace, &mut seen));
            chunks(&gear, text).for_each(|c| chunk.piece(c, span_in_trace, &mut seen));
        }
    }
    let [message, lines, chunk] = grains;
    let result = json!({
        "what": "How much of the text (input and output) of a data set is a repeat (bench/magpie/src/repeats.rs). No store, no times. A piece is a repeat when the same bytes were a piece before. `bytes_if_each_piece_is_stored_once` is the text that is left when every different piece is kept once: an UPPER BOUND of what 'store repeated text once' can save in the stored spans (it does not count the list of pieces that each span then needs: 8 to 16 bytes per piece). `after_zstd`: the bytes in blocks that are compressed alone, as the doc store does it. `words`: counted with a short copy of the store's word rules (letters and digits; a character from U+2E80 on is one word), so they are close to the store's counts, not equal.",
        "file": file, "full_history": full_history,
        "chunk_rule": "gear hash h = (h << 1) + GEAR[byte], GEAR = 256 numbers of splitmix64 from 1; a cut where the top 10 bits of h are zero; pieces of 256 to 8,192 bytes",
        "spans": spans, "traces": traces, "file_bytes": file_bytes, "text_bytes": text_bytes,
        "all_text_after_zstd": Zstd::report(all_text),
        "words_of_all_text": {"positions": positions, "span_list_entries": entries},
        "message": message.report(text_bytes), "line": lines.report(text_bytes), "chunk": chunk.report(text_bytes),
    });
    let text = serde_json::to_string_pretty(&result).unwrap();
    println!("{text}");
    std::fs::write(out, text + "\n").unwrap();
}

#[test]
fn chunks_follow_the_content() {
    let gear: [u64; 256] = std::array::from_fn(|i| (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let text: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let pieces: Vec<&[u8]> = chunks(&gear, &text).collect();
    assert_eq!(pieces.concat(), text);
    assert!(pieces[..pieces.len() - 1].iter().all(|p| (256..=8192).contains(&p.len())));
    // The same text after 1,000 other bytes: after the first cuts, the pieces are the same.
    let moved = [vec![7u8; 1000], text.clone()].concat();
    let again: HashSet<&[u8]> = chunks(&gear, &moved).collect();
    let same = pieces.iter().filter(|p| again.contains(*p)).count();
    assert!(same * 10 >= pieces.len() * 9, "{same} of {} pieces are the same", pieces.len());
}
