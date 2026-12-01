// `magpie-bench pieces-classes <spans.ndjson> <out.json> [full-history] [name=<data set>] [target=1024]`
// Step 1f of ANU-72, the measurement before a rule: what the pointers of step 1d are, by class, and what the
// seams of step 1e are. One pass over the file with the cutter and the table of each trace, as `pieces ... stay`
// makes them. No index, no bytes, no clock: counts only. bench/magpie/pieces-classes-table.mjs puts the bytes of
// a result file of step 1e next to them (bytes for one word of own text, of a words field, of a stitch).
//
// A RUN is the pointer pieces of a text that follow each other with no own piece between them. Its class:
//   where    the whole text | the start of the text | the end of the text | between two own pieces
//   pieces   1 | 2 | 3 to 4 | 5 or more
//   bytes    of the whole run
// For each class, what the run gives (its bytes, positions and words are not stored and not indexed with
// positions) and what it costs (its words in the words field, its pointer terms, its seams).
// A seam is FIRST when no earlier text of the trace and hour has the same two pieces one after the other.
use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Value};
use tantivy::tokenizer::TokenStream;

use super::{read, tapped, Cutter, Tok, TraceTable, HOUR_MS, INLINE_UNDER, RAW};

/// The sizes of a stitch that are counted: positions on each side of a seam.
const SIZES: [u32; 4] = [4, 5, 6, 8];

#[derive(Default, Clone)]
struct Seams {
    seams: u64,
    first: u64,
    /// Seams with no word on one side (no stitch is made), of all and of the first ones.
    no_stitch: u64,
    /// The words of the stitches, for each size: of all seams, and of the first ones.
    words: [u64; 4],
    words_first: [u64; 4],
}

impl Seams {
    fn add(&mut self, o: &Seams) {
        (self.seams, self.first, self.no_stitch) = (self.seams + o.seams, self.first + o.first, self.no_stitch + o.no_stitch);
        (0..4).for_each(|k| (self.words[k], self.words_first[k]) = (self.words[k] + o.words[k], self.words_first[k] + o.words_first[k]));
    }
    fn json(&self) -> Value {
        let by_size = |w: &[u64; 4]| SIZES.iter().zip(w).map(|(k, n)| (k.to_string(), json!(n))).collect::<serde_json::Map<String, Value>>();
        json!({"seams": self.seams, "first_seams": self.first, "seams_with_no_word_on_one_side": self.no_stitch, "stitch_words_by_size": by_size(&self.words), "stitch_words_of_the_first_seams_by_size": by_size(&self.words_first)})
    }
}

#[derive(Default, Clone)]
struct Class {
    runs: u64,
    pieces: u64,
    bytes: u64,
    positions: u64,
    /// Words of the run that the index of today has with positions (a word twice counts twice).
    words: u64,
    /// Words of the run that go to the words field: not in the own text of the field, each once for a text.
    w_words: u64,
    /// Pointer terms: the pieces of the run that the span does not point to yet.
    terms: u64,
    /// The seams inside the run and at its one or two ends.
    seams: Seams,
}

