//! A stored span read in its unpacked block. `StoreReader::get` copies every value three times before the text of an
//! answer is made: out of the block, into the document, and out of it again. For a trace of long texts these copies
//! were nearly all of the work of `get_trace`. Here a document is looked at once, in place (`Parts`), and only what the
//! answer keeps is copied, once.
//!
//! The rules (which value is which field of a `Span`, what a text is made of) are here once, for a document in its block
//! (`Stored`) and for one in memory (`TantivyDocument`: a test, a copy that a rebuild makes).

use tantivy::directory::OwnedBytes;
use tantivy::schema::document::{CompactDocValue, ReferenceValue, ReferenceValueLeaf as Leaf};
use tantivy::schema::{Field, OwnedValue, Value as _};
use tantivy::store::StoreReader;
use tantivy::{DocId, TantivyDocument};

use crate::scan_stream::store_stream::{doc_start, object, value, Head, Slice};
use crate::span::{dollars, Fields, Span, Status};
use crate::{Error, Result};

/// A stored document as the bytes of its block. It keeps the whole block in memory: let it go after each document.
pub(crate) struct Stored(OwnedBytes);

/// One value of a stored document, as far as a span needs it. A text is not read yet: `text` says if it is one.
pub(crate) enum Val<'d> {
    Text(&'d [u8]),
    I64(i64),
    U64(u64),
    Bool(bool),
    Object(Object<'d>),
    Other,
}

/// The attributes, not read yet.
#[derive(Clone, Copy)]
pub(crate) enum Object<'d> {
    Stored(&'d [u8]),
    Memory(CompactDocValue<'d>),
}

impl Object<'_> {
    fn json(self) -> Result<serde_json::Value> {
        match self {
            Object::Stored(bytes) => object(&mut Slice { bytes, at: 0 }),
            Object::Memory(v) => Ok(serde_json::to_value(OwnedValue::from(v)).unwrap_or_default()),
        }
    }
}

/// A document that gives its values one after the other.
pub(crate) trait Values {
    fn each<'d>(&'d self, see: impl FnMut(Field, Val<'d>)) -> Result<()>;
}

impl Stored {
    pub(crate) fn read(store: &StoreReader, doc: DocId) -> Result<Stored> {
        Ok(Stored(store.get_document_bytes(doc)?))
    }
}

impl Values for Stored {
    fn each<'d>(&'d self, mut see: impl FnMut(Field, Val<'d>)) -> Result<()> {
        let bytes = self.0.as_slice();
        let mut b = Slice { bytes, at: 0 };
        for _ in 0..doc_start(&mut b)? {
            let at = b.at + 4; // after the number of the field: the type of the value
            let (field, head) = value(&mut b)?;
            let val = match head {
                Head::Text(len) => Val::Text(b.take(len)?),
                Head::I64(v) => Val::I64(v),
                Head::U64(v) => Val::U64(v),
                Head::Bool(v) => Val::Bool(v),
                Head::Object => Val::Object(Object::Stored(&bytes[at..b.at])),
                Head::Other => Val::Other,
            };
            see(Field::from_field_id(field), val);
        }
        Ok(())
    }
}

impl Values for TantivyDocument {
    fn each<'d>(&'d self, mut see: impl FnMut(Field, Val<'d>)) -> Result<()> {
        for (field, v) in self.field_values() {
            let val = match v.as_value() {
                ReferenceValue::Leaf(Leaf::Str(t)) => Val::Text(t.as_bytes()),
                ReferenceValue::Leaf(Leaf::U64(n)) => Val::U64(n),
                ReferenceValue::Leaf(Leaf::I64(n)) => Val::I64(n),
                ReferenceValue::Leaf(Leaf::Bool(b)) => Val::Bool(b),
                ReferenceValue::Object(_) => Val::Object(Object::Memory(v)),
                _ => Val::Other,
            };
            see(field, val);
        }
        Ok(())
    }
}

/// The bytes of a stored text as a text.
pub(crate) fn text(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, "the store is damaged: a stored text is not UTF-8")))
}

