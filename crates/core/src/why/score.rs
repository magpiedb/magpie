//! The test of a fact (ANU-135): how sure is it that the runs of group A have something more often than the runs of
//! group B, when thousands of words, phrases and steps are asked at once?
//!
//! The rule: if the two labels were given out at random among the same runs, a wrong fact of any kind would be shown
//! in at most 5 of 100 answers (`ALPHA`, split over the four kinds of question). Each number here is the natural
//! logarithm of one over a chance ("nats"): bigger is surer.
//!
//! - `exact`: the chance that x or more of the k runs with the thing are in A (the hypergeometric tail, summed).
//! - `bound`: an upper bound of the same chance that also holds when the runs are split into strata (runs of one
//!   length, of one user, of one day): the runs of each stratum are compared only with each other. The moment bound
//!   of Hoeffding for draws with no replacement; the strata are put together by the concavity of log(1 + p(e^t - 1)).
//!   It can only be too careful. The tests below walk every split of small groups.
//! - `Family`: how many questions were asked. A thing in so few runs that it could never pass is not counted
//!   (Tarone's rule); which things are counted never depends on the labels.

/// The chance of a wrong fact that each family of questions gets. Together 0.05.
pub(super) const ALPHA: [f64; 4] = [0.01, 0.02, 0.01, 0.01];

/// The natural logarithms of the factorials 0! to n!.
pub(super) struct Facts(Vec<f64>);

impl Facts {
    pub(super) fn new(n: usize) -> Facts {
        let mut v = Vec::with_capacity(n + 1);
        v.push(0.0);
        for i in 1..=n {
            v.push(v[i - 1] + (i as f64).ln());
        }
        Facts(v)
    }

    fn choose(&self, n: usize, k: usize) -> f64 {
        self.0[n] - self.0[k] - self.0[n - k]
    }

    /// -ln P(X >= x): X of the k runs with the thing are in A, when `a` of all `n` runs are in A and the labels are
    /// given out at random. 0 when x is not more than expected.
    pub(super) fn exact(&self, x: usize, k: usize, a: usize, n: usize) -> f64 {
        if k == 0 || a == 0 || x as f64 <= k as f64 * a as f64 / n as f64 {
            return 0.0;
        }
        let all = self.choose(n, k);
        let first = self.choose(a, x) + self.choose(n - a, k - x) - all;
        // The terms fall from x on: each is the one before times a ratio below 1.
        let (mut sum, mut term) = (1.0f64, 1.0f64);
        let mut i = x;
        while i < k.min(a) {
            term *= (a - i) as f64 * (k - i) as f64 / ((i + 1) as f64 * (n + i + 1 - a - k) as f64);
            sum += term;
            i += 1;
            if term < sum * 1e-12 {
                break;
            }
        }
        (-(first + sum.ln())).max(0.0)
    }

    /// The most that a thing in `k` runs can reach: all its runs are in A (or it has every run of A).
    pub(super) fn ceiling(&self, k: usize, a: usize, n: usize) -> f64 {
        if k == 0 || k >= n || a == 0 || a >= n {
            return 0.0;
        }
        self.exact(k.min(a), k, a, n)
    }
}

/// A lower bound of -ln P(hits >= `hits`) for `trials` draws with the mean `expected`, draws with no replacement, in
/// one stratum or in many.
pub(super) fn bound(hits: usize, trials: usize, expected: f64) -> f64 {
    let (x, n) = (hits as f64, trials as f64);
    if x <= expected || expected <= 0.0 {
        return 0.0;
    }
    let rest = if trials == hits { 0.0 } else { (n - x) * ((n - x) / (n - expected)).ln() };
    (x * (x / expected).ln() + rest).max(0.0)
}

#[derive(Default, Clone, Copy)]
struct Bin {
    n: u32,
    a: u32,
}

/// The runs split by one thing that is not a story (their length, user, day, name).
pub(super) struct Strata {
    codes: Vec<u32>,
    bins: Vec<Bin>,
    /// The runs of A that are in a stratum with a run of B.
    pub mixed_a: usize,
}

impl Strata {
    /// `codes[run]`: the stratum of the run; `a`: its label.
    pub(super) fn new(codes: Vec<u32>, a: &[bool]) -> Strata {
        let mut bins = vec![Bin::default(); codes.iter().max().map_or(0, |m| *m as usize + 1)];
        for (&c, &a) in codes.iter().zip(a) {
            bins[c as usize].n += 1;
            bins[c as usize].a += u32::from(a);
        }
        let mixed_a = bins.iter().filter(|b| b.a < b.n).map(|b| b.a as usize).sum();
        Strata { codes, bins, mixed_a }
    }

    pub(super) fn count(&self) -> usize {
        self.bins.iter().filter(|b| b.n > 0).count()
    }

