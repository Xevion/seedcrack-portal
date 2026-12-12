//! Fast evaluation of a portal's eye requirements across many world seeds.
//!
//! A portal room's eyes are draws `offset..offset + 12` of a Xoroshiro stream seeded from
//! the world seed, the chunk, and the structure slot. The offset is fixed by the stronghold
//! layout, which depends only on the low 48 bits of the world seed. So the offset is computed
//! once per layout and then reused for every value of the upper 16 bits.
//!
//! The Xoroshiro128 state update is linear over GF(2), so skipping `offset` draws is a
//! 128x128 bit-matrix product instead of `offset` steps.

#![expect(
    clippy::inline_always,
    reason = "the per-seed check runs 65,536 times per layout; its helpers must inline into it"
)]

use std::borrow::Cow;
use std::sync::OnceLock;

use crate::rng::upgrade_seed_to_128bit;
use crate::stronghold_gen::ChunkEyeReq;

const STRONGHOLD_STRUCTURE_INDEX: i64 = 19;
const STRONGHOLD_STEP: i64 = 4;
const FLOAT_SCALE: f32 = 5.960_464_5E-8;

#[inline(always)]
fn step(s0: u64, s1: u64) -> (u64, u64, u64) {
    let out = s0.wrapping_add(s1).rotate_left(17).wrapping_add(s0);
    let t = s1 ^ s0;
    (out, s0.rotate_left(49) ^ t ^ (t << 21), t.rotate_left(28))
}

#[inline(always)]
fn transition(v: u128) -> u128 {
    let (_, a, b) = step(v as u64, (v >> 64) as u64);
    u128::from(a) | u128::from(b) << 64
}

/// Seeds a Xoroshiro stream from a 64-bit seed (`RandomSupport.upgradeSeedTo128bit`).
#[inline(always)]
fn seeded(seed: i64) -> (u64, u64) {
    let (lo, hi) = upgrade_seed_to_128bit(seed);
    let (lo, hi) = (lo as u64, hi as u64);
    if lo | hi == 0 {
        (0x9E37_79B9_7F4A_7C15, 0x6A09_E667_F3BC_C909)
    } else {
        (lo, hi)
    }
}

/// `WorldgenRandom.nextLong`: two `next(32)` words, the low one sign-extended.
#[inline(always)]
fn worldgen_long(s0: &mut u64, s1: &mut u64) -> i64 {
    let (a, n0, n1) = step(*s0, *s1);
    let (b, m0, m1) = step(n0, n1);
    *s0 = m0;
    *s1 = m1;
    (i64::from((a >> 32) as u32 as i32) << 32).wrapping_add(i64::from((b >> 32) as u32 as i32))
}

/// A 128x128 bit matrix over GF(2), stored as the image of each basis bit.
#[derive(Clone)]
pub struct Jump {
    cols: [u128; 128],
}

impl Jump {
    fn identity() -> Self {
        let mut cols = [0u128; 128];
        for (j, c) in cols.iter_mut().enumerate() {
            *c = 1u128 << j;
        }
        Self { cols }
    }

    #[inline(always)]
    pub fn apply(&self, mut v: u128) -> u128 {
        let mut out = 0u128;
        while v != 0 {
            out ^= self.cols[v.trailing_zeros() as usize];
            v &= v - 1;
        }
        out
    }

    /// `self` applied after `first`.
    fn after(&self, first: &Self) -> Self {
        let mut cols = [0u128; 128];
        for (c, f) in cols.iter_mut().zip(first.cols.iter()) {
            *c = self.apply(*f);
        }
        Self { cols }
    }

    /// The matrix for `draws` consecutive state transitions.
    pub fn for_draws(draws: u32) -> Self {
        assert!(draws < 1 << POWER_COUNT, "draw offset {draws} out of range");
        let powers = powers();
        let mut cols = [0u128; 128];
        for (j, c) in cols.iter_mut().enumerate() {
            let mut v = 1u128 << j;
            for (k, table) in powers.iter().enumerate() {
                if draws >> k & 1 == 1 {
                    v = table.apply(v);
                }
            }
            *c = v;
        }
        Self { cols }
    }