/// The first `n` characters of a stored text: only the bytes that can hold them are looked at.
pub(crate) fn first(bytes: &[u8], n: usize) -> Result<&str> {
    if bytes.len() <= n {
        return text(bytes); // a character has at least one byte
    }
    let part = &bytes[..bytes.len().min(n.saturating_mul(4))];
    let good = match std::str::from_utf8(part) {
        Ok(t) => t,
        // The part ends inside a character: that character is not one of the first `n`.
        Err(e) if e.error_len().is_none() && part.len() < bytes.len() => text(&part[..e.valid_up_to()])?,
        Err(_) => return text(bytes).map(|_| ""), // an error: the whole is not UTF-8
    };
    Ok(good.char_indices().nth(n).map_or(good, |(end, _)| &good[..end]))
}

/// What a span is made of, looked up in one walk over the values of its document. The first value of a field counts.
pub(crate) struct Parts<'d> {
    texts: [Option<&'d [u8]>; TEXTS],
    numbers: [Option<u64>; NUMBERS],
    started_at: Option<i64>,
    ended_at: Option<i64>,
    cost_computed: Option<bool>,
    attributes: Option<Object<'d>>,
    tags: Vec<&'d [u8]>,
    /// The values of the input and of the output that are not empty (an empty one is a gap): the text of a span with
    /// no pieces, or the own pieces in their order.
    pub vals: [Vec<&'d [u8]>; 2],
    /// The end bytes of a text that is cut.
    pub ends: [&'d [u8]; 2],
    /// The stored previews (docs/DESIGN-PIECES.md 5.3).
    pub previews: [Option<&'d [u8]>; 2],
    /// The document has a value of the input or of the output, also an empty one. A packed span must have none (rule
    /// I4 of docs/pack-design.md; owners.rs `packed_texts`).
    pub has_text: bool,
}

const TEXTS: usize = 13;
const NUMBERS: usize = 9;
/// The places of three costs in `Parts::numbers`.
const COSTS: [usize; 3] = [2, 7, 8];

impl<'d> Parts<'d> {
    pub(crate) fn of(fs: &Fields, d: &'d impl Values) -> Result<Parts<'d>> {
        let texts = [
            fs.trace_id, fs.span_id, fs.parent_span_id, fs.name, fs.kind, fs.model, fs.user_id, fs.session_id, fs.service, fs.environment, fs.status, fs.error, fs.events,
        ];
        let numbers = [
            fs.input_tokens, fs.output_tokens, fs.cost_nanos, fs.cache_read_tokens, fs.cache_write_tokens, fs.reasoning_tokens, fs.first_token_ms, fs.input_cost_nanos,
            fs.output_cost_nanos,
        ];
        let mut p = Parts {
            texts: [None; TEXTS],
            numbers: [None; NUMBERS],
            started_at: None,
            ended_at: None,
            cost_computed: None,
            attributes: None,
            tags: Vec::new(),
            vals: [Vec::new(), Vec::new()],
            ends: [&[]; 2],
            previews: [None; 2],
            has_text: false,
        };
        let which = |of: &[Field; 2], field: Field| of.iter().position(|f| *f == field);
        d.each(|field, val| match val {
            Val::Text(t) => {
                if let Some(w) = which(&[fs.input, fs.output], field) {
                    p.has_text = true;
                    if !t.is_empty() {
                        p.vals[w].push(t);
                    }
                } else if let Some(i) = texts.iter().position(|f| *f == field) {
                    p.texts[i].get_or_insert(t);
                } else if field == fs.tags {
                    p.tags.push(t);
                } else if let Some(w) = which(&fs.r_end, field) {
                    p.ends[w] = t;
                } else if let Some(w) = which(&fs.pv, field) {
                    p.previews[w].get_or_insert(t);
                }
            }
            Val::U64(n) => {
                if let Some(i) = numbers.iter().position(|f| *f == field) {
                    p.numbers[i].get_or_insert(n);
                }
            }
            Val::I64(t) if field == fs.started_at => {
                p.started_at.get_or_insert(t);
            }
            Val::I64(t) if field == fs.ended_at => {
                p.ended_at.get_or_insert(t);
            }
            Val::Bool(b) if field == fs.cost_computed => {
                p.cost_computed.get_or_insert(b);
            }
            Val::Object(o) if field == fs.attributes => {
                p.attributes.get_or_insert(o);
            }
            _ => {}
        })?;
        Ok(p)
    }

    pub(crate) fn trace_id(&self) -> String {
        self.name_of(0)
    }

    pub(crate) fn span_id(&self) -> String {
        self.name_of(1)
    }

    /// For the text of an error.
    fn name_of(&self, i: usize) -> String {
        String::from_utf8_lossy(self.texts[i].unwrap_or_default()).into_owned()
    }

    pub(crate) fn started_at(&self) -> i64 {
        self.started_at.unwrap_or_default()
    }

    /// The values of text `which` that are not empty.
    pub(crate) fn texts(&self, which: usize) -> Result<Vec<&'d str>> {
        self.vals[which].iter().map(|v| text(v)).collect()
    }

    /// Text `which` as the document alone gives it: its values one after the other, then its end bytes. The whole text,
    /// unless a pointer is in it. Exactly its bytes: the string of a text goes into the answer, and one that grew keeps
    /// up to as much room again (D611).
    pub(crate) fn text(&self, which: usize) -> Result<String> {
        let (vals, end) = (&self.vals[which], self.ends[which]);
        let mut out = String::with_capacity(vals.iter().map(|v| v.len()).sum::<usize>() + end.len());
        for v in vals.iter().chain([&end]) {
            out.push_str(text(v)?);
        }
        Ok(out)
    }

    /// The first `n` characters of text `which` as the document alone gives it.
    pub(crate) fn text_start(&self, which: usize, n: usize) -> Result<String> {
        let (mut out, mut left) = (String::new(), n);
        for v in self.vals[which].iter().chain([&self.ends[which]]) {
            if left == 0 {
                break;
            }
            let t = first(v, left)?;
            out.push_str(t);
            left -= t.chars().count();
        }
        Ok(out)
    }

    /// The span. `texts`: the input and the output, for a text that the document alone does not give (a pointer is in
    /// it); None: `Parts::text`.
    ///
    /// An error: the stored text of `events` cannot be read as JSON. The store wrote that text itself (`Fields::to_doc`),
    /// so with a store of this build it does not happen: an accepted span has at most 64 levels, and a span that
    /// an older build took as JSON has at most 126, which the reader reads (test
    /// `the_events_of_an_older_build_read_back`). It can happen for a span that Rust code gave to an older build
    /// with 128 levels or more, and for a damaged file. Then the read fails and names the span. (Before, such a
    /// span came back with NO events, without a word: a wrong answer, and a wrong export.)
    pub(crate) fn span(&self, texts: [Option<String>; 2]) -> Result<Span> {
        let s = |i: usize| self.texts[i].map(|t| text(t).map(str::to_owned)).transpose();
        let cost = |i: usize| self.numbers[COSTS[i]].map(|n| n as f64 / 1e9);
        let n = |i: usize| self.numbers[i].unwrap_or_default();
        let events = match self.texts[12] {
            None => None,
            Some(e) => Some(crate::json::from_str(text(e)?).map_err(|e| {
                let what = format!("the stored events of span {:?} of trace {:?} cannot be read ({e})", self.span_id(), self.trace_id());
                Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, what))
            })?),
        };
        let [input, output] = texts;
        let whole = |given: Option<String>, w: usize| given.map_or_else(|| self.text(w), Ok);
        Ok(Span {
            trace_id: s(0)?.unwrap_or_default(),
            span_id: s(1)?.unwrap_or_default(),
            parent_span_id: s(2)?,
            name: s(3)?.unwrap_or_default(),
            kind: s(4)?.unwrap_or_default(),
            model: s(5)?,
            user_id: s(6)?,
            session_id: s(7)?,
            service: s(8)?,
            environment: s(9)?,
            tags: self.tags.iter().map(|t| text(t).map(str::to_owned)).collect::<Result<_>>()?,
            started_at: self.started_at(),
            ended_at: self.ended_at,
            input_tokens: n(0),
            output_tokens: n(1),
            cost: cost(0),
            status: match self.texts[10] {
                Some(b"ok") => Status::Ok,
                Some(b"error") => Status::Error,
                _ => Status::Unset,
            },
            error: s(11)?,
            input: whole(input, 0)?,
            output: whole(output, 1)?,
            attributes: self.attributes.map(Object::json).transpose()?,
            events,
            cache_read_tokens: n(3),
            cache_write_tokens: n(4),
            reasoning_tokens: n(5),
            time_to_first_token_ms: self.numbers[6],
            input_cost: cost(1),
            output_cost: cost(2),
            cost_computed: self.cost_computed.unwrap_or(false),
        })
    }

    /// The span as `export` gives it: its costs as dollars that `write` turns back into the stored whole nano-dollars
    /// (`dollars`).
    pub(crate) fn exact_span(&self, texts: [Option<String>; 2]) -> Result<Span> {
        let mut span = self.span(texts)?;
        (span.cost, span.input_cost, span.output_cost) = COSTS.map(|i| self.numbers[i].map(dollars)).into();
        Ok(span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::schema;

    /// A span read from its block is the span that was written, and the one that the document in memory gives: every
    /// field set and not set, characters of one to four bytes, attributes with every kind of JSON value, a cost that
    /// `n / 1e9` does not give back. The first characters of a text are those of the whole text, for every count.
    #[test]
    fn a_span_in_its_block_is_the_span_that_was_written() {
        let index = tantivy::Index::create_in_ram(schema());
        crate::tokenizer::register(&index);
        let fs = Fields::new(&index.schema()).unwrap();
        let mut full = Span::new("trace é", "span 日本", "model_generation", -5);
        (full.parent_span_id, full.name, full.model) = (Some("p".into()), "name".into(), Some("m".into()));
        (full.user_id, full.session_id, full.service, full.environment) = (Some("u".into()), Some("s".into()), Some("sv".into()), Some("e".into()));
        (full.tags, full.ended_at) = (vec!["a".into(), "".into(), "b".into()], Some(7));
        (full.input_tokens, full.output_tokens, full.cache_read_tokens, full.cache_write_tokens, full.reasoning_tokens) = (10, 20, 3, 4, 5);
        (full.time_to_first_token_ms, full.cost, full.input_cost, full.output_cost, full.cost_computed) = (Some(9), Some(4300341.406454789), Some(0.5), Some(0.0), true);
        (full.status, full.error) = (Status::Error, Some("it failed".into()));
        (full.input, full.output) = ("aé日🙂 text\n".repeat(5), "x".into());
        full.attributes = Some(serde_json::json!({"n": null, "t": true, "f": false, "i": -3, "u": u64::MAX, "x": 1.5, "s": "é\u{0}", "a": [1, [], {}, "two"], "o": {"k": {"k": [false]}}}));
        full.events = Some(serde_json::json!([{"name": "e", "at": 1}, 2.5]));
        let spans = [full, Span::new("t", "s", "k", 1), Span { status: Status::Ok, output: "only an output".into(), ..Span::new("t", "s2", "k", 2) }];
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 20 << 20).unwrap();
        for s in &spans {
            w.add_document(fs.to_doc(s.clone(), [None, None]).unwrap().0).unwrap();
        }
        w.commit().unwrap();
        let s = index.reader().unwrap().searcher();
        for (doc, want) in spans.iter().enumerate() {
            let store = s.store_reader(0);
            let (stored, memory) = (Stored::read(store, doc as u32).unwrap(), store.get::<TantivyDocument>(doc as u32).unwrap());
            let (stored, memory) = (Parts::of(&fs, &stored).unwrap(), Parts::of(&fs, &memory).unwrap());
            let nanos = |s: &Span| [s.cost, s.input_cost, s.output_cost].map(|c| c.map(crate::span::nanos));
            let exact = stored.exact_span([None, None]).unwrap();
            assert_eq!((exact.clone(), nanos(&exact)), (memory.exact_span([None, None]).unwrap(), nanos(want)));
            assert_eq!(Span { cost: want.cost, ..stored.span([None, None]).unwrap() }, *want);
            assert_eq!(stored.span([None, None]).unwrap(), memory.span([None, None]).unwrap());
            assert_eq!(stored.span([Some("given".into()), None]).unwrap(), Span { input: "given".into(), ..memory.span([None, None]).unwrap() });
            for (which, whole) in [&want.input, &want.output].into_iter().enumerate() {
                for n in 0..whole.chars().count() + 3 {
                    assert_eq!(stored.text_start(which, n).unwrap(), whole.chars().take(n).collect::<String>(), "{n} characters");
                }
            }
        }
    }

    /// Bytes that are no text are an error, never a shorter text; an end of the bytes that were looked at inside a
    /// character is none.
    #[test]
    fn bytes_that_are_no_text_are_an_error() {
        assert!(text(b"ab\xff").is_err() && first(b"ab\xffcd", 3).is_err() && first(b"ab\xf0\x9f", 3).is_err());
        assert_eq!((first("ab🙂🙂".as_bytes(), 1).unwrap(), first("aaa🙂".as_bytes(), 1).unwrap(), first("é日🙂a".as_bytes(), 3).unwrap()), ("a", "a", "é日🙂"));
    }
}