    /// The test of a set of runs inside the strata. `hits`: how many of them are in A.
    pub(super) fn test(&self, bits: &[u64], mut hits: usize, scratch: &mut Vec<u32>) -> f64 {
        scratch.clear();
        scratch.resize(self.bins.len(), 0);
        for i in ones(bits) {
            scratch[self.codes[i] as usize] += 1;
        }
        let (mut k, mut mu, mut rest, mut rest_mu, mut in_a) = (0usize, 0.0f64, 0usize, 0.0f64, 0usize);
        for (bin, &m) in self.bins.iter().zip(scratch.iter()) {
            let (n, a, m) = (bin.n as usize, bin.a as usize, m as usize);
            if m == 0 || a == 0 {
                continue;
            }
            if m == n || a == n {
                hits -= m.min(a); // nothing to compare here: the number is fixed
                continue;
            }
            let p = a as f64 / n as f64;
            k += m;
            mu += m as f64 * p;
            rest += n - m;
            rest_mu += (n - m) as f64 * (1.0 - p);
            in_a += a;
        }
        // Two bounds of one chance: the runs with the thing, and the runs without it.
        bound(hits, k, mu).max(bound(rest + hits - in_a, rest, rest_mu))
    }
}

/// Runs of about one size in one stratum: about 40 runs in each; runs of one size are never in two.
pub(super) fn by_size(sizes: &[u64]) -> Vec<u32> {
    let n = sizes.len();
    let mut sorted = sizes.to_vec();
    sorted.sort_unstable();
    let parts = (n / 40).clamp(1, 64);
    sizes.iter().map(|x| (sorted.partition_point(|s| s < x) * parts / n) as u32).collect()
}

/// The set bits: the runs of a set.
pub(super) fn ones(bits: &[u64]) -> impl Iterator<Item = usize> + '_ {
    bits.iter().enumerate().flat_map(|(i, &w)| {
        let mut w = w;
        std::iter::from_fn(move || {
            (w != 0).then(|| {
                let b = w.trailing_zeros() as usize;
                w &= w - 1;
                i * 64 + b
            })
        })
    })
}

pub(super) fn weight(a: &[u64]) -> usize {
    a.iter().map(|w| w.count_ones() as usize).sum()
}

pub(super) fn overlap(a: &[u64], b: &[u64]) -> usize {
    a.iter().zip(b).map(|(a, b)| (a & b).count_ones() as usize).sum()
}

/// How many things were asked, by the number of runs that have them (`of[k]`), and what one must reach.
#[derive(Clone)]
pub(super) struct Family {
    pub alpha: f64,
    pub of: Vec<u64>,
}

impl Family {
    pub(super) fn new(alpha: f64, n: usize) -> Family {
        Family { alpha, of: vec![0; n + 1] }
    }

    pub(super) fn add(&mut self, o: &Family) {
        for (a, b) in self.of.iter_mut().zip(&o.of) {
            *a += b;
        }
    }

    pub(super) fn total(&self) -> u64 {
        self.of.iter().sum()
    }

    /// The bar (nats) and how many things could reach it: the lowest bar t with (things whose ceiling is t or
    /// more) x e^-t <= alpha. With more things asked it is never lower.
    pub(super) fn bar(&self, ceilings: &[f64]) -> (f64, u64) {
        let mut levels: Vec<(f64, u64)> = ceilings.iter().zip(&self.of).filter(|(_, n)| **n > 0).map(|(c, n)| (*c, *n)).collect();
        levels.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut asked = 0u64;
        let mut i = 0;
        while i < levels.len() {
            let c = levels[i].0;
            while i < levels.len() && levels[i].0 == c {
                asked += levels[i].1;
                i += 1;
            }
            let t = (asked as f64 / self.alpha).ln();
            // Every other thing has a ceiling under the bar: it is not asked.
            let Some(&(next, _)) = levels.get(i).filter(|next| next.0 >= t) else { return (t, asked) };
            let with_next = asked + levels[i..].iter().take_while(|l| l.0 == next).map(|l| l.1).sum::<u64>();
            if (with_next as f64 / self.alpha).ln() > next {
                return (next.next_up(), asked); // right above them, they cannot reach it
            }
        }
        ((1.0 / self.alpha).ln(), 0)
    }
}

