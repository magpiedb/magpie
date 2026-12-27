//! The text of a frame: which piece of text each row has, and which rows have a part of a question.
//!
//! The inputs of a run are a tree. A row names an earlier row and how much it shares with it. A NODE is a piece of
//! text that nobody cuts: the input of a row is the nodes from the root to its last node. Each cut is right after a
//! plain sign (or shares a whole text), so the words of a text are the words of its nodes, one after the other, and a
//! node that holds a match gives it to every row below it. No row takes over anything of a text it does not have.
use crate::rules::{matcher, plain, words, Need, Needs};
use crate::util::*;

pub const NONE: u32 = u32::MAX;
pub struct Node { pub parent: u32, pub from: u32, pub to: u32 }
/// The last node of the input (NONE: an empty input), and the place of the output in the outputs of the run.
pub struct Row { pub node: u32, pub out: (u32, u32) }
/// `main`: the first row of the last tree of the run, most often the largest (`runs.rs` `tree_order`).
pub struct Layout { pub nodes: Vec<Node>, pub rows: Vec<Row>, pub main: usize, /// rows with an input that shares nothing with an earlier row
    pub roots: Vec<usize> }

impl Layout {
    /// Reads the heads of `n` rows. `rests`: the rests of their inputs start here; `outs`: the bytes of outputs that are
    /// left. How many of both they take: the last two numbers.
    pub fn read(head: &mut &[u8], n: usize, rests: &[u8], outs: usize) -> Res<(Layout, usize, usize)> {
        let mut left = (rests.len(), outs);
        // per row: the distance, the start of its own rest in its input, the place and length of the rest, the output
        let mut r: Vec<(usize, u64, u32, u32, u32, u32)> = Vec::with_capacity(n);
        let (mut t, mut o) = (0u32, 0u32);
        for i in 0..n {
            let d = upto(head, i, "rows between a row and its earlier row")?;
            let start = if d > 0 { let p = &r[i - d]; (p.1 + p.3 as u64).checked_sub(vget(head)?).ok_or("a row of a pack shares too much")? } else { 0 };
            // Each sum of `n` such numbers fits: `n` and the bytes of a frame have a limit.
            let (x, y) = (upto(head, left.0, "bytes in a row")? as u32, upto(head, left.1, "bytes in a row")? as u32);
            left = (left.0 - x as usize, left.1 - y as usize);
            r.push((d, start, t, x, o, y));
            (t, o) = (t + x, o + y);
        }
        // Where each row hangs: a row and a place in its own rest. And where a rest is cut, because a later row stops there.
        let mut hang: Vec<Option<(usize, u32)>> = Vec::with_capacity(n);
        let mut cuts: Vec<Vec<u32>> = vec![vec![]; n];
        for i in 0..n {
            if r[i].0 == 0 || r[i].1 == 0 { hang.push(None); continue }
            let mut a = i - r[i].0;
            while r[i].1 <= r[a].1 { a -= r[a].0 } // a row with no earlier row starts at 0, so this ends
            let x = (r[i].1 - r[a].1) as u32;
            // The rule that the whole search stands on: a shared part ends right after a plain sign, or is all of two
            // equal inputs. `x` is not 0, so this byte is one of the rest of row `a`.
            let p = &r[i - r[i].0];
            if !plain(rests[(r[a].2 + x - 1) as usize]) && !(r[i].1 == p.1 + p.3 as u64 && r[i].3 == 0) { return bad("a row of a pack shares a part that ends inside a word") }
            if x < r[a].3 { cuts[a].push(x) }
            hang.push(Some((a, x)));
        }
        let mut nodes: Vec<Node> = Vec::with_capacity(n);
        let mut first = vec![0u32; n];
        let mut rows = Vec::with_capacity(n);
        for i in 0..n {
            cuts[i].sort_unstable();
            cuts[i].dedup();
            let mut parent = hang[i].map_or(NONE, |(a, x)| first[a] + cuts[a].partition_point(|c| *c < x) as u32);
            first[i] = nodes.len() as u32;
            let mut from = 0;
            if r[i].3 > 0 {
                for to in cuts[i].iter().copied().chain([r[i].3]) {
                    nodes.push(Node { parent, from: r[i].2 + from, to: r[i].2 + to });
                    parent = nodes.len() as u32 - 1;
                    from = to;
                }
            }
            rows.push(Row { node: parent, out: (r[i].4, r[i].4 + r[i].5) });
        }
        let main = r.iter().rposition(|x| x.0 == 0).unwrap_or(0);
        let roots = (0..n).filter(|i| hang[*i].is_none() && r[*i].3 > 0).collect();
        Ok((Layout { nodes, rows, main, roots }, t as usize, o as usize))
    }
    /// For each node the rows that have it, as bits.
    pub fn rows_below(&self) -> Vec<u64> {
        let w = self.rows.len().div_ceil(64);
        let mut b = vec![0u64; w * self.nodes.len()];
        for (i, r) in self.rows.iter().enumerate() { if r.node != NONE { b[r.node as usize * w + (i >> 6)] |= 1 << (i & 63) } }
        for i in (0..self.nodes.len()).rev() {
            let p = self.nodes[i].parent;
            if p != NONE { for k in 0..w { let x = b[i * w + k]; b[p as usize * w + k] |= x } }
        }
        b
    }
    /// Does the input of a row start with `text`?
    pub fn starts(&self, row: usize, tails: &[u8], text: &[u8]) -> bool {
        let (mut path, mut n, mut at) = (vec![], self.rows[row].node, 0);
        while n != NONE { path.push(n); n = self.nodes[n as usize].parent }
        for n in path.iter().rev() {
            let x = &self.nodes[*n as usize];
            let k = ((x.to - x.from) as usize).min(text.len() - at);
            if tails[x.from as usize..][..k] != text[at..at + k] { return false }
            at += k;
            if at == text.len() { return true }
        }
        false
    }
    /// The whole input of a row.
    pub fn input(&self, row: usize, tails: &[u8]) -> Vec<u8> {
        let (mut path, mut n) = (vec![], self.rows[row].node);
        while n != NONE { path.push(n); n = self.nodes[n as usize].parent }
        path.iter().rev().flat_map(|n| tails[self.nodes[*n as usize].from as usize..self.nodes[*n as usize].to as usize].iter().copied()).collect()
    }
}

