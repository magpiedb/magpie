//! Texts that start with the text of an earlier document (a change of Magpie: CHANGES-FROM-TANTIVY.md, 2).
//!
//! A step of an agent run holds the whole chat until then, so the text of step 10 is the text of step 9 and some more.
//! The writer of a segment would read, look up and store each word of the chat ten times. With this module it does it
//! once:
//!
//! - **While documents come in** (`Repeats`): the last text of each chat is kept. When a new text starts with the same
//!   bytes, the document gets a LINK: "my words up to position `cut` are those of document `parent`", and only the rest
//!   of the text goes through the tokenizer and into the posting lists in memory.
//! - **When the segment is written** (`Tree`): the posting list of a term is made from the documents that hold the term
//!   in their own part, and from the links that hand it on. The bytes of the segment are the same as without links: the
//!   links are in memory only, for as long as the segment is written.
//!
//! **Where a text may be cut.** Only for a tokenizer that was registered with `TokenizerManager::register_restartable`,
//! and only where a word of the earlier text ends (a MARK) and the new text goes on there with an ASCII byte that is
//! neither a letter nor a digit, or ends there. The bytes of the two texts are compared, all of them: a hash only says
//! which earlier text to look at.
//!
//! **The memory** is bounded (`Repeats::limit`, for all fields of the segment) and is a part of
//! `SegmentWriter::mem_usage`. With more chats than it has room for, some texts are let go (`Repeats::let_one_go`): the
//! next step of such a chat is read in full, and nothing else happens. The writer of the posting lists holds the
//! positions of one term in the documents whose children it did not write yet: `Repeats::max_inherited` bounds them.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io;
use std::sync::atomic::Ordering;

use common::read_u32_vint;
use rustc_hash::{FxBuildHasher, FxHasher};

use crate::postings::{FieldSerializer, COUNTS};
use crate::schema::Field;
use crate::tokenizer::Token;
use crate::{DocId, TERMINATED};

/// A shorter text is never looked up and never kept.
pub(crate) const MIN_TEXT: usize = 256;
/// A link must save at least this much text.
const MIN_LINK: usize = 128;
/// The rungs of a text: its first `MIN_TEXT` bytes, then every multiple of `RUNG` bytes.
const RUNG: usize = 1024;
/// There is at most one mark in this many bytes, and one at the end.
const MARK_SPACING: u32 = 256;
/// A lookup compares the new text with at most this many earlier ones.
const MAX_LOOKS: usize = 8;
/// The texts that are kept take at most this part of the memory budget of the segment ..
const PART_OF_BUDGET: usize = 16;
/// .. and never more than this.
const MAX_LIMIT: usize = 32 << 20;

/// A place in a text where a word ends, and what the writer knew there.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Mark {
    /// The word ends before this byte.
    pub byte: u32,
    /// The position of the next word.
    pub position: u32,
    /// The words of the text until here.
    pub tokens: u32,
    /// `IndexingPosition::end_position`: the largest `position + position_length` until here.
    pub end_position: u32,
}

/// The words of `doc` with a position under `cut` are those of `parent`.
#[derive(Clone, Copy, Debug)]
struct Link {
    doc: DocId,
    parent: DocId,
    cut: u32,
}

/// The links of one field.
#[derive(Default)]
pub(crate) struct Links {
    /// In the order of the documents.
    list: Vec<Link>,
    /// The words that came with the links, for all documents.
    pub tokens: u64,
}

/// One text that is kept.
#[derive(Default)]
struct Known {
    field: u32,
    doc: DocId,
    text: Vec<u8>,
    marks: Vec<Mark>,
    /// The hash of the text up to each rung.
    rungs: Vec<u64>,
    /// The number of its last use.
    used: u64,
}

impl Known {
    fn bytes(&self) -> usize {
        // A rung has an entry in the table too.
        self.text.capacity()
            + self.marks.capacity() * std::mem::size_of::<Mark>()
            + self.rungs.capacity() * 8
            + self.rungs.len() * 32
            + std::mem::size_of::<Known>()
    }
}

/// The end of rung `i`.
fn rung_end(i: usize) -> usize {
    if i == 0 {
        MIN_TEXT
    } else {
        i * RUNG
    }
}

/// How many rungs end at `len` or before.
fn rungs_in(len: usize) -> usize {
    if len < MIN_TEXT {
        0
    } else {
        1 + len / RUNG
    }
}

