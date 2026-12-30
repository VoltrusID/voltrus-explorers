//! Frames with changing identifiers and bits, to see what a device reacts to.

use serde::{Deserialize, Serialize};

use crate::error::CanError;
use crate::frame::CanFrame;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bits {
    /// Counts through every combination of the chosen bits.
    Count,
    /// One chosen bit at a time.
    Sweep,
    Random,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FuzzPlan {
    /// First and last identifier; not used when there is a list.
    pub from: u32,
    pub to: u32,
    pub ext: bool,
    #[serde(default)]
    pub ids: Vec<u32>,
    pub random_ids: bool,
    /// The data; bits not chosen stay as they are here.
    pub data: Vec<u8>,
    /// The bits to change, one mask per byte.
    pub mask: Vec<u8>,
    pub bits: Bits,
    /// The same seed gives the same frames again.
    pub seed: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Fuzzer {
    #[serde(skip)]
    plan: Plan,
    /// Frames made so far.
    pub made: u64,
    #[serde(skip)]
    rng: u64,
}

#[derive(Debug, Clone)]
struct Plan {
    p: FuzzPlan,
    ids: u64,
    /// Positions of the chosen bits.
    chosen: Vec<usize>,
}

impl Fuzzer {
    pub fn new(p: FuzzPlan) -> Result<Fuzzer, CanError> {
        let ids = if p.ids.is_empty() {
            if p.from > p.to {
                return Err(CanError::Frame("the first identifier is above the last".into()));
            }
            (p.to - p.from) as u64 + 1
        } else {
            p.ids.len() as u64
        };
        for id in if p.ids.is_empty() { vec![p.from, p.to] } else { p.ids.clone() } {
            CanFrame::with_ext(id, p.ext, &p.data)?;
        }
        let chosen = (0..p.data.len() * 8).filter(|n| p.mask.get(n / 8).is_some_and(|m| m >> (n % 8) & 1 == 1)).collect();
        Ok(Fuzzer { made: 0, rng: p.seed | 1, plan: Plan { p, ids, chosen } })
    }

    /// Frames until everything was tried once; `None` for random bits, or more than can be counted.
    pub fn total(&self) -> Option<u64> {
        let n = self.plan.chosen.len() as u32;
        let patterns = match self.plan.p.bits {
            _ if n == 0 => 1,
            Bits::Count => 1u64.checked_shl(n)?,
            Bits::Sweep => n as u64,
            Bits::Random => return None,
        };
        if self.plan.p.random_ids { None } else { patterns.checked_mul(self.plan.ids) }
    }

    fn random(&mut self) -> u64 {
        // SplitMix64.
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// The next frame: every identifier with one pattern, then the next pattern.
    pub fn next_frame(&mut self) -> Result<CanFrame, CanError> {
        let (ids, n) = (self.plan.ids, self.made);
        let at = if self.plan.p.random_ids { self.random() % ids } else { n % ids };
        let round = if self.plan.p.random_ids { n } else { n / ids };
        let random = if self.plan.p.bits == Bits::Random { (0..self.plan.chosen.len().div_ceil(64)).map(|_| self.random()).collect() } else { Vec::new() };
        let Plan { p, chosen, .. } = &self.plan;
        let id = p.ids.get(at as usize).copied().unwrap_or(p.from + at as u32);
        let mut data = p.data.clone();
        for (k, &bit) in chosen.iter().enumerate() {
            let on = match p.bits {
                Bits::Count => k < 64 && round >> k & 1 == 1,
                Bits::Sweep => round as usize % chosen.len() == k,
                Bits::Random => random[k / 64] >> (k % 64) & 1 == 1,
            };
            let m = 1 << (bit % 8);
            if on { data[bit / 8] |= m } else { data[bit / 8] &= !m }
        }
        self.made += 1;
        CanFrame::with_ext(id, p.ext, &data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> FuzzPlan {
        FuzzPlan { from: 0x100, to: 0x101, ext: false, ids: vec![], random_ids: false, data: vec![0xF0, 0xAA], mask: vec![0x05, 0], bits: Bits::Count, seed: 7 }
    }

    fn run(p: FuzzPlan, n: usize) -> Vec<(u32, Vec<u8>)> {
        let mut f = Fuzzer::new(p).unwrap();
        (0..n).map(|_| f.next_frame().unwrap()).map(|f| (f.id, f.data)).collect()
    }

    #[test]
    fn counts_and_sweeps_only_the_chosen_bits() {
        assert_eq!(Fuzzer::new(plan()).unwrap().total(), Some(8));
        let v = run(plan(), 9);
        assert_eq!(v[..3], [(0x100, vec![0xF0, 0xAA]), (0x101, vec![0xF0, 0xAA]), (0x100, vec![0xF1, 0xAA])]);
        assert_eq!((v[7].1[0], v[8].1[0]), (0xF5, 0xF0), "all four patterns, then from the start");
        let v = run(FuzzPlan { bits: Bits::Sweep, ids: vec![0x7FF], ..plan() }, 3);
        assert_eq!(v.iter().map(|f| (f.0, f.1[0])).collect::<Vec<_>>(), vec![(0x7FF, 0xF1), (0x7FF, 0xF4), (0x7FF, 0xF1)]);
    }

    #[test]
    fn random_repeats_with_its_seed() {
        let p = FuzzPlan { bits: Bits::Random, random_ids: true, mask: vec![0xFF, 0x0F], to: 0x1FF, ..plan() };
        let (a, b, c) = (run(p.clone(), 500), run(p.clone(), 500), run(FuzzPlan { seed: 99, ..p.clone() }, 500));
        assert!(a == b && a != c && Fuzzer::new(p).unwrap().total().is_none());
        assert!(a.iter().all(|(id, d)| (0x100..=0x1FF).contains(id) && d[1] & 0xF0 == 0xA0));
        assert!(a.iter().map(|f| f.0).collect::<std::collections::HashSet<_>>().len() > 100);
    }

    #[test]
    fn bad_plans() {
        assert!(Fuzzer::new(FuzzPlan { from: 5, to: 4, ..plan() }).is_err());
        assert!(Fuzzer::new(FuzzPlan { to: 0x800, ..plan() }).is_err());
        assert!(Fuzzer::new(FuzzPlan { data: vec![0; 9], ..plan() }).is_err());
        let one = FuzzPlan { mask: vec![], ..plan() };
        assert_eq!(Fuzzer::new(one.clone()).unwrap().total(), Some(2));
        assert_eq!(run(one, 3)[2], (0x100, vec![0xF0, 0xAA]));
        assert!(Fuzzer::new(FuzzPlan { data: vec![0; 8], mask: vec![0xFF; 8], ..plan() }).unwrap().total().is_none());
    }
}