pub struct ParsedRun<'a> { pub layout: Layout, pub tails: &'a [u8], pub outs: &'a [u8] }
pub struct Parsed<'a> { pub special: u8, pub runs: Vec<ParsedRun<'a>> }
impl<'a> Parsed<'a> {
    /// `runs`: how many rows each run has, and the first row of its main tree, as the directory says.
    pub fn new(plain: &'a [u8], of: impl Iterator<Item = (u32, u32)>) -> Res<Parsed<'a>> {
        let mut b = plain;
        let special = cut(&mut b, 1)?[0];
        if special & !crate::format::SPECIAL != 0 { return bad("a frame of a pack names special characters that are not known") }
        let (h, t) = (upto(&mut b, plain.len(), "bytes in a frame")?, upto(&mut b, plain.len(), "bytes in a frame")?);
        let (mut head, tails) = (cut(&mut b, h)?, cut(&mut b, t)?);
        // Every place where a text is cut must be at a character: tested here, so the search has no error.
        let (tails, outs) = (std::str::from_utf8(tails)?, std::str::from_utf8(b)?);
        let (mut t, mut o, mut runs) = (0, 0, vec![]);
        for (n, main) in of {
            let (layout, x, y) = Layout::read(&mut head, n as usize, &tails.as_bytes()[t..], outs.len() - o)?;
            if layout.main != main as usize { return bad("the main tree of a run is not where the directory says") }
            if !tails.is_char_boundary(t) || !outs.is_char_boundary(o) || layout.nodes.iter().any(|n| !tails.is_char_boundary(t + n.to as usize)) || layout.rows.iter().any(|r| !outs.is_char_boundary(o + r.out.1 as usize)) { return bad("a text of a pack is cut inside a character") }
            runs.push(ParsedRun { layout, tails: &tails.as_bytes()[t..t + x], outs: &outs.as_bytes()[o..o + y] });
            (t, o) = (t + x, o + y);
        }
        if !head.is_empty() || t != tails.len() || o != outs.len() { return bad("a frame of a pack has bytes too many") }
        Ok(Parsed { special, runs })
    }
}

// ---- the search in the text ----

/// The bytes to look for first: every text that has the part has them (one word of it, or a piece of that word).
pub struct Anchor {
    needle: Vec<u8>,
    /// The offset of its word in the part.
    off: usize,
    /// The needle is the whole word, with nothing that may come before it / after it.
    left: bool,
    right: bool,
    /// Two places in the needle: the bytes that are looked at 64 at a time.
    at: (usize, usize),
    /// Texts with these characters have words that the needle does not show (runs.rs `special`).
    special: u8,
}
/// How rare a byte is in text (a rough order of English and code).
fn rare(c: u8) -> usize { b"etaoinsrhldcumfpgwybvkxjqz0123456789".iter().position(|x| *x == c).unwrap_or(40) }
impl Anchor {
    pub fn of(n: &Need) -> Option<Anchor> {
        let needle = needle(&n.word)?;
        let b = needle.as_bytes().to_vec();
        let mut order: Vec<usize> = (0..b.len()).collect();
        order.sort_by_key(|i| std::cmp::Reverse(rare(b[*i])));
        let whole = needle.len() == n.word.len() && needle.is_ascii();
        let has = |c: u8| b.contains(&c);
        Some(Anchor {
            off: n.off as usize, left: whole && !n.before, right: whole && !n.after, at: (order[0], order.get(1).copied().unwrap_or(order[0])),
            special: has(b's') as u8 | (has(b'i') as u8) << 1 | (has(b'k') as u8) << 2, needle: b,
        })
    }
    /// The next place of the needle in `t` from `i` on, in any case.
    fn find(&self, t: &[u8], mut i: usize) -> Option<usize> {
        let n = self.needle.len();
        let (x, y) = self.at;
        // `| 0x20` makes a capital small, and leaves a digit; for bytes that are no letter the needle is compared below.
        let (cx, cy) = (self.needle[x] | 0x20, self.needle[y] | 0x20);
        while i + n <= t.len() {
            let left = t.len() - n + 1 - i;
            if left >= 64 {
                let (a, b): (&[u8; 64], &[u8; 64]) = (t[i + x..i + x + 64].try_into().unwrap(), t[i + y..i + y + 64].try_into().unwrap());
                let mut hit = [0u8; 64];
                for k in 0..64 { hit[k] = ((a[k] | 0x20) == cx) as u8 & ((b[k] | 0x20) == cy) as u8 }
                if hit.iter().fold(0, |m, h| m | h) != 0 {
                    for k in 0..64 { if hit[k] != 0 && t[i + k..i + k + n].eq_ignore_ascii_case(&self.needle) { return Some(i + k) } }
                }
                i += 64;
            } else {
                if t[i..i + n].eq_ignore_ascii_case(&self.needle) { return Some(i) }
                i += 1;
            }
        }
        None
    }
    /// Can the word be here? A look at the byte after it and before it. A word right after a backslash is also found
    /// without the letters of its escape.
    fn fits(&self, t: &[u8], h: usize) -> bool {
        let e = h + self.needle.len();
        if self.right && t.get(e).is_some_and(|c| c.is_ascii_alphanumeric()) { return false }
        if !self.left || h == 0 || !t[h - 1].is_ascii_alphanumeric() { return true }
        (h >= 2 && t[h - 2] == b'\\' && matches!(t[h - 1], b'b' | b'f' | b'n' | b'r' | b't')) || (h >= 6 && t[h - 6] == b'\\' && t[h - 5] == b'u')
    }
}

/// From `h` to the left, at least `need` positions before the word at `h`, to a place where the tokenizer starts anew.
fn left(t: &[u8], lo: usize, h: usize, need: usize) -> (usize, usize) {
    let (mut i, mut seen) = (h, 0);
    while i > lo && !plain(t[i - 1]) { i -= 1 }
    while seen < need && i > lo {
        while i > lo && plain(t[i - 1]) { i -= 1 }
        let mut word = false;
        while i > lo && !plain(t[i - 1]) { i -= 1; word |= t[i].is_ascii_alphanumeric() }
        seen += word as usize; // signs with no ASCII letter between two plain signs may have no position
    }
    (i, seen)
}
/// From `h` to the right, at least `need` positions after the word at `h`, to a plain sign or the end.
fn right(t: &[u8], hi: usize, h: usize, need: usize) -> usize {
    let (mut i, mut seen) = (h, 0);
    while i < hi && !plain(t[i]) { i += 1 }
    while seen < need && i < hi {
        while i < hi && plain(t[i]) { i += 1 }
        let mut word = false;
        while i < hi && !plain(t[i]) { word |= t[i].is_ascii_alphanumeric(); i += 1 }
        seen += word as usize;
    }
    i
}

/// One part of a question on the texts of a pack, with its buffers.
pub struct Finder<'a> { needs: &'a Needs, anchor: Option<Anchor>, m: crate::rules::Matcher, room: [String; 2], pub scanned: u64 }
impl<'a> Finder<'a> {
    pub fn new(needs: &'a Needs, anchor: Option<usize>) -> Finder<'a> {
        Finder { needs, anchor: anchor.and_then(|i| Anchor::of(&needs.list()[i])), m: matcher(needs), room: Default::default(), scanned: 0 }
    }
    /// The words of the pieces, one after the other, as one text: the number of the piece in which the part is whole.
    fn pieces<'t>(&mut self, pieces: impl Iterator<Item = &'t [u8]>) -> Option<usize> {
        self.m.reset();
        let mut base = 0;
        for (i, p) in pieces.enumerate() {
            let (m, needs) = (&mut self.m, self.needs);
            self.scanned += p.len() as u64;
            base += words(std::str::from_utf8(p).expect("cut at a character"), &mut self.room, |pos, w| m.token(needs, (base + pos) as u64, w));
            m.finish(needs);
            if m.found { return Some(i) }
        }
        None
    }
    /// One text alone.
    pub fn text(&mut self, t: &[u8], special: u8) -> bool {
        let Some(a) = self.anchor.take_if(|a| a.special & special == 0) else { return self.pieces([t].into_iter()).is_some() };
        let (mut i, mut hit) = (0, false);
        self.scanned += t.len() as u64;
        while let Some(h) = a.find(t, i) {
            i = h + 1;
            if !a.fits(t, h) { continue }
            let (s, e) = (left(t, 0, h, a.off).0, right(t, t.len(), h, self.needs.span() - a.off));
            hit = self.pieces([&t[s..e]].into_iter()).is_some();
            if hit { break }
            i = right(t, t.len(), h, 0).max(i); // the same window for every place up to the next plain sign
        }
        self.anchor = Some(a);
        hit
    }

