//! The lookup of one key in the bytes of an FST (Magpie, see `CHANGES-FROM-TANTIVY.md`).
//!
//! The same answer as `tantivy_fst::raw::Fst::get`, from the same bytes, for about a fourth of the instructions: that
//! one makes a whole `Node` for each byte of the key (its sizes, its end, its final output), this one reads only what
//! the step needs. A search asks a word of each text field in each segment, so a short search is mostly lookups.

/// The format that this file reads: `tantivy_fst::raw::VERSION`. A dictionary of another one is asked through the
/// crate.
pub(super) const VERSION: u64 = 2;

/// A node with more transitions than this has a table of 256 places, one for each byte.
const INDEXED: usize = 32;

/// The first inputs of the table of common bytes of the format, which is fixed: a node with one transition names its
/// byte by its place here (from 1) when it has one.
const COMMON: [u8; 63] = *b"te/oasripcnw.hlm-du012g=:bf3y5&_4v9678k%?xCDASFIBEjPTzRNM+LOqHG";

/// The node with no transition that ends a key with no output of its own: it has no bytes.
const END: usize = 0;

/// The number of `n` bytes (at most 8) at `at`. After the last node come 16 bytes more (the number of keys, the place
/// of the root), so eight bytes can always be read.
#[inline(always)]
fn uint(data: &[u8], at: usize, n: usize) -> u64 {
    let x = u64::from_le_bytes(data[at..at + 8].try_into().expect("eight bytes"));
    match n {
        8 => x,
        n => x & ((1 << (8 * n)) - 1),
    }
}

/// The place of the node that a transition goes to: so many bytes before the end (the first byte) of its node.
#[inline(always)]
fn target(data: &[u8], at: usize, n: usize, end: usize) -> usize {
    match uint(data, at, n) as usize {
        0 => END,
        back => end - back,
    }
}

/// A node with any number of transitions. It is read from its last byte backwards: its state, the number of its
/// transitions (when the state has no room for it), the sizes, the table (`INDEXED`), then the inputs, the places and
/// the outputs, each from the last one to the first, and the output of a key that ends here.
struct Any {
    last: bool,
    len: usize,
    /// The bytes of a place and of an output.
    place: usize,
    out: usize,
    /// The first byte of the inputs, and of the outputs of the transitions.
    inputs: usize,
    outputs: usize,
}

impl Any {
    #[inline(always)]
    fn read(data: &[u8], at: usize) -> Any {
        let state = data[at];
        let (len, sizes) = match state & 0b0011_1111 {
            0 => match data[at - 1] {
                1 => (256, at - 2), // one transition is in the state always, so 1 says 256
                n => (n as usize, at - 2),
            },
            n => (n as usize, at - 1),
        };
        let (place, out) = ((data[sizes] >> 4) as usize, (data[sizes] & 15) as usize);
        let table = if len > INDEXED { 256 } else { 0 };
        let inputs = sizes - table - len;
        Any { last: state & 0b0100_0000 != 0, len, place, out, inputs, outputs: inputs - len * (place + out) }
    }

    /// The first byte of the node.
    #[inline(always)]
    fn end(&self) -> usize {
        self.outputs - if self.last { self.out } else { 0 }
    }

    /// Which transition has the byte.
    #[inline(always)]
    fn find(&self, data: &[u8], b: u8) -> Option<usize> {
        if self.len > INDEXED {
            let i = data[self.inputs + self.len + b as usize] as usize;
            return (i < self.len).then_some(i);
        }
        // Eight inputs at a time: the lowest byte of `x` that is 0 is the first input that is `b`.
        const ONES: u64 = u64::MAX / 255;
        for k in (0..self.len).step_by(8) {
            let x = uint(data, self.inputs + k, 8) ^ (ONES * u64::from(b));
            let zero = x.wrapping_sub(ONES) & !x & (ONES << 7);
            if zero != 0 {
                let i = k + zero.trailing_zeros() as usize / 8;
                return (i < self.len).then(|| self.len - 1 - i);
            }
        }
        None
    }
}

/// The output of `key` in an FST of format `VERSION`, whose root is at `root`.
pub(super) fn get(data: &[u8], root: usize, key: &[u8]) -> Option<u64> {
    let (mut at, mut out) = (root, 0u64);
    for &b in key {
        if at == END {
            return None;
        }
        let state = data[at];
        if state < 0b1000_0000 {
            let node = Any::read(data, at);
            let i = node.find(data, b)?;
            if node.out > 0 {
                out += uint(data, node.outputs + (node.len - 1 - i) * node.out, node.out);
            }
            at = target(data, node.inputs - (i + 1) * node.place, node.place, node.end());
            continue;
        }
        // One transition, and no key ends here.
        let (input, before) = match state & 0b0011_1111 {
            0 => (data[at - 1], at - 2),
            i => (COMMON[i as usize - 1], at - 1),
        };
        if input != b {
            return None;
        }
        if state >= 0b1100_0000 {
            // To the node written before this one, with no output.
            at = before;
            continue;
        }
        let (place, size) = ((data[before] >> 4) as usize, (data[before] & 15) as usize);
        let end = before - place - size;
        if size > 0 {
            out += uint(data, end, size);
        }
        at = target(data, before - place, place, end);
    }
    if at == END {
        return Some(out);
    }
    if data[at] >= 0b1000_0000 {
        return None;
    }
    let node = Any::read(data, at);
    node.last.then(|| out + if node.out > 0 { uint(data, node.end(), node.out) } else { 0 })
}