/// The length of the common start of two texts.
fn common_start(a: &[u8], b: &[u8]) -> usize {
    let len = a.len().min(b.len());
    let (a, b) = (&a[..len], &b[..len]);
    let mut at = 0;
    while at + RUNG <= len && a[at..at + RUNG] == b[at..at + RUNG] {
        at += RUNG;
    }
    while at + 8 <= len && a[at..at + 8] == b[at..at + 8] {
        at += 8;
    }
    while at < len && a[at] == b[at] {
        at += 1;
    }
    at
}

/// The texts and the links of one segment.
pub(crate) struct Repeats {
    /// By field.
    links: Vec<Links>,
    slots: Vec<Known>,
    /// The hash of a rung: the slot of the text that was used last of those that have it. (The keys are hashes already.)
    table: HashMap<u64, u32, FxBuildHasher>,
    uses: u64,
    /// The state of the picks of `let_one_go`. It starts with the same number each time: the same documents give the
    /// same links.
    picks: u64,
    bytes: usize,
    limit: usize,
    /// The words of all links, and the most of them.
    inherited: u64,
    max_inherited: u64,
    seed: u64,
    /// The bytes of the texts that were taken from an earlier text.
    linked_bytes: u64,
    /// For the marks of the next text.
    marks: Vec<Mark>,
}

/// What `Repeats::start` found for a text.
pub(crate) struct Start {
    /// Where the tokenizer starts: the beginning of the text, or the mark of the link.
    pub from: Mark,
    slot: Option<u32>,
}

impl Repeats {
    /// `budget`: the memory of the writer of the segment.
    pub fn new(budget: usize, num_fields: usize) -> Repeats {
        Repeats {
            links: (0..num_fields).map(|_| Links::default()).collect(),
            slots: Vec::new(),
            table: HashMap::default(),
            uses: 0,
            picks: 1,
            bytes: 0,
            limit: (budget / PART_OF_BUDGET).min(MAX_LIMIT),
            inherited: 0,
            // A segment that takes its text from links does not fill its memory, so something else must end them.
            max_inherited: budget as u64,
            // Nobody can make texts that meet in the table. (They would cost time only: the bytes decide.)
            seed: RandomState::new().build_hasher().finish(),
            linked_bytes: 0,
            marks: Vec::new(),
        }
    }

    pub fn mem_usage(&self) -> usize {
        self.bytes
            + self
                .links
                .iter()
                .map(|links| links.list.capacity() * std::mem::size_of::<Link>())
                .sum::<usize>()
    }

    /// The links, by field. The texts are let go: the segment is written now.
    pub fn finish(self) -> Vec<Links> {
        let linked: usize = self.links.iter().map(|links| links.list.len()).sum();
        if linked > 0 {
            COUNTS.linked_docs.fetch_add(linked as u64, Ordering::Relaxed);
            COUNTS.linked_bytes.fetch_add(self.linked_bytes, Ordering::Relaxed);
        }
        self.links
    }

    /// The hash of rung `i` of a text, from the hash of the rung before it.
    fn rung(&self, field: u32, before: Option<u64>, text: &[u8], i: usize) -> u64 {
        let from = if i == 0 { 0 } else { rung_end(i - 1) };
        let mut hasher = FxHasher::default();
        hasher.write_u64(before.unwrap_or(self.seed ^ u64::from(field)));
        hasher.write(&text[from..rung_end(i)]);
        hasher.finish()
    }

    /// The kept text that has the longest start in common with `text`, and the length of that start.
    fn find(&self, field: u32, text: &[u8]) -> Option<(u32, usize)> {
        let mut best: Option<(u32, usize)> = None;
        for _ in 0..MAX_LOOKS {
            // The first rung that ends after what the two texts have in common: is there a text that has it too?
            // (Rungs before it are the same in both, so their hashes are known.)
            let (i, before) = match best {
                None => (0, None),
                Some((slot, len)) => {
                    let i = rungs_in(len);
                    (i, i.checked_sub(1).map(|i| self.slots[slot as usize].rungs[i]))
                }
            };
            if rung_end(i) > text.len() {
                return best;
            }
            let Some(&slot) = self.table.get(&self.rung(field, before, text, i)) else {
                return best;
            };
            let known = &self.slots[slot as usize];
            let len = common_start(text, &known.text);
            if known.field != field || best.is_some_and(|(_, longest)| longest >= len) {
                return best; // two texts with one hash
            }
            best = Some((slot, len));
        }
        best
    }