/// The share that a thing surely has (one mistake in ten thousand) when `x` of `n` examples have it: the lower end of
/// the exact interval of Clopper and Pearson.
pub(super) fn at_least(x: usize, n: usize) -> f64 {
    if x == 0 {
        return 0.0;
    }
    // The chance of x or more of n, when each has it with the share p.
    let tail = |p: f64| {
        let mut one = (1.0 - p).powi(n as i32);
        let mut below = 0.0;
        for i in 0..x {
            below += one;
            one *= (n - i) as f64 / (i + 1) as f64 * p / (1.0 - p);
        }
        1.0 - below
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let p = (lo + hi) / 2.0;
        if tail(p) < 1e-4 {
            lo = p;
        } else {
            hi = p;
        }
    }
    lo
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(n: usize, k: usize) -> f64 {
        (0..k).fold(1.0, |c, i| c * (n - i) as f64 / (i + 1) as f64)
    }

    /// `exact` is the tail, summed another way (from the top, with plain products), for every small table.
    #[test]
    fn the_exact_chance_is_the_sum_of_the_tail() {
        let f = Facts::new(24);
        for n in 2..=24usize {
            for a in 1..n {
                for k in 1..n {
                    for x in k.saturating_sub(n - a)..=k.min(a) {
                        let tail: f64 = (x..=k.min(a)).rev().filter(|i| k - i <= n - a).map(|i| choose(a, i) * choose(n - a, k - i)).sum::<f64>() / choose(n, k);
                        let got = f.exact(x, k, a, n);
                        if x as f64 <= k as f64 * a as f64 / n as f64 {
                            assert_eq!(got, 0.0);
                        } else {
                            assert!(((-got).exp() - tail).abs() < 1e-9 * tail.max(1e-9), "n {n} a {a} k {k} x {x}: {} {tail}", (-got).exp());
                            // The bound never says more than the truth.
                            assert!(bound(x, k, k as f64 * a as f64 / n as f64) <= got + 1e-9);
                            assert!(got <= f.ceiling(k, a, n) + 1e-9);
                        }
                    }
                }
            }
        }
    }

    /// The test inside strata against the truth: every way to give out the labels inside each stratum, for every set
    /// of runs. Two free strata with other shares of A, one with runs of A only.
    #[test]
    fn the_bound_inside_strata_holds_for_every_split() {
        let codes = [0u32, 0, 0, 0, 1, 1, 1, 1, 1, 2, 2];
        let a = [true, false, false, false, true, true, true, false, false, true, true];
        let s = Strata::new(codes.to_vec(), &a);
        assert_eq!((s.count(), s.mixed_a), (3, 4));
        let splits: Vec<u64> = (0u64..1 << 11).filter(|x| (x & 15).count_ones() == 1 && ((x >> 4) & 31).count_ones() == 3 && x >> 9 == 3).collect();
        assert_eq!(splits.len(), 40);
        let mut scratch = Vec::new();
        let mut sure = 0;
        for set in 0u64..1 << 11 {
            let hits: Vec<usize> = splits.iter().map(|x| (x & set).count_ones() as usize).collect();
            for &x in &hits {
                let truth = hits.iter().filter(|h| **h >= x).count() as f64 / hits.len() as f64;
                let got = s.test(&[set], x, &mut scratch);
                assert!((-got).exp() + 1e-12 >= truth, "set {set:b} x {x}");
                sure += usize::from(got > 0.5);
            }
        }
        assert!(sure > 100, "the test says something");
    }

    /// The bar: things that could never pass are not counted, and the sum of the chances stays under alpha.
    #[test]
    fn the_bar_counts_only_what_can_reach_it() {
        let (n, a) = (40, 20);
        let f = Facts::new(n);
        let ceilings: Vec<f64> = (0..=n).map(|k| f.ceiling(k, a, n)).collect();
        let mut fam = Family::new(0.02, n);
        fam.of[3] = 1_000_000; // in 3 runs: at best a chance of 0.1
        fam.of[18] = 10;
        let (bar, asked) = fam.bar(&ceilings);
        assert_eq!(asked, 10);
        assert!((bar - (10.0f64 / 0.02).ln()).abs() < 1e-9);
        assert!(ceilings[3] < bar && ceilings[18] > bar);
        // Things that can just reach it are counted, or the bar is right above them; and no lower bar would hold.
        let mut last = bar;
        for (k, more) in [(12, 5_000), (9, 100), (11, 40_000), (18, 3), (19, 1_000_000), (3, 1)] {
            fam.of[k] += more;
            let (bar, asked) = fam.bar(&ceilings);
            let reach = |t: f64| ceilings.iter().zip(&fam.of).filter(|(c, _)| **c >= t).map(|(_, n)| *n).sum::<u64>();
            assert!(reach(bar) as f64 * (-bar).exp() <= 0.02 + 1e-12 && reach(bar) <= asked, "{bar} {asked}");
            let lower = bar - 1e-6;
            assert!(reach(lower) as f64 * (-lower).exp() > 0.02, "{bar} {asked}");
            assert!(bar >= last, "more questions, a higher bar");
            last = bar;
        }
        assert_eq!(Family::new(0.02, n).bar(&ceilings).1, 0);
    }

    #[test]
    fn sets_of_runs() {
        let bits = [1u64 | 1 << 63, 0, 1 << 5];
        assert_eq!(ones(&bits).collect::<Vec<_>>(), [0, 63, 133]);
        assert_eq!((weight(&bits), overlap(&bits, &[1, 7, 1 << 5])), (3, 2));
    }

    #[test]
    fn the_sure_share_of_some_examples() {
        assert_eq!((at_least(0, 16), at_least(0, 0)), (0.0, 0.0));
        // All of 16: p^16 = 1/10,000.
        assert!((at_least(16, 16) - 1e-4f64.powf(1.0 / 16.0)).abs() < 1e-6);
        assert!((at_least(1, 1) - 1e-4).abs() < 1e-6);
        // 15 or 16 of 16: 16 p^15 (1 - p) + p^16 = 1/10,000.
        let p = at_least(15, 16);
        assert!((16.0 * p.powi(15) * (1.0 - p) + p.powi(16) - 1e-4).abs() < 1e-8, "{p}");
    }
}
