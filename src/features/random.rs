//! The decoration random: a `WorldgenRandom` over a Xoroshiro stream, as features receive it.

use crate::rng::{WorldgenRandom, Xoroshiro128PlusPlus};

/// `WorldgenRandom` with Xoroshiro underneath: every draw goes through `next(bits)`, which takes
/// the top bits of one 64-bit output, so `nextDouble` and `nextLong` cost two outputs each.
#[derive(Debug, Clone)]
pub struct FeatureRandom(Xoroshiro128PlusPlus);

impl FeatureRandom {
    /// `setDecorationSeed` for the chunk at `(block_x, block_z)`, as the game computes it.
    pub fn decoration_seed(world_seed: i64, block_x: i32, block_z: i32) -> i64 {
        WorldgenRandom::new(0).set_decoration_seed(world_seed, block_x, block_z)
    }

    /// `setFeatureSeed(decorationSeed, index, step)`.
    pub fn for_feature(decoration_seed: i64, index: i32, step: i32) -> Self {
        Self(Xoroshiro128PlusPlus::from_seed(
            decoration_seed
                .wrapping_add(i64::from(index))
                .wrapping_add(10000_i64.wrapping_mul(i64::from(step))),
        ))
    }

    /// `next(bits)`.
    #[inline]
    pub fn next_bits(&mut self, bits: u32) -> i32 {
        (self.0.next_long() as u64 >> (64 - bits)) as i32
    }

    /// `BitRandomSource.nextInt(bound)`.
    #[inline]
    pub fn next_int(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next_bits(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next_bits(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    /// `Mth.randomBetweenInclusive`.
    #[inline]
    pub fn between_inclusive(&mut self, min: i32, max: i32) -> i32 {
        self.next_int(max - min + 1) + min
    }

    #[inline]
    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * 5.9604645E-8
    }

    #[inline]
    pub fn next_double(&mut self) -> f64 {
        let high = i64::from(self.next_bits(26));
        let low = i64::from(self.next_bits(27));
        ((high << 27) + low) as f64 * 1.1102230246251565E-16
    }

    #[inline]
    pub fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }

    #[inline]
    pub fn next_long(&mut self) -> i64 {
        let high = i64::from(self.next_bits(32));
        let low = i64::from(self.next_bits(32));
        (high << 32).wrapping_add(low)
    }
}
