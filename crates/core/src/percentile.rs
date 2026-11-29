//! Percentiles of span duration per group (query.rs, `aggregate`): exact (nearest rank over all values) or from a
//! sketch (a DDSketch: a count per bucket of values on a log scale, so its memory does not grow with the span count).

/// The rank (1-based, in ascending order) that the nearest-rank rule picks for percentile `p` of `n` values:
/// `ceil(p / 100 * n)`, at least 1. `p` is in ten-thousandths of a percent (99.9 = 999_000), so the rank is exact.
pub(crate) fn rank(p_e4: u32, n: u64) -> u64 {
    ((p_e4 as u128 * n as u128).div_ceil(1_000_000) as u64).max(1)
}

/// The value at percentile `p` (ten-thousandths of a percent) by the nearest-rank rule. None for no values.
/// Reorders `values`.
pub(crate) fn nearest_rank(values: &mut [u64], p_e4: u32) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let i = rank(p_e4, values.len() as u64) as usize - 1;
    Some(*values.select_nth_unstable(i).1)
}

/// Relative error of a bucket's middle value against any value in the bucket. Half the 1% the answer promises:
/// rounding to whole numbers takes up to 0.5 more, which is at most 0.5% for values of 100 and above, and values
/// below 100 come out exact (their error is below 0.5 before rounding).
const ALPHA: f64 = 0.005;
const GAMMA: f64 = (1.0 + ALPHA) / (1.0 - ALPHA);

/// A DDSketch (Masson, Rim, Lee, VLDB 2019) for whole numbers. Bucket `i` (i >= 0) holds the values in
/// `(G^(i-1), G^i]`, with `G = (1 + ALPHA) / (1 - ALPHA)`; 0 has a bucket of its own. The estimate of a value is
/// the middle of its bucket, rounded, and kept between the smallest and the largest value seen.
///
/// Promise: the estimate of the value at a rank is within 1% of that value: `|estimate - exact| <= exact / 100`.
/// The first and the last rank (p 0, p 100) are exact.
/// Size: 16 bytes per occupied bucket, so at most about 4,500 buckets for any u64 value (1,500 for 1 ms to
/// 1 hour), whatever the number of spans.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sketch {
    n: u64,
    zeros: u64,
    min: u64,
    max: u64,
    /// (bucket, count), by bucket
    buckets: Vec<(u16, u64)>,
}

fn ln_gamma() -> f64 {
    GAMMA.ln()
}

impl Sketch {
    pub fn add(&mut self, v: u64) {
        if self.n == 0 {
            (self.min, self.max) = (v, v);
        }
        self.n += 1;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        match v {
            0 => self.zeros += 1,
            // ceil(ln v / ln G): 0 for v = 1, at most about 4,430 for u64::MAX
            _ => self.count(((v as f64).ln() / ln_gamma()).ceil() as u16, 1),
        }
    }

    fn count(&mut self, bucket: u16, n: u64) {
        match self.buckets.binary_search_by_key(&bucket, |b| b.0) {
            Ok(k) => self.buckets[k].1 += n,
            Err(k) => self.buckets.insert(k, (bucket, n)),
        }
    }

    pub fn merge(&mut self, o: Sketch) {
        if o.n == 0 {
            return;
        }
        if self.n == 0 {
            *self = o;
            return;
        }
        self.n += o.n;
        self.zeros += o.zeros;
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        for (i, c) in o.buckets {
            self.count(i, c);
        }
    }