    /// Looks for an earlier text that `text` starts with, makes the link, and keeps `text` in its place.
    /// `Repeats::end` must follow when the words after `Start::from` were read.
    pub fn start(&mut self, field: Field, doc: DocId, text: &str) -> Start {
        let (field, text) = (field.field_id(), text.as_bytes());
        let nothing = Start {
            from: Mark::default(),
            slot: None,
        };
        if text.len() > i32::MAX as usize || self.inherited >= self.max_inherited {
            return nothing;
        }
        let found = self.find(field, text);
        let mut from = Mark::default();
        let mut marks = 0;
        if let Some((slot, len)) = found {
            let known = &self.slots[slot as usize];
            marks = known.marks.partition_point(|m| m.byte as usize <= len);
            // A word that ends in the old text must end in the new one too.
            let ends_at = |at: usize| {
                at == text.len() || (text[at].is_ascii() && !text[at].is_ascii_alphanumeric())
            };
            while marks > 0 && !ends_at(known.marks[marks - 1].byte as usize) {
                marks -= 1;
            }
            if marks > 0 && known.marks[marks - 1].byte as usize >= MIN_LINK {
                from = known.marks[marks - 1];
                let links = &mut self.links[field as usize];
                links.list.push(Link {
                    doc,
                    parent: known.doc,
                    cut: from.position,
                });
                links.tokens += u64::from(from.tokens);
                self.inherited += u64::from(from.tokens);
                self.linked_bytes += u64::from(from.byte);
            } else {
                marks = 0;
            }
        }
        // Too large to keep: an older text of the same chat goes on being the one that is known.
        if text.len() + text.len() / 8 > self.limit {
            return Start { from, slot: None };
        }
        // The next step of a chat takes the place of the step before it. A text that shares only its beginning with the
        // one that was found (the system prompt of an agent) gets a place of its own.
        let slot = match found {
            Some((slot, len))
                if marks > 0 && len >= self.slots[slot as usize].text.len() / 4 * 3 =>
            {
                self.grow(slot, field, text, len, marks);
                slot
            }
            _ => self.add(field, text, found, marks),
        };
        self.uses += 1;
        let known = &mut self.slots[slot as usize];
        (known.field, known.doc, known.used) = (field, doc, self.uses);
        for &rung in &known.rungs {
            self.table.insert(rung, slot);
        }
        Start {
            from,
            slot: Some(slot),
        }
    }

    /// The text of `slot` becomes `text`, which starts with `len` bytes of it and with its first `marks` marks.
    fn grow(&mut self, slot: u32, field: u32, text: &[u8], len: usize, marks: usize) {
        let mut known = std::mem::take(&mut self.slots[slot as usize]);
        self.bytes -= known.bytes();
        for rung in known.rungs.drain(rungs_in(len)..) {
            if self.table.get(&rung) == Some(&slot) {
                self.table.remove(&rung);
            }
        }
        known.text.truncate(len);
        if known.text.capacity() < text.len() {
            // An eighth more than it needs, not twice as much (`Vec`): the room is for texts.
            known.text.reserve_exact(text.len() - len + text.len() / 8);
        }
        known.text.extend_from_slice(&text[len..]);
        known.marks.truncate(marks);
        self.climb(field, &mut known);
        self.bytes += known.bytes();
        self.slots[slot as usize] = known;
    }

    /// Keeps a text in a new slot. `found`: a kept text with a common start of this length, whose first `marks` marks
    /// hold for this text.
    fn add(
        &mut self,
        field: u32,
        text: &[u8],
        found: Option<(u32, usize)>,
        marks: usize,
    ) -> u32 {
        let mut known = Known {
            text: text.to_vec(),
            ..Known::default()
        };
        if let Some((other, len)) = found {
            let other = &self.slots[other as usize];
            known.rungs.extend_from_slice(&other.rungs[..rungs_in(len)]);
            known.marks.extend_from_slice(&other.marks[..marks]);
        }
        self.climb(field, &mut known);
        self.bytes += known.bytes();
        self.slots.push(known);
        self.slots.len() as u32 - 1
    }

    /// The rungs of a text that are not there yet.
    fn climb(&self, field: u32, known: &mut Known) {
        for i in known.rungs.len()..rungs_in(known.text.len()) {
            let rung = self.rung(field, known.rungs.last().copied(), &known.text, i);
            known.rungs.push(rung);
        }
    }

