//! Small readers and writers of the bytes of a pack file, the one error type, and a set of rows. A wrong file is an error, never a panic.
use std::fmt;

/// What went wrong with a pack. One type for the reader, the writer and the check.
#[derive(Debug, thiserror::Error)]
pub enum Fault {
    /// The folder could not give or take the bytes. Never a wrong file.
    #[error("pack: io: {0}")]
    Io(#[from] std::io::Error),
    /// The file is not a pack that this build reads: damaged, cut, of another format, or made against the rules of
    /// the format page.
    #[error("pack: {0}")]
    Wrong(String),
    /// A file is right in form and says something else than its source (the check before a publish, 5.3).
    #[error("pack: {0}")]
    Differs(String),
    /// A pack cannot be made inside the limits of the format (3.10). No file is left, and its traces stay live.
    #[error("pack: {0}")]
    Limit(String),
}
pub type Res<T> = std::result::Result<T, Fault>;
/// The error of a wrong file.
pub fn bad<T>(m: impl fmt::Display) -> Res<T> {
    Err(Fault::Wrong(m.to_string()))
}

/// The bytes of a part of a file end before its content does, or a number is not in its one form (`vget`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Short;
impl fmt::Display for Short {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a part of a pack ends too early, or has a number that is too long")
    }
}
impl std::error::Error for Short {}
impl From<Short> for Fault {
    fn from(s: Short) -> Fault {
        Fault::Wrong(s.to_string())
    }
}
impl From<std::str::Utf8Error> for Fault {
    fn from(_: std::str::Utf8Error) -> Fault {
        Fault::Wrong("a text of a pack is not UTF-8".into())
    }
}

/// Writes a varint: 7 bits in a byte, the low bits first, bit 7 = "more bytes follow".
pub fn vput(b: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        b.push(n as u8 | 128);
        n >>= 7;
    }
    b.push(n as u8);
}
/// Reads a varint from the front of `b`. Each number has one form, the shortest: its last byte is 0 only when it is
/// its only byte, and it has no bit over 64 (a 10th byte is 1).
#[inline]
pub fn vget(b: &mut &[u8]) -> Result<u64, Short> {
    let (mut n, mut s) = (0u64, 0);
    for (i, c) in b.iter().take(10).enumerate() {
        n |= ((c & 127) as u64) << s;
        if *c < 128 {
            if (i > 0 && *c == 0) || (i == 9 && *c > 1) {
                return Err(Short);
            }
            *b = &b[i + 1..];
            return Ok(n);
        }
        s += 7;
    }
    Err(Short)
}
/// A number of the file that must not be over a limit. It is tested before anything is reserved for it.
pub fn upto(b: &mut &[u8], most: usize, what: &str) -> Res<usize> {
    let n = vget(b)?;
    if n > most as u64 {
        return bad(format!("a pack has {n} {what}, over the limit of {most}"));
    }
    Ok(n as usize)
}
/// The next `n` bytes.
pub fn cut<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8], Short> {
    let (a, z) = b.split_at_checked(n).ok_or(Short)?;
    *b = z;
    Ok(a)
}
pub fn get32(b: &mut &[u8]) -> Result<u32, Short> {
    Ok(u32::from_le_bytes(cut(b, 4)?.try_into().expect("4 bytes")))
}
pub fn get64(b: &mut &[u8]) -> Result<u64, Short> {
    Ok(u64::from_le_bytes(cut(b, 8)?.try_into().expect("8 bytes")))
}
pub fn zig(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}
pub fn zag(n: u64) -> i64 {
    (n >> 1) as i64 ^ -((n & 1) as i64)
}

/// A list of things that mostly come many times (a key for each position of a text where it stands). It is sorted and
/// freed of its repeats each time it is full, and is then full at twice what it holds. So it never holds more than
/// twice its different things, however often each one comes, and never more than `most`.
///
/// Before, the writer and the check kept one entry for each position and looked for repeats at the end of a run or of
/// a row: a megabyte of short lines with two words at each position took a gigabyte
/// (`docs/pack-join-fixes.md`, finding 4).
pub struct Once<T> {
    v: Vec<T>,
    full: usize,
    most: usize,
    over: bool,
}
impl<T: Ord + Copy> Default for Once<T> {
    fn default() -> Once<T> {
        Once::new(usize::MAX)
    }
}
impl<T: Ord + Copy> Once<T> {
    /// A list that holds at most `most` things at once, so at most `most / 2` different ones. With more it is `over`:
    /// it is empty from then on and takes nothing.
    pub fn new(most: usize) -> Once<T> {
        Once { v: Vec::new(), full: 0, most, over: false }
    }
    #[inline]
    pub fn push(&mut self, x: T) {
        if self.v.len() >= self.full {
            if self.over {
                return;
            }
            self.tidy();
            if self.over {
                return;
            }
        }
        self.v.push(x)
    }
    fn tidy(&mut self) {
        self.v.sort_unstable();
        self.v.dedup();
        if self.v.len() > self.most / 2 {
            (self.v, self.full, self.over) = (Vec::new(), 0, true);
            return;
        }
        self.full = (self.v.len() * 2).max(1 << 12).min(self.most);
        self.v.reserve_exact(self.full - self.v.len());
    }
    /// It had more different things than it may hold. What it gives is then not what it was given.
    pub fn over(&self) -> bool {
        self.over
    }
    /// The different things, in order. None: it is `over`.
    pub fn sorted(&mut self) -> Option<&[T]> {
        if !self.over {
            self.v.sort_unstable();
            self.v.dedup();
            if self.v.len() > self.most / 2 {
                (self.v, self.full, self.over) = (Vec::new(), 0, true);
            }
        }
        (!self.over).then_some(&self.v[..])
    }
    /// Empty again, and not `over`. It keeps its room.
    pub fn clear(&mut self) {
        self.v.clear();
        self.over = false;
        self.full = self.v.capacity().min(self.most);
    }
}

