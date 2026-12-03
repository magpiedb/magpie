//! Text inside a word: the `contains` and `prefix` modes of `Text` (query.rs).
//!
//! There is no index of word pieces. The store has, for each segment, the list of its different words (the term
//! dictionary, an FST). A piece is turned into a small automaton (`.*und.*`), Tantivy walks the word list with it,
//! and the spans of every word that matches are joined. So the cost follows the number of different words of a
//! segment, not the amount of text:
//! - a piece that may have letters before it (the first piece of `contains`) visits every word of the list once,
//!   one step per letter of the list (a list keeps a start that many words share only once);
//! - a piece with letters after it only (`prefix`, the last piece) visits the words that start with it;
//! - then the span lists of the words that match are read. A short piece (`e`) matches most words.
//!
//! One piece: `RegexQuery`, a set of spans for each segment, no limit on the words. Several pieces: the words
//! must be next to each other, so `RegexPhraseQuery` reads the positions of every word that matches, and that needs
//! memory for each word: more than `MAX_WORDS` of them in one segment is an error, never a part of the answer.
//!
//! What it is not: the bytes of the text. Signs and spaces are not in the index, so `a-b`, `a b` and `a,b` are the
//! same, and a word of 256 bytes or more is not in the index at all.

use std::sync::Arc;

use tantivy::query::{wildcard_query_to_regex_str, Query, RegexPhraseQuery, RegexQuery};
use tantivy::schema::Field;
use tantivy::termdict::TermDictionary;
use tantivy_fst::Regex;

use crate::tokenizer::{is_cjk, is_pair};
use crate::{Error, Result};

/// The words of one segment that the pieces of one text of several pieces may match, all pieces together.
pub(crate) const MAX_WORDS: u32 = 1 << 14;

/// What Tantivy says when `RegexPhraseQuery` is over its limit (`regex_phrase_weight.rs`, version 0.27.0).
const TANTIVY_LIMIT: &str = "Phrase query exceeded max expansions";

/// A query can fail while it runs: only then are the words of each segment known. That is an error of the query,
/// not of the index. `None`: any other error.
pub(crate) fn limit_error(e: &tantivy::TantivyError) -> Option<Error> {
    match e {
        tantivy::TantivyError::InvalidArgument(m) if m.starts_with(TANTIVY_LIMIT) => Some(Error::InvalidQuery(format!(
            "text: the pieces of a `contains` or `prefix` text match more than {MAX_WORDS} different words in one segment. \
             Make the first or the last piece longer, or search one piece alone"
        ))),
        _ => None,
    }
}

/// No longer word has this word in it: a Han or kana character is always a word of its own, and a pair of
/// characters (Thai, Korean, ...) is never part of a longer word. One such character alone is not closed: it is
/// the start or the end of the pairs of its run. A closed word is looked up, with no walk of the word list.
fn closed(word: &str) -> bool {
    let mut cs = word.chars();
    cs.next().is_some_and(|c| is_cjk(c) || is_pair(c) && cs.next().is_some())
}

/// The pattern of one word: letters may come before it (`before`) and after it (`after`), unless no longer word
/// can hold it (`closed`). Also the pattern of the fast search of one word (fast.rs `Within`).
pub(crate) fn pattern(word: &str, before: bool, after: bool) -> String {
    let any = |open: bool| if open && !closed(word) { ".*" } else { "" };
    // the word itself has no sign in it, but a pattern must never depend on that
    format!("{}{}{}", any(before), wildcard_query_to_regex_str(word), any(after))
}

/// The query for `words` ((position, word), as the tokenizer makes them from the text; not empty) in one field.
/// A word of the first position may be the end of a longer word (only with `inside`), a word of the last position
/// may be the start of one. The words between are whole words. All at their positions, as in a phrase.
pub(crate) fn query(field: Field, words: &[(usize, String)], inside: bool) -> Result<Box<dyn Query>> {
    let first = words.iter().map(|w| w.0).min().unwrap_or(0);
    let last = words.iter().map(|w| w.0).max().unwrap_or(0);
    let pattern = |(pos, word): &(usize, String)| pattern(word, inside && *pos == first, *pos == last);
    let bad = |e: tantivy::TantivyError| Error::InvalidQuery(format!("text: {e}"));
    if let [one] = words {
        return Ok(Box::new(RegexQuery::from_pattern(&pattern(one), field).map_err(bad)?));
    }
    let mut q = RegexPhraseQuery::new_with_offset(field, words.iter().map(|w| (w.0 - first, pattern(w))).collect());
    q.set_max_expansions(MAX_WORDS);
    q.regexes().map_err(bad)?; // a pattern that cannot be built fails here, not in the search
    Ok(Box::new(q))
}

