//! Bucket sizes and the merge of a bucket split across two statements.

use crate::types::Bucket;

/// Bucket sizes a read may use: 1 s, 5 s, 10 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 1 d.
pub const BUCKET_LADDER_MS: [i64; 10] = [
    1_000, 5_000, 10_000, 30_000, 60_000, 300_000, 900_000, 3_600_000, 21_600_000, 86_400_000,
];

/// The smallest ladder size that splits `span_ms` into at most `max_buckets` buckets (the largest
/// size when none does).
pub fn pick_bucket(span_ms: i64, max_buckets: u32) -> i64 {
    let max = i64::from(max_buckets.max(1));
    let span = span_ms.max(1);
    BUCKET_LADDER_MS
        .iter()
        .copied()
        .find(|size| (span + size - 1) / size <= max)
        .unwrap_or(BUCKET_LADDER_MS[BUCKET_LADDER_MS.len() - 1])
}

impl Bucket {
    /// Folds `other` (the same bucket, from another partition) into this one: lowest low, highest high,
    /// count-weighted mean.
    pub fn merge(&mut self, other: &Bucket) {
        let total = self.count + other.count;
        if total > 0 {
            self.mean =
                (self.mean * self.count as f64 + other.mean * other.count as f64) / total as f64;
        }
        self.lo = self.lo.min(other.lo);
        self.hi = self.hi.max(other.hi);
        self.count = total;
        self.not_good = match (self.not_good, other.not_good) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        self.first_at = self.first_at.min(other.first_at);
        self.last_at = self.last_at.max(other.last_at);
    }
}

/// Buckets of one tag arriving statement by statement, oldest first. The newest bucket is held back
/// until the next statement shows whether it continues there.
#[derive(Debug, Default)]
pub struct BucketMerger {
    pending: Option<Bucket>,
}

impl BucketMerger {
    /// Takes one statement's buckets (ascending) and returns those that are complete.
    pub fn push(&mut self, buckets: Vec<Bucket>) -> Vec<Bucket> {
        let mut out = Vec::with_capacity(buckets.len());
        for b in buckets {
            match self.pending.take() {
                Some(mut p) if p.start_ms == b.start_ms => {
                    p.merge(&b);
                    self.pending = Some(p);
                }
                Some(p) => {
                    out.push(p);
                    self.pending = Some(b);
                }
                None => self.pending = Some(b),
            }
        }
        out
    }

    /// The held-back bucket, at the end of the read.
    pub fn finish(&mut self) -> Option<Bucket> {
        self.pending.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(start_ms: i64, lo: f64, hi: f64, mean: f64, count: u64) -> Bucket {
        Bucket {
            start_ms,
            lo,
            hi,
            mean,
            count,
            not_good: Some(0),
            first_at: start_ms,
            last_at: start_ms + 1,
        }
    }

    #[test]
    fn ladder_picks_the_smallest_size_that_fits() {
        // One hour on 4000 buckets: 1 s gives 3600.
        assert_eq!(pick_bucket(3_600_000, 4_000), 1_000);
        // One day on 800 buckets: 86 400 s / 800 = 108 s → 5 min (288 buckets); 1 min gives 1440.
        assert_eq!(pick_bucket(86_400_000, 800), 300_000);
        // Exactly on the edge: 60 s in 60 buckets of 1 s.
        assert_eq!(pick_bucket(60_000, 60), 1_000);
        assert_eq!(pick_bucket(60_001, 60), 5_000);
        // A year in 10 buckets: nothing fits, so the largest size.
        assert_eq!(pick_bucket(365 * 86_400_000, 10), 86_400_000);
        // Zero buckets asked for counts as one.
        assert_eq!(pick_bucket(500, 0), 1_000);
    }

    #[test]
    fn merge_keeps_extremes_and_weights_the_mean() {
        let mut a = b(0, 1.0, 5.0, 2.0, 2);
        let mut other = b(0, 0.5, 4.0, 5.0, 6);
        other.not_good = Some(3);
        other.first_at = -5;
        other.last_at = 50;
        a.merge(&other);
        assert_eq!(a.lo, 0.5);
        assert_eq!(a.hi, 5.0);
        assert_eq!(a.count, 8);
        assert!((a.mean - 4.25).abs() < 1e-12);
        assert_eq!(a.not_good, Some(3));
        assert_eq!((a.first_at, a.last_at), (-5, 50));
    }

    #[test]
    fn merger_joins_a_bucket_split_across_statements() {
        let mut m = BucketMerger::default();
        let first = m.push(vec![b(0, 1.0, 1.0, 1.0, 1), b(60, 2.0, 2.0, 2.0, 1)]);
        assert_eq!(
            first.iter().map(|x| x.start_ms).collect::<Vec<_>>(),
            vec![0]
        );
        let second = m.push(vec![b(60, 4.0, 4.0, 4.0, 1), b(120, 3.0, 3.0, 3.0, 1)]);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].start_ms, 60);
        assert_eq!((second[0].lo, second[0].hi, second[0].count), (2.0, 4.0, 2));
        assert!((second[0].mean - 3.0).abs() < 1e-12);
        let last = m.finish().map(|x| x.start_ms);
        assert_eq!(last, Some(120));
        assert_eq!(m.finish(), None);
        // An empty statement changes nothing.
        assert!(m.push(Vec::new()).is_empty());
    }
}
