//! `XoroshiroRandomSource` and its positional factory, as noise seeding uses them.

use md5::{Digest, Md5};

use crate::rng::{Xoroshiro128PlusPlus, upgrade_seed_to_128bit};

/// `XoroshiroRandomSource`: draws come straight off the Xoroshiro stream.
#[derive(Debug, Clone)]
pub struct XoroshiroRandom {
    rng: Xoroshiro128PlusPlus,
}

/// `XoroshiroPositionalRandomFactory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionalFactory {
    lo: i64,
    hi: i64,
}

impl XoroshiroRandom {
    pub fn new(seed: i64) -> Self {
        let (lo, hi) = upgrade_seed_to_128bit(seed);
        Self::from_pair(lo, hi)
    }

    pub fn from_pair(lo: i64, hi: i64) -> Self {
        Self {
            rng: Xoroshiro128PlusPlus::new(lo, hi),
        }
    }

    #[inline]
    pub fn next_long(&mut self) -> i64 {
        self.rng.next_long()
    }

    /// `nextInt()`: the low 32 bits of one long.
    #[inline]
    fn next_int(&mut self) -> u32 {
        self.rng.next_long() as u32
    }

    /// `nextInt(bound)`: multiply-shift with rejection, `bound` positive.
    #[inline]
    pub fn next_int_bounded(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        let bound = bound as u32;
        let mut product = u64::from(self.next_int()) * u64::from(bound);
        let mut low = product & 0xFFFF_FFFF;
        if low < u64::from(bound) {
            let threshold = u64::from(bound.wrapping_neg() % bound);
            while low < threshold {
                product = u64::from(self.next_int()) * u64::from(bound);
                low = product & 0xFFFF_FFFF;
            }
        }
        (product >> 32) as i32
    }

    /// `nextFloat()`: 24 bits scaled by 2^-24.
    #[inline]
    pub fn next_float(&mut self) -> f32 {
        self.rng.next_float()
    }

    /// `nextDouble()`: 53 bits scaled by 2^-53.
    #[inline]
    pub fn next_double(&mut self) -> f64 {
        (self.rng.next_long() as u64 >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }

    pub fn fork_positional(&mut self) -> PositionalFactory {
        PositionalFactory {
            lo: self.rng.next_long(),
            hi: self.rng.next_long(),
        }
    }
}

impl PositionalFactory {
    /// `at(x, y, z)`: the stream a block position seeds, as in `Mth.getSeed`.
    pub fn at(&self, x: i32, y: i32, z: i32) -> XoroshiroRandom {
        let mut seed = i64::from(x.wrapping_mul(3129871))
            ^ i64::from(z).wrapping_mul(116129781)
            ^ i64::from(y);
        seed = seed
            .wrapping_mul(seed)
            .wrapping_mul(42317861)
            .wrapping_add(seed.wrapping_mul(11));
        XoroshiroRandom::from_pair((seed >> 16) ^ self.lo, self.hi)
    }

    /// `fromHashOf`: the MD5 of the name, halves big-endian, xored with the factory's pair.
    pub fn from_hash_of(&self, name: &str) -> XoroshiroRandom {
        let digest: [u8; 16] = Md5::digest(name.as_bytes()).into();
        let digest = u128::from_be_bytes(digest);
        let (lo, hi) = ((digest >> 64) as i64, digest as i64);
        XoroshiroRandom::from_pair(lo ^ self.lo, hi ^ self.hi)
    }
}