    /// [`Jump::for_draws`], memoized: layouts reuse a small set of draw offsets.
    pub fn cached(draws: u32) -> Cow<'static, Self> {
        static CACHE: OnceLock<Box<[OnceLock<Box<Jump>>]>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| (0..CACHED_DRAWS).map(|_| OnceLock::new()).collect());
        cache.get(draws as usize).map_or_else(
            || Cow::Owned(Self::for_draws(draws)),
            |slot| Cow::Borrowed(&**slot.get_or_init(|| Box::new(Self::for_draws(draws)))),
        )
    }

    /// Image of each state bit, as `(low, high)` words ready for upload to a GPU.
    pub fn words(&self) -> impl Iterator<Item = u64> + '_ {
        self.cols
            .iter()
            .flat_map(|c| [*c as u64, (*c >> 64) as u64])
    }
}

const POWER_COUNT: u32 = 20;
/// Draw offsets seen in practice stay under about 3,000.
const CACHED_DRAWS: usize = 1 << 13;

/// Transition matrices for 1, 2, 4, ... 2^19 draws.
fn powers() -> &'static [JumpTable] {
    static POWERS: OnceLock<Vec<JumpTable>> = OnceLock::new();
    POWERS.get_or_init(|| {
        let mut base = Jump::identity();
        for (j, c) in base.cols.iter_mut().enumerate() {
            *c = transition(1u128 << j);
        }
        let mut tables = Vec::new();
        for _ in 0..POWER_COUNT {
            tables.push(JumpTable::new(&base));
            base = base.after(&base);
        }
        tables
    })
}

/// A [`Jump`] expanded into nibble lookup tables: applying it is 32 loads and XORs.
struct JumpTable {
    nibbles: Box<[[u128; 16]; 32]>,
}

impl JumpTable {
    fn new(jump: &Jump) -> Self {
        let mut nibbles = Box::new([[0u128; 16]; 32]);
        for (n, table) in nibbles.iter_mut().enumerate() {
            for v in 1..16usize {
                let low = v & (v - 1);
                table[v] = table[low] ^ jump.cols[n * 4 + v.trailing_zeros() as usize];
            }
        }
        Self { nibbles }
    }

    #[inline(always)]
    fn apply(&self, v: u128) -> u128 {
        let mut out = 0u128;
        for (n, table) in self.nibbles.iter().enumerate() {
            out ^= table[(v >> (n * 4)) as usize & 15];
        }
        out
    }
}

/// One chunk's eye requirement, moved forward to its first required eye roll.
pub struct JumpReq {
    pub block_x: i32,
    pub block_z: i32,
    /// Draws consumed in the chunk's stream before the first required eye roll.
    pub draw_offset: u32,
    /// Bit `l` requires an eye from draw `draw_offset + l`; bit 0 is always set.
    pub eye_mask: u16,
}

/// The requirements that constrain a world seed, the one with the most eyes first.
///
/// A scan rejects on the first requirement far more often when it holds more eyes, and a
/// requirement that starts at its first eye lets a filter test that roll without stepping.
pub fn jump_requirements(reqs: &[ChunkEyeReq]) -> Vec<JumpReq> {
    let mut out: Vec<JumpReq> = reqs
        .iter()
        .filter(|r| r.eye_mask != 0)
        .map(|r| {
            let skipped = r.eye_mask.trailing_zeros();
            JumpReq {
                block_x: r.chunk_x * 16,
                block_z: r.chunk_z * 16,
                draw_offset: r.draw_offset + skipped,
                eye_mask: r.eye_mask >> skipped,
            }
        })
        .collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.eye_mask.count_ones()));
    out
}

/// Eye requirements of one portal with their skip-ahead tables precomputed.
pub struct PortalCheck {
    chunks: Vec<(i32, i32, u16, JumpTable)>,
}

impl PortalCheck {
    /// Chunks holding none of the frames impose no requirement and are skipped.
    pub fn new(reqs: &[ChunkEyeReq]) -> Self {
        let chunks = jump_requirements(reqs)
            .into_iter()
            .map(|r| {
                let table = JumpTable::new(&Jump::cached(r.draw_offset));
                (r.block_x, r.block_z, r.eye_mask, table)
            })
            .collect();
        Self { chunks }
    }