#[cfg(test)]
mod tests {
    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};
    use tantivy_fst::raw::Fst;

    use super::*;

    fn check(keys: &[(Vec<u8>, u64)], asked: &[Vec<u8>]) -> [usize; 2] {
        let mut b = tantivy_fst::MapBuilder::memory();
        for (k, v) in keys {
            b.insert(k, *v).unwrap();
        }
        let bytes = b.into_inner().unwrap();
        let fst = Fst::new(&bytes[..]).unwrap();
        let root = fst.root().addr();
        let mut n = [0; 2];
        let mut ask = |key: &[u8]| {
            let want = fst.get(key).map(|o| o.value());
            assert_eq!(get(&bytes, root, key), want, "{key:?} of {} keys", keys.len());
            n[usize::from(want.is_some())] += 1;
        };
        for (k, v) in keys {
            assert_eq!(get(&bytes, root, k), Some(*v));
            ask(&k[..k.len().saturating_sub(1)]);
            ask(&[&k[..], &[0]].concat());
            for at in 0..k.len() {
                let mut other = k.clone();
                other[at] = other[at].wrapping_add(1);
                ask(&other);
            }
        }
        for k in asked {
            ask(k);
        }
        n
    }

    #[test]
    fn the_format_is_the_one_of_the_crate() {
        assert_eq!(VERSION, tantivy_fst::raw::VERSION);
        let bytes = tantivy_fst::MapBuilder::memory().into_inner().unwrap();
        assert_eq!(u64::from_le_bytes(bytes[..8].try_into().unwrap()), VERSION);
    }

    /// Dictionaries of every shape of node: one transition with a common and with another byte, few, 32, 33, 255 and
    /// 256 of them, keys that start other keys, the empty key, outputs of one to eight bytes and none.
    #[test]
    fn a_lookup_is_the_one_of_the_crate() {
        let mut rng = StdRng::seed_from_u64(7);
        let mut n = [0; 2];
        for round in 0..400 {
            let letters = [1usize, 2, 5, 31, 32, 33, 34, 100, 255, 256][round % 10];
            let first = rng.random_range(0..=256 - letters) as u8;
            let long = rng.random_range(1..12);
            let key = |rng: &mut StdRng| -> Vec<u8> { (0..rng.random_range(0..=long)).map(|_| first + rng.random_range(0..letters) as u8).collect() };
            let mut keys: Vec<Vec<u8>> = (0..rng.random_range(0..2000)).map(|_| key(&mut rng)).collect();
            if round % 3 == 0 {
                keys.extend((0..letters).map(|i| vec![first + i as u8])); // a node with every letter
            }
            keys.sort();
            keys.dedup();
            let values: Vec<u64> = match round % 4 {
                0 => (0..keys.len() as u64).collect(), // the number of the term, as in the term dictionary
                1 => keys.iter().map(|_| rng.random::<u64>() >> rng.random_range(0..64)).collect(),
                2 => vec![0; keys.len()],
                _ => keys.iter().map(|_| u64::MAX - rng.random_range(0..3)).collect(),
            };
            let asked: Vec<_> = (0..500).map(|_| key(&mut rng)).collect();
            let got = check(&keys.into_iter().zip(values).collect::<Vec<_>>(), &asked);
            n = [n[0] + got[0], n[1] + got[1]];
        }
        assert!(n[0] > 100_000 && n[1] > 100_000, "keys that are not there, keys that are: {n:?}");
    }

    /// The longest key that an index takes (65,530 bytes), alone and next to the empty key.
    #[test]
    fn the_longest_keys() {
        let [t, last] = [b't', 255].map(|b| vec![b; 65_530]);
        for keys in [vec![t.clone()], vec![vec![], vec![0], t.clone(), last.clone()]] {
            let mut b = tantivy_fst::MapBuilder::memory();
            for (k, v) in keys.iter().zip(1..) {
                b.insert(k, v).unwrap();
            }
            let bytes = b.into_inner().unwrap();
            let fst = Fst::new(&bytes[..]).unwrap();
            for k in keys.iter().chain(&[vec![], vec![0], t.clone(), t[1..].to_vec(), last.clone(), [&last[..], &[255]].concat()]) {
                let want = fst.get(k).map(|o| o.value());
                assert_eq!(want.is_some(), keys.contains(k));
                assert_eq!(get(&bytes, fst.root().addr(), k), want, "{} bytes", k.len());
            }
        }
    }

    /// Words as a store has them, with long common starts and ends.
    #[test]
    fn words_are_found() {
        let mut keys: Vec<Vec<u8>> = (0..20_000u64).map(|i| format!("{}{}/{:x}", ["run", "trace-", "é", "T"][i as usize % 4], i % 97, i * 7919).into_bytes()).collect();
        keys.sort();
        keys.dedup();
        check(&keys.into_iter().zip(0..).collect::<Vec<_>>(), &[vec![], b"trace".to_vec(), vec![255; 300]]);
    }
}