pub fn main(args: &[String]) {
    let usage = "pieces-classes <spans.ndjson> <out.json> [full-history] [name=<data set>] [target=1024]";
    let [file, out] = [0, 1].map(|i| args.get(i).unwrap_or_else(|| panic!("usage: {usage}")).clone());
    let mut name = std::path::Path::new(&file).parent().and_then(|p| p.file_name()).map_or(String::new(), |n| n.to_string_lossy().to_string());
    let (mut full, mut target) = (false, 1024usize);
    for a in &args[2..] {
        match a.split_once('=').unwrap_or((a, "")) {
            ("full-history", _) => full = true,
            ("name", v) => name = v.to_string(),
            ("target", v) => target = v.parse().unwrap(),
            _ => panic!("unknown option {a}. usage: {usage}"),
        }
    }
    let (mut an, mut cutter, mut table) = (tapped(), Cutter::new(target, true), TraceTable::default());
    let mut toks: Vec<Tok> = Vec::new();
    // The words of the text read now, after the filters: (position, number of the word).
    let mut words: Vec<(u32, u32)> = Vec::new();
    let mut vocab: HashMap<String, u32> = HashMap::new();
    let mut first_seen: HashSet<(u32, u32)> = HashSet::new();
    let mut classes: BTreeMap<(usize, usize, usize), Class> = BTreeMap::new();
    let mut by_kind: [Seams; 3] = Default::default();
    let (mut spans, mut texts_cut, mut cut_bytes, mut pieces, mut new_pieces, mut new_bytes, mut texts_with_a_pointer, mut own_words) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    read(&file, full, |row| {
        if row.new_trace {
            table = TraceTable { next_ord: table.next_ord, ..Default::default() };
            first_seen.clear();
        }
        spans += 1;
        let hour = row.span.started_at.div_euclid(HOUR_MS);
        let mut pointed: HashSet<u32> = HashSet::new();
        for text in [&row.span.input, &row.span.output] {
            if text.len() < INLINE_UNDER {
                continue;
            }
            words.clear();
            {
                let mut ts = an.token_stream(text);
                while ts.advance() {
                    let t = ts.token();
                    let next = vocab.len() as u32;
                    let id = match vocab.get(t.text.as_str()) {
                        Some(id) => *id,
                        None => *vocab.entry(t.text.clone()).or_insert(next),
                    };
                    words.push((t.position as u32, id));
                }
            }
            RAW.with(|r| std::mem::swap(&mut *r.borrow_mut(), &mut toks));
            let cut = cutter.cut(&mut table, hour, text, &toks, None);
            let n = cut.ords.len();
            let end_pos = toks.last().map_or(0, |t| t.pos + 1);
            // The first position of piece i; of the piece after the last: the end of the text.
            let first = |i: usize| cut.first_pos.get(i).copied().unwrap_or(end_pos);
            let word_at = |pos: u32| words.partition_point(|w| w.0 < pos);
            (texts_cut, cut_bytes, pieces) = (texts_cut + 1, cut_bytes + text.len() as u64, pieces + n as u64);
            (new_pieces, new_bytes) = (new_pieces + cut.new.len() as u64, new_bytes + cut.new.iter().map(|x| x.1.len() as u64).sum::<u64>());
            texts_with_a_pointer += cut.own.iter().any(|o| !*o) as u64;
            let own: HashSet<u32> = (0..n).filter(|i| cut.own[*i]).flat_map(|i| words[word_at(first(i))..word_at(first(i + 1))].iter().map(|w| w.1)).collect();
            own_words += (0..n).filter(|i| cut.own[*i]).map(|i| (word_at(first(i + 1)) - word_at(first(i))) as u64).sum::<u64>();
            // The seam before piece i.
            let mut seam = |i: usize, first_seen: &mut HashSet<(u32, u32)>| -> Seams {
                let mut s = Seams { seams: 1, ..Default::default() };
                let is_first = first_seen.insert((cut.ords[i - 1], cut.ords[i]));
                s.first = is_first as u64;
                let p = first(i);
                for (k, size) in SIZES.iter().enumerate() {
                    let (a, m, z) = (word_at(p.saturating_sub(*size).max(first(i - 1))), word_at(p), word_at((p + size).min(first(i + 1))));
                    if a == m || m == z {
                        s.no_stitch = 1;
                        continue;
                    }
                    s.words[k] = (z - a) as u64;
                    s.words_first[k] = if is_first { (z - a) as u64 } else { 0 };
                }
                by_kind[match (cut.own[i - 1], cut.own[i]) { (false, false) => 0, (false, true) => 1, _ => 2 }].add(&s);
                s
            };
            let mut in_w: HashSet<u32> = HashSet::new();
            let mut i = 0;
            while i < n {
                if cut.own[i] {
                    i += 1;
                    continue;
                }
                let a = i;
                while i < n && !cut.own[i] {
                    i += 1;
                }
                let z = i; // the run is the pieces a .. z
                let bytes: usize = cut.ranges[a..z].iter().map(|r| r.len()).sum();
                let key = (
                    match (a == 0, z == n) { (true, true) => 0, (true, false) => 1, (false, true) => 2, (false, false) => 3 },
                    match z - a { 1 => 0, 2 => 1, 3..=4 => 2, _ => 3 },
                    [256, 512, 1024, 2048, 4096].iter().position(|b| bytes < *b).unwrap_or(5),
                );
                let c = classes.entry(key).or_default();
                let run_words = &words[word_at(first(a))..word_at(first(z))];
                (c.runs, c.pieces, c.bytes, c.positions, c.words) = (c.runs + 1, c.pieces + (z - a) as u64, c.bytes + bytes as u64, c.positions + (first(z) - first(a)) as u64, c.words + run_words.len() as u64);
                c.w_words += run_words.iter().filter(|w| !own.contains(&w.1) && in_w.insert(w.1)).count() as u64;
                c.terms += cut.ords[a..z].iter().filter(|o| pointed.insert(**o)).count() as u64;
                // The seams: before the run (an own piece is there), inside it, and after it.
                for s in (a.max(1)..(z + 1).min(n)).filter(|s| cut.seam[s - 1]) {
                    let x = seam(s, &mut first_seen);
                    classes.get_mut(&key).unwrap().seams.add(&x);
                }
            }
        }
    });
    const WHERE: [&str; 4] = ["the whole text", "the start of the text", "the end of the text", "between two own pieces"];
    const PIECES: [&str; 4] = ["1", "2", "3 to 4", "5 or more"];
    const BYTES: [&str; 6] = ["under 256", "256 to 511", "512 to 1,023", "1,024 to 2,047", "2,048 to 4,095", "4,096 or more"];
    let rows: Vec<Value> = classes
        .iter()
        .map(|((w, p, b), c)| {
            json!({"where": WHERE[*w], "pieces_in_the_run": PIECES[*p], "bytes_of_the_run": BYTES[*b], "runs": c.runs, "pieces": c.pieces, "bytes": c.bytes, "positions": c.positions,
                "words_with_positions_that_are_not_indexed": c.words, "words_in_the_words_field": c.w_words, "pointer_terms": c.terms, "seams": c.seams.json()})
        })
        .collect();
    let mut all = Seams::default();
    by_kind.iter().for_each(|s| all.add(s));
    let report = json!({
        "what": "magpie-bench pieces-classes (bench/magpie/src/pieces/classes.rs): ANU-72 step 1f, the measurement before a rule. One pass over the data file with the cutter and the table of each trace, as `magpie-bench pieces ... stay` makes them. Counts only: no index, no bytes, no times. A run is the pointer pieces of a text that follow each other with no own piece between them. `words_with_positions_that_are_not_indexed`: the words of the run (a word twice counts twice): the index of today has each with a position. `words_in_the_words_field`: the words of the run that the own text of that text field does not have, each once for a text. `pointer_terms`: the pieces of the run that the span does not point to yet. `seams`: the seams inside the run and at its ends (where an own piece is). A seam is FIRST when no earlier text of the trace and hour has the same two pieces one after the other. `stitch_words_by_size`: the words that a stitch of that many positions on each side of the seam holds.",
        "data": name, "full_history": full, "piece_target_bytes": target, "stitch_sizes": SIZES,
        "totals": {"spans": spans, "texts_cut": texts_cut, "bytes_of_texts_cut": cut_bytes, "pieces_named_by_recipes": pieces, "new_pieces": new_pieces, "bytes_of_new_pieces": new_bytes, "pointers_named_by_recipes": pieces - new_pieces,
            "texts_with_a_pointer": texts_with_a_pointer, "words_of_own_pieces": own_words, "different_words": vocab.len()},
        "seams": {"all": all.json(), "between_two_pointer_pieces": by_kind[0].json(), "from_a_pointer_piece_to_an_own_piece": by_kind[1].json(), "from_an_own_piece_to_a_pointer_piece": by_kind[2].json()},
        "pointer_runs_by_class": rows,
    });
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap() + "\n").unwrap();
    println!("{name}: {} seams, {} first; {} pointer runs in {} classes", all.seams, all.first, classes.values().map(|c| c.runs).sum::<u64>(), classes.len());
}