    /// True if every required frame has an eye for this world seed.
    #[inline]
    pub fn all_eyes(&self, world_seed: i64) -> bool {
        let (mut s0, mut s1) = seeded(world_seed);
        let m = worldgen_long(&mut s0, &mut s1) | 1;
        let n = worldgen_long(&mut s0, &mut s1) | 1;
        for (block_x, block_z, mask, jump) in &self.chunks {
            let decoration = i64::from(*block_x)
                .wrapping_mul(m)
                .wrapping_add(i64::from(*block_z).wrapping_mul(n))
                ^ world_seed;
            let feature = decoration
                .wrapping_add(STRONGHOLD_STRUCTURE_INDEX)
                .wrapping_add(10000 * STRONGHOLD_STEP);
            let (a, b) = seeded(feature);
            let v = jump.apply(u128::from(a) | u128::from(b) << 64);
            let (mut a, mut b) = (v as u64, (v >> 64) as u64);
            let last = 15 - mask.leading_zeros();
            for l in 0..=last {
                let (out, na, nb) = step(a, b);
                a = na;
                b = nb;
                if mask >> l & 1 == 1 && ((out >> 40) as i64 as f32) * FLOAT_SCALE <= 0.9 {
                    return false;
                }
            }
        }
        true
    }

    /// World seeds `(high << 48) | low48` for which every required frame has an eye.
    pub fn scan_high_bits(&self, low48: u64) -> Vec<i64> {
        (0..=0xFFFFu64)
            .map(|high| ((high << 48) | low48) as i64)
            .filter(|&seed| self.all_eyes(seed))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::WorldgenRandom;
    use assert2::assert;

    const KNOWN_SEED: i64 = -4009611042014201934;

    fn known_portal() -> PortalCheck {
        PortalCheck::new(&[ChunkEyeReq {
            chunk_x: 102,
            chunk_z: 68,
            draw_offset: 760,
            eye_mask: 0xFFF,
        }])
    }

    #[test]
    fn jump_matches_stepping() {
        for draws in [0u32, 1, 2, 3, 17, 760, 4095, 10_000] {
            let (mut a, mut b) = seeded(123456789);
            let start = u128::from(a) | u128::from(b) << 64;
            for _ in 0..draws {
                (_, a, b) = step(a, b);
            }
            let jumped = Jump::for_draws(draws).apply(start);
            assert!(
                jumped == u128::from(a) | u128::from(b) << 64,
                "draws={draws}"
            );
        }
    }

    #[test]
    fn known_twelve_eye_seed_passes_and_neighbors_fail() {
        let check = known_portal();
        assert!(check.all_eyes(KNOWN_SEED));
        assert!(!check.all_eyes(KNOWN_SEED ^ 1));
        assert!(!check.all_eyes(KNOWN_SEED.wrapping_add(1 << 48)));
    }

    #[test]
    fn matches_reference_worldgen_random() {
        let (cx, cz, offset) = (7, -3, 41u32);
        // The second mask starts past the offset, so its requirement is moved to its first eye
        for mask in [0b11u16, 0b1010_0100] {
            let check = PortalCheck::new(&[ChunkEyeReq {
                chunk_x: cx,
                chunk_z: cz,
                draw_offset: offset,
                eye_mask: mask,
            }]);
            for seed in (0..4000i64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15u64 as i64)) {
                let mut rng = WorldgenRandom::new(0);
                let dec = rng.set_decoration_seed(seed, cx * 16, cz * 16);
                rng.set_feature_seed(dec, 19, 4);
                for _ in 0..offset {
                    rng.next_float();
                }
                let rolls: [bool; 8] = std::array::from_fn(|_| rng.next_float() > 0.9);
                let expected = (0..8).all(|l| mask >> l & 1 == 0 || rolls[l]);
                assert!(
                    check.all_eyes(seed) == expected,
                    "seed={seed} mask={mask:#b}"
                );
            }
        }
    }

    #[test]
    fn requirements_start_at_their_first_eye_with_the_most_eyes_first() {
        let req = |chunk_x, draw_offset, eye_mask| ChunkEyeReq {
            chunk_x,
            chunk_z: 2,
            draw_offset,
            eye_mask,
        };
        let reqs = jump_requirements(&[
            req(1, 760, 0b0000_0000_1000),
            req(3, 900, 0),
            req(2, 800, 0b1111_1111_0100),
        ]);
        let got: Vec<_> = reqs
            .iter()
            .map(|r| (r.block_x, r.draw_offset, r.eye_mask))
            .collect();
        assert!(got == vec![(32, 802, 0b11_1111_1101), (16, 763, 1)]);
    }

    #[test]
    fn scan_finds_known_seed_among_all_high_bits() {
        let hits = known_portal().scan_high_bits(KNOWN_SEED as u64 & 0xFFFF_FFFF_FFFF);
        assert!(hits == vec![KNOWN_SEED]);
    }
}