    /// Collects the marks of the part of `text` that is read now.
    pub fn marks<'a>(&mut self, start: &Start, text: &'a str) -> Marks<'a> {
        let mut list = std::mem::take(&mut self.marks);
        list.clear();
        Marks {
            text: text.as_bytes(),
            from: start.from,
            list,
            last: Mark::default(),
            next: start.from.byte + MARK_SPACING,
        }
    }

    /// The words of the text after `Start::from` were read.
    pub fn end(&mut self, start: Start, mut marks: Marks<'_>) {
        marks.end();
        if let Some(slot) = start.slot {
            let known = &mut self.slots[slot as usize];
            self.bytes -= known.bytes();
            known.marks.extend_from_slice(&marks.list);
            self.bytes += known.bytes();
        }
        self.marks = marks.list;
        while self.bytes > self.limit {
            self.let_one_go();
        }
    }

    /// Lets a text go: the older one of two that are picked by chance. Not simply the oldest one: when chats take turns,
    /// and there is room for all of them but one, the oldest text is always the one that comes next, and none would be
    /// found. The text of this document stays, when there is another one.
    fn let_one_go(&mut self) {
        let mut pick = || {
            self.picks = self.picks.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            ((self.picks >> 33) as usize) % self.slots.len()
        };
        let (mut slot, other) = (pick(), pick());
        if self.slots[other].used < self.slots[slot].used {
            slot = other;
        }
        if self.slots[slot].used == self.uses && self.slots.len() > 1 {
            slot = (slot + 1) % self.slots.len();
        }
        let known = self.slots.swap_remove(slot);
        self.bytes -= known.bytes();
        for rung in known.rungs {
            if self.table.get(&rung) == Some(&(slot as u32)) {
                self.table.remove(&rung);
            }
        }
        // The last text took its place.
        if let Some(moved) = self.slots.get(slot) {
            let before = self.slots.len() as u32;
            for rung in &moved.rungs {
                if let Some(at) = self.table.get_mut(rung).filter(|at| **at == before) {
                    *at = slot as u32;
                }
            }
        }
    }
}

/// Collects the marks of a text while its words are read.
pub(crate) struct Marks<'a> {
    /// The whole text: the places of `list` and `last` are places in it.
    text: &'a [u8],
    /// Where the words start that are read now.
    pub from: Mark,
    list: Vec<Mark>,
    /// After the last word.
    last: Mark,
    /// The next mark comes at this byte or after it.
    next: u32,
}

impl Marks<'_> {
    /// A word went into the index, at this position of the document. `tokens`, `end_position`: the same as in `Mark`,
    /// with this word.
    #[inline]
    pub fn word(&mut self, token: &Token, position: u32, tokens: u32, end_position: u32) {
        // Two words can have one position (a word with the letter of an escape, and without it): the mark is after both.
        if self.last.byte >= self.next && position >= self.last.position {
            self.push();
        }
        // A word with no place in the text ends nowhere.
        let byte = match token.offset_to as u32 {
            0 => 0,
            to => self.from.byte + to,
        };
        self.last = Mark {
            byte,
            position: position + 1,
            tokens,
            end_position,
        };
    }

    fn push(&mut self) {
        self.list.push(self.last);
        self.next = self.last.byte + MARK_SPACING;
    }

    fn end(&mut self) {
        debug_assert!(self.last.byte as usize <= self.text.len());
        if self.last.byte > 0 && self.list.last() != Some(&self.last) {
            self.push();
        }
    }
}

/// The links of a field, ready for the writer of its posting lists.
pub(crate) struct Tree {
    /// The children of document `d`: `children[first[d]..first[d + 1]]`, each with its cut, the largest cut first.
    first: Vec<u32>,
    children: Vec<(DocId, u32)>,
}

impl Tree {
    /// None: the field has no links.
    pub fn new(links: &Links) -> Option<Tree> {
        let links = &links.list;
        let num_docs = links.last()?.doc as usize + 1;
        let mut first = vec![0u32; num_docs + 1];
        for link in links {
            first[link.parent as usize + 1] += 1;
        }
        for d in 1..first.len() {
            first[d] += first[d - 1];
        }
        let mut next = first.clone();
        let mut children = vec![(0, 0); links.len()];
        for link in links {
            let at = &mut next[link.parent as usize];
            children[*at as usize] = (link.doc, link.cut);
            *at += 1;
        }
        for d in 0..num_docs {
            let children = &mut children[first[d] as usize..first[d + 1] as usize];
            if children.len() > 1 {
                children.sort_unstable_by_key(|&(doc, cut)| (Reverse(cut), doc));
            }
        }
        Some(Tree { first, children })
    }

