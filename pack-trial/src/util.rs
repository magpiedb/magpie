use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub type Res<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub fn bad<T>(m: impl std::fmt::Display) -> Res<T> { Err(m.to_string().into()) }

pub fn vput(b: &mut Vec<u8>, mut n: u64) {
    while n >= 128 { b.push(n as u8 | 128); n >>= 7 }
    b.push(n as u8);
}
/// The bytes of a part of a file end before its content does, or a number is not in its one form (`vget`).
#[derive(Debug)]
pub struct Short;
impl std::fmt::Display for Short { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("a part of a pack ends too early, or has a number that is too long") } }
impl std::error::Error for Short {}
/// Readers of bytes of a file: a wrong file is an error, never a panic in the middle of an answer. Each number has one
/// form, the shortest: its last byte is 0 only when it is its only byte, and it has no bit over 64.
#[inline]
pub fn vget(b: &mut &[u8]) -> Result<u64, Short> {
    let (mut n, mut s) = (0u64, 0);
    for (i, c) in b.iter().take(10).enumerate() {
        n |= ((c & 127) as u64) << s;
        if *c < 128 {
            if (i > 0 && *c == 0) || (i == 9 && *c > 1) { return Err(Short) }
            *b = &b[i + 1..];
            return Ok(n);
        }
        s += 7;
    }
    Err(Short)
}
/// A number of the file that must not be over a limit.
pub fn upto(b: &mut &[u8], most: usize, what: &str) -> Res<usize> {
    let n = vget(b)?;
    if n > most as u64 { return bad(format!("a pack has {n} {what}, over the limit of {most}")) }
    Ok(n as usize)
}
pub fn cut<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8], Short> { let (a, z) = b.split_at_checked(n).ok_or(Short)?; *b = z; Ok(a) }
pub fn get32(b: &mut &[u8]) -> Result<u32, Short> { Ok(u32::from_le_bytes(cut(b, 4)?.try_into().expect("4 bytes"))) }
pub fn zig(n: i64) -> u64 { ((n << 1) ^ (n >> 63)) as u64 }
pub fn zag(n: u64) -> i64 { (n >> 1) as i64 ^ -((n & 1) as i64) }

/// `f` of 0..n on `threads` threads, results in order.
pub fn par<T: Send>(n: usize, threads: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = threads.min(n);
    if threads <= 1 { return (0..n).map(f).collect() }
    let next = AtomicUsize::new(0);
    let mut all: Vec<(usize, T)> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads).map(|_| s.spawn(|| { let mut v = vec![]; loop { let i = next.fetch_add(1, Relaxed); if i >= n { return v } v.push((i, f(i))) } })).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    all.sort_by_key(|x| x.0);
    all.into_iter().map(|x| x.1).collect()
}
/// Goes over 0..n on `threads` threads, each with a sum of its own: as many sums as threads, in no order.
pub fn fold<T: Send>(n: usize, threads: usize, new: impl Fn() -> T + Sync, f: impl Fn(usize, &mut T) -> Res<()> + Sync) -> Res<Vec<T>> {
    let next = AtomicUsize::new(0);
    let one = |_| { let mut t = new(); loop { let i = next.fetch_add(1, Relaxed); if i >= n { return Ok(t) } f(i, &mut t)? } };
    par(threads.clamp(1, n.max(1)), threads, one).into_iter().collect()
}
pub const THREADS: usize = 6;