    /// The rows of `want` of a run with the part in the input or in the output. `may`: a row that is not in it has no
    /// match, for sure (the lists say so), and so has no text that it shares. `want` is in `may`.
    pub fn run(&mut self, r: &ParsedRun, special: u8, may: impl Fn(usize) -> bool, want: impl Fn(usize) -> bool, mut hit: impl FnMut(usize)) {
        let (nodes, rows) = (&r.layout.nodes, &r.layout.rows);
        // 0: to look at. 1: no match. 2: a match on the way to it. 3: no row below it is asked for, so also no node below.
        let mut state = vec![3u8; nodes.len()];
        for (_, x) in rows.iter().enumerate().filter(|x| want(x.0)) {
            let mut n = x.node;
            while n != NONE && state[n as usize] == 3 { state[n as usize] = 0; n = nodes[n as usize].parent }
        }
        for (i, x) in rows.iter().enumerate() {
            if may(i) { continue }
            let mut n = x.node;
            while n != NONE && state[n as usize] != 1 { state[n as usize] = 1; n = nodes[n as usize].parent }
        }
        let mut c = 0;
        while c < nodes.len() {
            // A chain: nodes that follow each other in the bytes and in the tree.
            let mut e = c + 1;
            while e < nodes.len() && nodes[e].parent as usize == e - 1 { e += 1 }
            let up = nodes[c].parent;
            let mut found = (up != NONE && state[up as usize] == 2).then_some(c);
            if found.is_none() && state[c..e].contains(&0) {
                if up != NONE { found = self.joint(r, up, c, e) }
                let until = found.unwrap_or(e);
                let first = (c..until).find(|n| state[*n] == 0);
                let until = (c..until).rev().find(|n| state[*n] == 0).map_or(until, |n| n + 1);
                if let Some(first) = first { found = self.chain(r, c, first, until, special).or(found) }
            }
            if let Some(n) = found { state[n..e].fill(2) }
            c = e;
        }
        for (i, x) in rows.iter().enumerate() {
            if want(i) && ((x.node != NONE && state[x.node as usize] == 2) || (x.out.1 > x.out.0 && self.text(&r.outs[x.out.0 as usize..x.out.1 as usize], special))) { hit(i) }
        }
    }
    /// A match over the start of a chain that hangs on another chain: the end of the text before it, and its first words.
    fn joint(&mut self, r: &ParsedRun, up: u32, c: usize, e: usize) -> Option<usize> {
        let (nodes, need) = (&r.layout.nodes, self.needs.span());
        if need == 0 { return None }
        let (mut before, mut seen, mut n) = (vec![], 0, up);
        while n != NONE && seen < need {
            let x = &nodes[n as usize];
            let (s, k) = left(r.tails, x.from as usize, x.to as usize, need - seen);
            // `left` starts at the end of the node, so its first word group is not counted: count it here.
            let s2 = if k < need - seen { x.from as usize } else { s };
            before.push(&r.tails[s2..x.to as usize]);
            (seen, n) = (seen + k, x.parent);
        }
        before.reverse();
        let (lo, hi) = (nodes[c].from as usize, nodes[e - 1].to as usize);
        let end = right(r.tails, hi, lo, need);
        let k = before.len();
        let after = (c..e).map(|n| &nodes[n]).take_while(|x| (x.from as usize) < end).map(|x| &r.tails[x.from as usize..end.min(x.to as usize)]);
        let at = self.pieces(before.into_iter().chain(after))?;
        // A match before the cut is a match of the text before, and that one was looked at.
        Some(c + at.saturating_sub(k))
    }
    /// The first node of the chain [c, e) in which a match ends. No match ends before the node `first`.
    fn chain(&mut self, r: &ParsedRun, c: usize, first: usize, e: usize, special: u8) -> Option<usize> {
        let nodes = &r.layout.nodes;
        let (lo, hi) = (nodes[c].from as usize, nodes[e - 1].to as usize);
        let Some(a) = self.anchor.take_if(|a| a.special & special == 0) else {
            return self.pieces((c..e).map(|n| &r.tails[nodes[n].from as usize..nodes[n].to as usize])).map(|i| c + i);
        };
        let t = &r.tails[..hi];
        // The word of the anchor can be before the node in which the match ends.
        let mut i = left(t, lo, nodes[first].from as usize, self.needs.span()).0;
        let (from_here, mut out) = (i, None);
        while let Some(h) = a.find(t, i) {
            i = h + 1;
            if !a.fits(&t[lo..], h - lo) { continue }
            let (s, w) = (left(t, lo, h, a.off).0, right(t, hi, h, self.needs.span() - a.off));
            let from = c + nodes[c..e].partition_point(|x| x.to as usize <= s);
            let pieces = nodes[from..e].iter().take_while(|x| (x.from as usize) < w).map(|x| &r.tails[s.max(x.from as usize)..w.min(x.to as usize)]);
            if let Some(k) = self.pieces(pieces) { out = Some(from + k); break }
            i = right(t, hi, h, 0).max(i);
        }
        self.scanned += (if out.is_some() { i } else { hi }).saturating_sub(from_here) as u64;
        self.anchor = Some(a);
        out
    }
}
/// The longest run of ASCII letters and digits of a word, or its first character when that has no other case: bytes
/// that every text with the word has (`scan.rs`).
pub fn needle(w: &str) -> Option<&str> {
    let b = w.as_bytes();
    let (mut best, mut i) = (0..0, 0);
    while i < b.len() {
        let j = i + b[i..].iter().take_while(|c| c.is_ascii_alphanumeric()).count();
        if j - i > best.len() { best = i..j }
        i = j.max(i + 1);
    }
    if !best.is_empty() { return Some(&w[best]) }
    let c = w.chars().next()?;
    (crate::tokenizer::is_cjk(c) || crate::tokenizer::is_pair(c)).then(|| &w[..c.len_utf8()])
}