    fn children(&self, doc: DocId) -> &[(DocId, u32)] {
        match self.first.get(doc as usize..doc as usize + 2) {
            Some(range) => &self.children[range[0] as usize..range[1] as usize],
            None => &[],
        }
    }
}

/// Writes the posting lists of a field with links, one after the other.
pub(crate) struct TreeWriter {
    tree: Tree,
    /// The documents that get positions from their parent and are not written yet: the document, its parent, the cut.
    waiting: BinaryHeap<Reverse<(DocId, DocId, u32)>>,
    /// By document, for those with a child in `waiting`: the place in `lists`.
    place: Vec<u32>,
    /// The positions of a document, and how many of its children wait.
    lists: Vec<(Vec<u32>, u32)>,
    free: Vec<u32>,
    deltas: Vec<u32>,
}

impl TreeWriter {
    pub fn new(tree: Tree) -> TreeWriter {
        TreeWriter {
            waiting: BinaryHeap::new(),
            place: vec![0; tree.first.len()],
            lists: Vec::new(),
            free: Vec::new(),
            deltas: Vec::new(),
            tree,
        }
    }

    /// A list for the positions of a document that starts with those of its parent before `cut`.
    fn inherit(&mut self, parent: DocId, cut: u32) -> u32 {
        let place = self.place[parent as usize];
        let (positions, waiting) = &mut self.lists[place as usize];
        *waiting -= 1;
        let keep = positions.partition_point(|&position| position < cut);
        if *waiting == 0 {
            // The last child takes the list over: no copy in a chat where each step has one next step.
            positions.truncate(keep);
            return place;
        }
        let new = self.list();
        let mut inherited = std::mem::take(&mut self.lists[new as usize].0);
        inherited.extend_from_slice(&self.lists[place as usize].0[..keep]);
        self.lists[new as usize].0 = inherited;
        new
    }

    /// An empty list.
    fn list(&mut self) -> u32 {
        self.free.pop().unwrap_or_else(|| {
            self.lists.push(Default::default());
            self.lists.len() as u32 - 1
        })
    }

    /// Writes the posting list of one term. `stream`: what `TfAndPositionRecorder` holds, so the documents with the
    /// term in the part of their text that was read, each with its positions there.
    pub fn write_term<W: io::Write>(
        &mut self,
        mut stream: &[u8],
        serializer: &mut FieldSerializer<'_, W>,
    ) {
        let next_own = |stream: &mut &[u8], before: DocId| match stream.is_empty() {
            true => TERMINATED,
            false => before + read_u32_vint(stream),
        };
        let mut own = next_own(&mut stream, 0);
        loop {
            let waiting = self.waiting.peek().map_or(TERMINATED, |next| next.0 .0);
            let doc = own.min(waiting);
            if doc == TERMINATED {
                break;
            }
            self.deltas.clear();
            if doc != waiting && self.tree.children(doc).is_empty() {
                // Nothing to take and nothing to give.
                let mut last = 0;
                while let Some(position) = next_position(&mut stream) {
                    self.deltas.push(position - last);
                    last = position;
                }
                serializer.write_doc(doc, self.deltas.len() as u32, &self.deltas);
                own = next_own(&mut stream, doc);
                continue;
            }
            let place = match self.waiting.peek() {
                Some(&Reverse((next, parent, cut))) if next == doc => {
                    self.waiting.pop();
                    self.inherit(parent, cut)
                }
                _ => self.list(),
            };
            let (positions, num_waiting) = &mut self.lists[place as usize];
            if own == doc {
                while let Some(position) = next_position(&mut stream) {
                    positions.push(position);
                }
                own = next_own(&mut stream, doc);
            }
            self.deltas.push(positions[0]);
            self.deltas
                .extend(positions.windows(2).map(|pair| pair[1] - pair[0]));
            serializer.write_doc(doc, positions.len() as u32, &self.deltas);
            for &(child, cut) in self.tree.children(doc) {
                if positions[0] >= cut {
                    break; // and so are the cuts after it
                }
                self.waiting.push(Reverse((child, doc, cut)));
                *num_waiting += 1;
            }
            if *num_waiting > 0 {
                self.place[doc as usize] = place;
            } else {
                positions.clear();
                self.free.push(place);
            }
        }
    }
}

/// The next position of a document. `TfAndPositionRecorder` writes each plus one, then 0; the last document of a term
/// has no 0.
#[inline]
fn next_position(stream: &mut &[u8]) -> Option<u32> {
    if stream.is_empty() {
        return None;
    }
    read_u32_vint(stream).checked_sub(1)
}