/// A set of rows of one pack.
#[derive(Clone, PartialEq, Debug)]
pub struct Bits(pub Vec<u64>);
impl Bits {
    pub fn new(n: usize) -> Bits { Bits(vec![0; n.div_ceil(64)]) }
    pub fn full(n: usize) -> Bits { let mut b = Bits::new(n); b.fill(0, n); b }
    #[inline] pub fn set(&mut self, i: usize) { self.0[i >> 6] |= 1 << (i & 63) }
    #[inline] pub fn has(&self, i: usize) -> bool { self.0[i >> 6] >> (i & 63) & 1 != 0 }
    pub fn fill(&mut self, a: usize, b: usize) {
        if a >= b { return }
        let (x, y) = (a >> 6, (b - 1) >> 6);
        let (lo, hi) = (!0u64 << (a & 63), !0u64 >> (63 - ((b - 1) & 63)));
        if x == y { self.0[x] |= lo & hi } else { self.0[x] |= lo; self.0[x + 1..y].fill(!0); self.0[y] |= hi }
    }
    pub fn count(&self) -> u64 { self.0.iter().map(|w| w.count_ones() as u64).sum() }
    pub fn and(&mut self, o: &Bits) { for (a, b) in self.0.iter_mut().zip(&o.0) { *a &= b } }
    pub fn or(&mut self, o: &Bits) { for (a, b) in self.0.iter_mut().zip(&o.0) { *a |= b } }
    /// Adds the rows of [a, b) that are in both sets.
    pub fn or_both(&mut self, x: &Bits, y: &Bits, a: usize, b: usize) {
        for w in a >> 6..b.div_ceil(64) {
            let lo = if w == a >> 6 { !0u64 << (a & 63) } else { !0 };
            let hi = if w == b >> 6 { !(!0u64 << (b & 63)) } else { !0 };
            self.0[w] |= x.0[w] & y.0[w] & lo & hi;
        }
    }
    pub fn minus(&mut self, o: &Bits) { for (a, b) in self.0.iter_mut().zip(&o.0) { *a &= !b } }
    /// Adds the rows [to, to + n) that `o` has at [from, from + n).
    pub fn copy(&mut self, to: usize, o: &Bits, from: usize, n: usize) {
        let word = |at: usize| { let (w, s) = (at >> 6, at & 63); o.0[w] >> s | if s > 0 { o.0.get(w + 1).map_or(0, |x| x << (64 - s)) } else { 0 } };
        for i in (0..n).step_by(64) {
            let k = n - i;
            let x = word(from + i) & if k < 64 { (1 << k) - 1 } else { !0 };
            let (w, s) = ((to + i) >> 6, (to + i) & 63);
            self.0[w] |= x << s;
            if s > 0 && x >> (64 - s) != 0 { self.0[w + 1] |= x >> (64 - s) }
        }
    }
    pub fn empty(&self) -> bool { self.0.iter().all(|w| *w == 0) }
    /// Is a row of [a, b) in the set?
    pub fn any(&self, a: usize, b: usize) -> bool { self.next_in(a, b).is_some() }
    pub fn next(&self, from: usize) -> Option<usize> { self.next_in(from, self.0.len() * 64) }
    /// The first row of [from, end) in the set. It never looks further than `end`: a pack can have 100,000 short runs.
    pub fn next_in(&self, from: usize, end: usize) -> Option<usize> {
        if from >= end { return None }
        let (mut w, last) = (from >> 6, ((end - 1) >> 6).min(self.0.len().checked_sub(1)?));
        if w > last { return None }
        let mut x = self.0[w] & (!0u64 << (from & 63));
        while x == 0 {
            if w == last { return None }
            w += 1;
            x = self.0[w];
        }
        Some((w << 6) + x.trailing_zeros() as usize).filter(|x| *x < end)
    }
    pub fn iter(&self, a: usize, b: usize) -> impl Iterator<Item = usize> + '_ {
        let mut at = a;
        std::iter::from_fn(move || { let x = self.next_in(at, b)?; at = x + 1; Some(x) })
    }
}

/// A test of the sets and the numbers (`gate0 unit`: the engine's files that this program takes in have tests of their own
/// that do not build here, so `cargo test` cannot run).
pub fn bits() {
    let mut r = crate::synth::Rng(3);
    for _ in 0..2000 {
        let n = 1 + r.below(300);
        let mut a = Bits::new(n);
        for i in 0..n { if r.one_in(3) { a.set(i) } }
        let (from, to) = (r.below(n), r.below(200));
        let k = r.below(n - from + 1);
        let mut b = Bits::new(to + k + 1);
        b.copy(to, &a, from, k);
        for i in 0..to + k + 1 { assert_eq!(b.has(i), i >= to && i < to + k && a.has(from + i - to)) }
    }
    for n in [0, 1, 127, 128, u64::MAX, 1 << 63] { let mut b = vec![]; vput(&mut b, n); assert_eq!(vget(&mut b.as_slice()).unwrap(), n); b.pop(); assert!(vget(&mut b.as_slice()).is_err()) }
    // Another form of a number is an error: one byte more than it needs, or bits over 64.
    for b in [&[128, 0][..], &[129, 0], &[255, 128, 0], &[255, 255, 255, 255, 255, 255, 255, 255, 255, 2], &[128, 128, 128, 128, 128, 128, 128, 128, 128, 0], &[255; 11]] { assert!(vget(&mut &b[..]).is_err()) }
}