    /// The estimate at percentile `p` (ten-thousandths of a percent), nearest rank. None for no values.
    pub fn percentile(&self, p_e4: u32) -> Option<u64> {
        if self.n == 0 {
            return None;
        }
        let r = rank(p_e4, self.n);
        if r <= self.zeros {
            return Some(0);
        }
        if r == 1 || r == self.n {
            return Some(if r == 1 { self.min } else { self.max }); // the ends are known exactly
        }
        let mut seen = self.zeros;
        for &(i, c) in &self.buckets {
            seen += c;
            if seen >= r {
                let mid = 2.0 * (i as f64 * ln_gamma()).exp() / (GAMMA + 1.0);
                return Some((mid.round() as u64).clamp(self.min, self.max)); // `as` saturates at u64::MAX
            }
        }
        Some(self.max) // not reached: the counts add up to n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P50: u32 = 500_000;
    const P100: u32 = 1_000_000;

    #[test]
    fn nearest_rank_rule() {
        assert_eq!(nearest_rank(&mut [], P50), None, "empty group");
        assert_eq!(nearest_rank(&mut [], 0), None);
        for p in [0, 1, P50, 999_000, P100] {
            assert_eq!(nearest_rank(&mut [7], p), Some(7), "one value: every percentile is it");
        }
        let v = [15, 20, 35, 40, 50]; // the Wikipedia example of the rule
        let at = |p: u32| nearest_rank(&mut v.clone(), p);
        assert_eq!((at(50_000), at(300_000), at(400_000), at(P50), at(P100)), (Some(15), Some(20), Some(20), Some(35), Some(50)));
        assert_eq!(at(0), Some(15), "p0 is the smallest");
        assert_eq!(at(1), Some(15), "the smallest p above 0 is still rank 1");
        assert_eq!(at(200_000), Some(15), "20% of 5 is exactly rank 1");
        assert_eq!(at(200_001), Some(20), "just above it, rank 2");
        assert_eq!(at(999_999), Some(50));
        // ties: values are counted with their repeats
        let at = |p: u32| nearest_rank(&mut [3, 1, 3, 3, 9, 1], p);
        assert_eq!((at(0), at(333_333), at(333_334), at(P50), at(833_333), at(833_334), at(P100)), (Some(1), Some(1), Some(3), Some(3), Some(3), Some(9), Some(9)));
        // decimals of a percent are exact: 99.9% of 1000 is rank 999 (in floats, 99.9 * 1000 / 100 is 999.0000000000001)
        let mut v: Vec<u64> = (1..=1000).collect();
        assert_eq!(nearest_rank(&mut v, 999_000), Some(999));
        assert_eq!(nearest_rank(&mut [u64::MAX, 0], P100), Some(u64::MAX));
        assert_eq!(rank(P100, u64::MAX), u64::MAX, "no overflow");
    }

    /// Every value in a range and at the edges of u64; every rank of a mixed set.
    #[test]
    fn sketch_within_one_percent() {
        let ok = |est: u64, exact: u64| (est.abs_diff(exact) as u128) * 100 <= exact as u128;
        let mut vals: Vec<u64> = (0..20_000).collect();
        vals.extend((0..64).map(|b| 1u64 << b));
        vals.extend((0..64).flat_map(|b| [(1u64 << b) - 1, (1u64 << b) + 1, (1u64 << b).saturating_mul(3)]));
        vals.extend([u64::MAX, u64::MAX - 1, 9_007_199_254_740_993, 3_600_000, 86_400_000]);
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            vals.push(x >> (x % 64));
        }
        for &v in &vals {
            let mut s = Sketch::default();
            s.add(v);
            assert_eq!(s.percentile(P50), Some(v), "one value: min = max = it");
            // the bucket alone, without the min/max clamp
            let mut s = Sketch::default();
            for w in [0, v, u64::MAX] {
                s.add(w);
            }
            let est = s.percentile(P50).unwrap();
            assert!(ok(est, v), "{v}: estimate {est}");
            if v < 100 {
                assert_eq!(est, v, "below 100 the estimate is exact");
            }
        }
        // many values, split over three sketches and merged, every 0.5%
        let mut parts = [Sketch::default(), Sketch::default(), Sketch::default()];
        for (i, &v) in vals.iter().enumerate() {
            parts[i % 3].add(v);
        }
        let [mut s, b, c] = parts;
        s.merge(b);
        s.merge(c);
        s.merge(Sketch::default());
        let mut sorted = vals.clone();
        sorted.sort_unstable();
        for p in (0..=200).map(|k| k * 5_000).chain([1, 999_000, 999_999]) {
            let exact = sorted[rank(p, sorted.len() as u64) as usize - 1];
            let est = s.percentile(p).unwrap();
            assert!(ok(est, exact), "p {p}: estimate {est}, exact {exact}");
        }
        assert_eq!((s.percentile(0), s.percentile(P100)), (Some(0), Some(u64::MAX)), "p0 and p100 are the min and max");
        // ... also where the middle of their bucket is not: 150 -> 151, 200 -> 199
        let mut s = Sketch::default();
        for v in [150, 170, 200] {
            s.add(v);
        }
        assert_eq!((s.percentile(0), s.percentile(P100)), (Some(150), Some(200)));
        assert_eq!(Sketch::default().percentile(P50), None);
        assert!(s.buckets.len() < 4_500, "{} buckets", s.buckets.len());
    }
}