/// A set of rows of one pack: one bit for each row.
#[derive(Clone, PartialEq, Debug)]
pub struct Bits(pub Vec<u64>);
impl Bits {
    pub fn new(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }
    pub fn full(n: usize) -> Bits {
        let mut b = Bits::new(n);
        b.fill(0, n);
        b
    }
    #[inline]
    pub fn set(&mut self, i: usize) {
        self.0[i >> 6] |= 1 << (i & 63)
    }
    #[inline]
    pub fn has(&self, i: usize) -> bool {
        self.0[i >> 6] >> (i & 63) & 1 != 0
    }
    /// Adds the rows of [a, b).
    pub fn fill(&mut self, a: usize, b: usize) {
        if a >= b {
            return;
        }
        let (x, y) = (a >> 6, (b - 1) >> 6);
        let (lo, hi) = (!0u64 << (a & 63), !0u64 >> (63 - ((b - 1) & 63)));
        if x == y {
            self.0[x] |= lo & hi
        } else {
            self.0[x] |= lo;
            self.0[x + 1..y].fill(!0);
            self.0[y] |= hi
        }
    }
    pub fn clear(&mut self) {
        self.0.fill(0)
    }
    pub fn count(&self) -> u64 {
        self.0.iter().map(|w| w.count_ones() as u64).sum()
    }
    pub fn and(&mut self, o: &Bits) {
        for (a, b) in self.0.iter_mut().zip(&o.0) {
            *a &= b
        }
    }
    pub fn or(&mut self, o: &Bits) {
        for (a, b) in self.0.iter_mut().zip(&o.0) {
            *a |= b
        }
    }
    /// Adds the rows of [a, b) that are in both sets.
    pub fn or_both(&mut self, x: &Bits, y: &Bits, a: usize, b: usize) {
        if a >= b {
            return;
        }
        for w in a >> 6..b.div_ceil(64) {
            let lo = if w == a >> 6 { !0u64 << (a & 63) } else { !0 };
            let hi = if w == b >> 6 { !(!0u64 << (b & 63)) } else { !0 };
            self.0[w] |= x.0[w] & y.0[w] & lo & hi;
        }
    }
    pub fn minus(&mut self, o: &Bits) {
        for (a, b) in self.0.iter_mut().zip(&o.0) {
            *a &= !b
        }
    }
    pub fn empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }
    /// Is a row of [a, b) in the set?
    pub fn any(&self, a: usize, b: usize) -> bool {
        self.next_in(a, b).is_some()
    }
    /// The first row of [from, end) in the set. It never looks further than `end`: a pack can have 100,000 short runs.
    pub fn next_in(&self, from: usize, end: usize) -> Option<usize> {
        if from >= end {
            return None;
        }
        let (mut w, last) = (from >> 6, ((end - 1) >> 6).min(self.0.len().checked_sub(1)?));
        if w > last {
            return None;
        }
        let mut x = self.0[w] & (!0u64 << (from & 63));
        while x == 0 {
            if w == last {
                return None;
            }
            w += 1;
            x = self.0[w];
        }
        Some((w << 6) + x.trailing_zeros() as usize).filter(|x| *x < end)
    }
    /// The rows of [a, b) in the set, rising.
    pub fn iter(&self, a: usize, b: usize) -> impl Iterator<Item = usize> + '_ {
        let mut at = a;
        std::iter::from_fn(move || {
            let x = self.next_in(at, b)?;
            at = x + 1;
            Some(x)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small generator with a seed, so that a test that fails can be run again.
    pub(crate) struct Rng(pub u64);
    impl Rng {
        pub fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        pub fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    #[test]
    fn a_number_has_one_form() {
        for n in [0, 1, 127, 128, 16_383, 16_384, u64::MAX, 1 << 63] {
            let mut b = vec![];
            vput(&mut b, n);
            let mut s = b.as_slice();
            assert_eq!(vget(&mut s), Ok(n));
            assert!(s.is_empty());
            b.pop();
            assert!(vget(&mut b.as_slice()).is_err(), "{n} with its last byte gone");
        }
        // Another form of a number is an error: one byte more than it needs, or bits over 64.
        let wrong: [&[u8]; 7] = [&[], &[128, 0], &[129, 0], &[255, 128, 0], &[255, 255, 255, 255, 255, 255, 255, 255, 255, 2], &[128, 128, 128, 128, 128, 128, 128, 128, 128, 0], &[255; 11]];
        for b in wrong {
            assert!(vget(&mut &b[..]).is_err(), "{b:?}");
        }
        assert_eq!(vget(&mut &[255, 255, 255, 255, 255, 255, 255, 255, 255, 1][..]), Ok(u64::MAX));
        for n in [0, 1, -1, 1000, i64::MIN, i64::MAX] {
            assert_eq!(zag(zig(n)), n);
        }
        assert_eq!((zig(0), zig(-1), zig(1), zig(1000)), (0, 1, 2, 2000));
    }

    /// `Once` gives the different things in order, holds at most twice of them, and stops at its limit.
    #[test]
    fn a_list_of_things_that_come_many_times() {
        let mut r = Rng(11);
        for round in 0..200 {
            let (kinds, n, most) = (1 + r.below(if round % 4 == 0 { 30_000 } else { 300 }), r.below(200_000), if round % 3 == 0 { 1 << 13 } else { usize::MAX });
            let (mut once, mut all, mut peak) = (Once::new(most), std::collections::BTreeSet::new(), 0);
            for _ in 0..n {
                let x = r.below(kinds) as u32;
                once.push(x);
                all.insert(x);
                peak = peak.max(once.v.capacity());
                assert!(once.v.len() <= most);
            }
            let want: Vec<u32> = all.iter().copied().collect();
            match once.sorted().map(<[u32]>::to_vec) {
                None => assert!(once.over() && want.len() > most / 2, "round {round}: over with {} of {most}", want.len()),
                Some(got) => {
                    assert!(!once.over() && want.len() <= most / 2, "round {round}");
                    assert_eq!(got, want, "round {round}");
                    assert!(peak <= (2 * want.len()).max(1 << 12).min(most), "round {round}: {peak} held for {} different things", want.len());
                }
            }
            once.clear();
            assert!(!once.over() && once.sorted() == Some(&[][..]));
            once.push(7);
            assert_eq!(once.sorted(), Some(&[7][..]));
        }
    }

    #[test]
    fn a_limit_is_tested_and_a_cut_never_panics() {
        assert!(upto(&mut &[5][..], 5, "things").is_ok());
        assert!(matches!(upto(&mut &[6][..], 5, "things"), Err(Fault::Wrong(m)) if m.contains("6 things")));
        let mut b = &[1u8, 2, 3][..];
        assert!(cut(&mut b, 4).is_err() && b.len() == 3);
        assert_eq!(cut(&mut b, 3).unwrap(), &[1, 2, 3]);
        assert!(get32(&mut b).is_err() && get64(&mut b).is_err());
    }

    #[test]
    fn a_set_of_rows_is_what_a_list_of_bools_is() {
        let mut r = Rng(3);
        for _ in 0..2000 {
            let n = 1 + r.below(300);
            let (mut a, mut b) = (Bits::new(n), Bits::new(n));
            let (mut x, mut y) = (vec![false; n], vec![false; n]);
            for i in 0..n {
                if r.below(3) == 0 {
                    a.set(i);
                    x[i] = true
                }
                if r.below(2) == 0 {
                    b.set(i);
                    y[i] = true
                }
            }
            let (from, to) = (r.below(n + 1), r.below(n + 1));
            let mut f = a.clone();
            f.fill(from, to);
            let mut both = Bits::new(n);
            both.or_both(&a, &b, from, to);
            for i in 0..n {
                let inside = from <= i && i < to;
                assert_eq!(f.has(i), x[i] || inside);
                assert_eq!(both.has(i), x[i] && y[i] && inside);
            }
            let want: Vec<usize> = (from..to).filter(|i| x[*i]).collect();
            assert_eq!(a.iter(from, to).collect::<Vec<_>>(), want);
            assert_eq!(a.any(from, to), !want.is_empty());
            assert_eq!(a.count() as usize, x.iter().filter(|x| **x).count());
            let (mut and, mut or, mut minus) = (a.clone(), a.clone(), a.clone());
            and.and(&b);
            or.or(&b);
            minus.minus(&b);
            for i in 0..n {
                assert_eq!((and.has(i), or.has(i), minus.has(i)), (x[i] && y[i], x[i] || y[i], x[i] && !y[i]));
            }
            assert_eq!(Bits::full(n).count() as usize, n);
        }
        assert!(Bits::new(0).next_in(0, 10).is_none() && Bits::new(70).empty());
    }
}