/// Tantivy's word limit of several pieces (`RegexPhraseWeight::phrase_scorer`, 0.27), counted on the WHOLE text of
/// one text field of one segment (gate 5, D310): its own word list `own` and its words field W `w` together. A text
/// with a pointer has the words of its pointer pieces only in W (invariant I2: own words and W are the words of the
/// whole text), so today's query on the own words, or on a small index of the scan, counts fewer words than a store
/// with pieces off and the same segments, and could answer where that store refuses.
///
/// `regexes`: the requirements in Tantivy's order (`RegexPhraseQuery::regexes`: by offset, stable). For each one, the
/// DIFFERENT words of `own` and `w` that it matches (a word in both lists is one word); none: `None` (no span of the
/// field can match, and the later requirements are not looked at, as in Tantivy); else they are added to the sum,
/// never taken out because an earlier requirement had them too, and a sum over `MAX_WORDS` is Tantivy's error, which
/// `limit_error` gives the public message. `Some(sum)`: legal, and then no own word list and no small index of the
/// field's texts can be over the limit (each has a part of these words). The count of one requirement stops at the
/// first word over the limit: the error's number is a lower bound (the public message has none).
pub(crate) fn expansions(regexes: &[Arc<Regex>], own: &TermDictionary, w: &TermDictionary) -> tantivy::Result<Option<u64>> {
    let mut sum = 0u64;
    for regex in regexes {
        let room = u64::from(MAX_WORDS) - sum;
        // The two lists are sorted: walk both with the pattern, a word that both have once.
        let (mut a, mut b) = (own.search(regex.as_ref()).into_stream()?, w.search(regex.as_ref()).into_stream()?);
        let (mut more_a, mut more_b) = (a.advance(), b.advance());
        let mut n = 0u64;
        while (more_a || more_b) && n <= room {
            n += 1;
            match (more_a, more_b) {
                (true, true) => match a.key().cmp(b.key()) {
                    std::cmp::Ordering::Less => more_a = a.advance(),
                    std::cmp::Ordering::Greater => more_b = b.advance(),
                    std::cmp::Ordering::Equal => (more_a, more_b) = (a.advance(), b.advance()),
                },
                (true, false) => more_a = a.advance(),
                _ => more_b = b.advance(),
            }
        }
        if n == 0 {
            return Ok(None);
        }
        sum += n;
        if sum > u64::from(MAX_WORDS) {
            return Err(tantivy::TantivyError::InvalidArgument(format!("{TANTIVY_LIMIT} {sum}")));
        }
    }
    Ok(Some(sum))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use tantivy::termdict::TermMerger;

    use crate::{Filter, Options, Sort, Store, Text};

    /// `CONTAINS_STORE=<store folder> CONTAINS_NEEDLES=und,tion cargo test --release -p magpiedb --lib contains::tests::counts -- --ignored --nocapture`
    ///
    /// Not a test: counts and bytes of the word lists of a store. Needles in lower case.
    /// `CONTAINS_TEXTS="fund pol|the refund"`: texts of several pieces, with `|` between them; each is run as
    /// contains, prefix and phrase. `CONTAINS_TIMES=1`: each query also 7 times with a clock: the median time of
    /// its count and of its list of the 50 newest, in ms. Times only on a quiet machine (AGENTS.md, rule 2).
    /// For each segment and text field: the different words (`words`), their bytes, and `walk_letters`: the
    /// letters that a walk of the whole list reads. A walk reads a start that words share only once, so this is
    /// the length of each word minus what it shares with the word before it (the list is sorted). It is the number
    /// of steps of `contains` for one piece: one step for each letter (`StreamWithState::next` in tantivy-fst).
    /// For each needle: the words that have it anywhere (`inside`), at their end (`ends`: the first piece of a
    /// longer text), at their start (`starts`: `prefix`), with the entries of their span lists (one entry is one
    /// span that has one word) and the bytes of those lists. `spans`: the answer of the real query.
    #[test]
    #[ignore]
    fn counts() {
        let dir = std::env::var("CONTAINS_STORE").expect("CONTAINS_STORE=<store folder>");
        let needles: Vec<String> = std::env::var("CONTAINS_NEEDLES").unwrap_or_default().split(',').filter(|n| !n.is_empty()).map(str::to_string).collect();
        let st = Store::open(&dir, Options { read_only: true, ..Default::default() }).unwrap();
        let s = st.searcher();
        let usage = s.space_usage().unwrap();
        // needle -> [inside, ends, starts] -> (words, entries, list bytes, most words in one segment and field)
        let mut hits: BTreeMap<&str, [(u64, u64, u64, u64); 3]> = needles.iter().map(|n| (n.as_str(), [(0, 0, 0, 0); 3])).collect();
        let (mut all_words, mut all_letters, mut all_bytes, mut dict_bytes) = (0u64, 0u64, 0u64, 0u64);
        for (name, field) in [(crate::span::f::INPUT, st.fields.input), (crate::span::f::OUTPUT, st.fields.output)] {
            let mut dicts = Vec::new();
            for (ord, seg) in s.segment_readers().iter().enumerate() {
                let inv = seg.inverted_index(field).unwrap();
                let dict = inv.terms();
                let (mut words, mut bytes, mut letters) = (0u64, 0u64, 0u64);
                let mut here: Vec<[u64; 3]> = vec![[0; 3]; needles.len()];
                let mut prev: Vec<u8> = Vec::new();
                let mut stream = dict.stream().unwrap();
                while stream.advance() {
                    let (key, info) = (stream.key(), stream.value());
                    let shared = key.iter().zip(&prev).take_while(|(a, b)| a == b).count();
                    (words, bytes, letters) = (words + 1, bytes + key.len() as u64, letters + (key.len() - shared) as u64);
                    for (i, n) in needles.iter().enumerate() {
                        let n = n.as_bytes();
                        let is = [key.windows(n.len()).any(|w| w == n), key.ends_with(n), key.starts_with(n)];
                        for (k, _) in is.iter().enumerate().filter(|x| *x.1) {
                            let h = &mut hits.get_mut(needles[i].as_str()).unwrap()[k];
                            (h.0, h.1, h.2) = (h.0 + 1, h.1 + info.doc_freq as u64, h.2 + info.postings_range.len() as u64);
                            here[i][k] += 1;
                        }
                    }
                    prev.clear();
                    prev.extend_from_slice(key);
                }
                for (i, n) in needles.iter().enumerate() {
                    for k in 0..3 {
                        let h = &mut hits.get_mut(n.as_str()).unwrap()[k];
                        h.3 = h.3.max(here[i][k]);
                    }
                }
                let seg_usage = &usage.segments()[ord];
                let of = |u: &tantivy::space_usage::PerFieldSpaceUsage| u.fields().find(|f| f.field_name() == name).map_or(0, |f| f.total().get_bytes());
                let dict_b = of(seg_usage.termdict());
                println!(
                    "{{\"segment\": {ord}, \"field\": {name:?}, \"docs\": {}, \"words\": {words}, \"word_bytes\": {bytes}, \"walk_letters\": {letters}, \"word_list_file_bytes\": {dict_b}, \"span_list_file_bytes\": {}, \"position_file_bytes\": {}}}",
                    seg.max_doc(), of(seg_usage.postings()), of(seg_usage.positions())
                );
                (all_words, all_letters, all_bytes, dict_bytes) = (all_words + words, all_letters + letters, all_bytes + bytes, dict_bytes + dict_b);
                dicts.push(inv);
            }
            // the different words of the whole store: the sorted lists of all segments, merged
            let mut merged = TermMerger::new(dicts.iter().map(|inv| inv.terms().stream().unwrap()).collect());
            let mut different = 0u64;
            while merged.advance() {
                different += 1;
            }
            println!("{{\"field\": {name:?}, \"different_words_in_the_store\": {different}}}");
        }
        println!(
            "{{\"store\": {dir:?}, \"spans\": {}, \"segments\": {}, \"words_of_all_lists\": {all_words}, \"word_bytes\": {all_bytes}, \"walk_letters\": {all_letters}, \"word_list_file_bytes\": {dict_bytes}}}",
            st.span_count(), s.segment_readers().len()
        );
        let times = std::env::var_os("CONTAINS_TIMES").is_some();
        // the answer of a query (or its error), and with `CONTAINS_TIMES` the two median times
        let run = |t: Text| {
            let f = Filter { text: Some(t), ..Default::default() };
            let answer = st.count(&f).map_or_else(|e| format!("{:?}", e.to_string()), |c| c.to_string());
            if !times {
                return answer;
            }
            let median = |q: &dyn Fn()| {
                let mut ms: Vec<f64> = (0..7).map(|_| (std::time::Instant::now(), q()).0.elapsed().as_secs_f64() * 1e3).collect();
                ms.sort_by(f64::total_cmp);
                ms[3]
            };
            let (count_ms, list_ms) = (median(&|| drop(st.count(&f))), median(&|| drop(st.search(&f, Sort::Newest, 50))));
            format!("{{\"spans\": {answer}, \"count_ms\": {count_ms:.3}, \"newest_50_ms\": {list_ms:.3}}}")
        };
        for n in &needles {
            let h = hits[n.as_str()];
            let part = |k: usize| format!("{{\"words\": {}, \"span_list_entries\": {}, \"span_list_bytes\": {}, \"most_words_in_one_list\": {}}}", h[k].0, h[k].1, h[k].2, h[k].3);
            println!(
                "{{\"needle\": {n:?}, \"inside\": {}, \"ends\": {}, \"starts\": {}, \"spans_contains\": {}, \"spans_prefix\": {}, \"spans_words\": {}}}",
                part(0), part(1), part(2), run(Text::contains(n)), run(Text::prefix(n)), run(Text::words(n))
            );
        }
        for t in std::env::var("CONTAINS_TEXTS").unwrap_or_default().split('|').filter(|t| !t.is_empty()) {
            println!("{{\"text\": {t:?}, \"spans_contains\": {}, \"spans_prefix\": {}, \"spans_phrase\": {}}}", run(Text::contains(t)), run(Text::prefix(t)), run(Text::phrase(t)));
        }
    }
}
