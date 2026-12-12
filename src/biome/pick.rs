//! Where the biome search moves a stronghold, as far as the low 48 seed bits decide it.
//!
//! `findBiomeHorizontal` keeps one of the preferred quarts it scans by reservoir sampling: the
//! `k`-th preferred quart (counting from 0) replaces the kept one when `nextInt(k + 1)` is 0.
//! The draws come from a random seeded by the low 48 bits alone, so those bits fix which draws
//! are 0 without knowing any biome. The last such `k` over the whole square is the quart kept
//! when every quart is preferred, called the pick here.
//!
//! The start chunk predicted from a pick is the chunk of the quart at that scan position. It is
//! the real start whenever the quarts scanned up to the pick are all preferred, and the fewer
//! quarts that takes, the more often it holds.

use super::search::{SEARCH_QUARTS, search_chunk};
use crate::rng::LegacyRandom;
use crate::rng::legacy::{LCG_INCREMENT, LCG_MODULUS_MASK, LCG_MULTIPLIER};
use crate::stronghold::ChunkPos;

/// The largest pick: the last quart of the searched square.
pub const MAX_PICK: u32 = SEARCH_QUARTS - 1;

/// Draws tested together, each from its own generator state.
const LANES: usize = 4;
const _: () = assert!((MAX_PICK as usize).is_multiple_of(LANES));

/// `state * STRIDE.0 + STRIDE.1` advances the generator by `LANES` draws.
const STRIDE: (u64, u64) = {
    let (mut multiplier, mut increment) = (1u64, 0u64);
    let mut lane = 0;
    while lane < LANES {
        multiplier = multiplier.wrapping_mul(LCG_MULTIPLIER) & LCG_MODULUS_MASK;
        increment = increment
            .wrapping_mul(LCG_MULTIPLIER)
            .wrapping_add(LCG_INCREMENT)
            & LCG_MODULUS_MASK;
        lane += 1;
    }
    (multiplier, increment)
};

/// 31-bit draws from here up may land in a bound's last, partial block, which `nextInt` redraws.
const REDRAW_FLOOR: u64 = (1 << 31) - SEARCH_QUARTS as u64;

/// Whether `nextInt(k + 1)` is 0 for the 31 bits it drew, as `bits * multiplier < limit` in
/// wrapping arithmetic.
#[derive(Clone, Copy)]
struct ZeroTest {
    multiplier: u64,
    limit: u64,
}

impl ZeroTest {
    #[inline]
    const fn holds(self, bits: u64) -> bool {
        bits.wrapping_mul(self.multiplier) < self.limit
    }
}

static ZERO_TESTS: [ZeroTest; SEARCH_QUARTS as usize] = {
    let mut tests = [ZeroTest {
        multiplier: 0,
        limit: 0,
    }; SEARCH_QUARTS as usize];
    let mut k = 1;
    while k < SEARCH_QUARTS as usize {
        let bound = k as u64 + 1;
        tests[k] = if bound.is_power_of_two() {
            // BitRandomSource.nextInt: (bound * next(31)) >> 31, zero below 2^31 / bound
            ZeroTest {
                multiplier: 1,
                limit: (1 << 31) / bound,
            }
        } else {
            // bits % bound == 0 exactly when bits * ceil(2^64 / bound) wraps to below that factor
            let factor = u64::MAX / bound + 1;
            ZeroTest {
                multiplier: factor,
                limit: factor,
            }
        };
        k += 1;
    }
    tests
};

/// The pick by the game's own loop: the last `k` whose `nextInt(k + 1)` is 0.
#[cold]
fn pick_draw_by_draw(search_seed: i64) -> u32 {
    let mut random = LegacyRandom::new(search_seed);
    // BiomeSource.findBiomeHorizontal: random.nextInt(m + 1) == 0 replaces the kept quart
    (1..SEARCH_QUARTS)
        .filter(|&k| random.next_int_bounded(k as i32 + 1) == 0)
        .last()
        .unwrap_or(0)
}

/// The pick of the search seeded by `search_seed`, if it is at most `max_pick`.
///
/// Most strongholds fail a small `max_pick` within a few hundred draws, so this stops at the
/// first 0 past it and tests `LANES` draws per step.
#[inline]
pub fn pick_within(search_seed: i64, max_pick: u32) -> Option<u32> {
    let mut state = (search_seed as u64 ^ LCG_MULTIPLIER) & LCG_MODULUS_MASK;
    let mut lanes = [0u64; LANES];
    for lane in &mut lanes {
        state = state
            .wrapping_mul(LCG_MULTIPLIER)
            .wrapping_add(LCG_INCREMENT)
            & LCG_MODULUS_MASK;
        *lane = state;
    }
    let mut pick = 0;
    for first in (1..SEARCH_QUARTS).step_by(LANES) {
        let (mut zeros, mut redraw) = (0u32, false);
        for (lane, state) in lanes.iter_mut().enumerate() {
            let bits = *state >> 17;
            zeros |= u32::from(ZERO_TESTS[first as usize + lane].holds(bits)) << lane;
            redraw |= bits >= REDRAW_FLOOR;
            *state = state.wrapping_mul(STRIDE.0).wrapping_add(STRIDE.1) & LCG_MODULUS_MASK;
        }
        // A redraw shifts every later draw by one state, which the lanes cannot follow
        if redraw {
            return Some(pick_draw_by_draw(search_seed)).filter(|&pick| pick <= max_pick);
        }
        if zeros != 0 {
            let last = first + zeros.ilog2();
            if last > max_pick {
                return None;
            }
            pick = last;
        }
    }
    Some(pick)
}

/// The start chunk of a stronghold at `ring` when its search keeps the quart at scan position
/// `pick`.
pub fn predicted_start(ring: ChunkPos, pick: u32) -> ChunkPos {
    search_chunk(ring, pick)
}

#[cfg(test)]
mod tests {
    use assert2::{assert, check};
    use rand::rngs::StdRng;
    use rand::{RngExt, SeedableRng};
    use rayon::prelude::*;

    use super::*;
    use crate::biome::StrongholdFinder;
    use crate::stronghold::generate_ring_strongholds;

    const MULTIPLIER_INVERSE: u64 = 0xDFE05BCB1365;

    /// A search seed whose `k`-th draw reads `bits` from the generator.
    fn seed_drawing(k: u32, bits: u64) -> i64 {
        let mut state = (bits << 17) | 0x1ABCD;
        for _ in 0..k {
            state = state
                .wrapping_sub(LCG_INCREMENT)
                .wrapping_mul(MULTIPLIER_INVERSE)
                & LCG_MODULUS_MASK;
        }
        (state ^ LCG_MULTIPLIER) as i64
    }

    #[test]
    fn zero_tests_agree_with_next_int_below_the_redraw_floor() {
        for k in 1..=MAX_PICK {
            let bound = u64::from(k) + 1;
            let multiples = [0, 1, 2, (1 << 30) / bound, (REDRAW_FLOOR - 1) / bound];
            let around = multiples
                .iter()
                .flat_map(|multiple| (multiple * bound).saturating_sub(1)..=multiple * bound + 1)
                .chain([REDRAW_FLOOR - 1]);
            for bits in around.filter(|&bits| bits < REDRAW_FLOOR) {
                let drawn = LegacyRandom::new(seed_drawing(1, bits)).next_int_bounded(bound as i32);
                check!(
                    ZERO_TESTS[k as usize].holds(bits) == (drawn == 0),
                    "{bits} below {bound}"
                );
            }
        }
    }

    #[test]
    fn selection_matches_the_draw_by_draw_search() {
        let mut rng = StdRng::seed_from_u64(0x91C4);
        let mut seeds: Vec<i64> = (0..1000).map(|_| rng.random()).collect();
        // nextInt redraws when its 31 bits fall in the last, partial block of the bound
        for k in [2, 5, 200, 201, 1000, 2046, 3000, 3247, MAX_PICK] {
            let bound = u64::from(k) + 1;
            let first_redrawn = (1u64 << 31) - (1u64 << 31) % bound;
            seeds.extend([
                seed_drawing(k, first_redrawn),
                seed_drawing(k, first_redrawn - 1),
                seed_drawing(k, (1 << 31) - 1),
            ]);
        }
        for seed in seeds {
            let pick = pick_draw_by_draw(seed);
            check!(
                pick_within(seed, MAX_PICK) == Some(pick),
                "search seed {seed}"
            );
            check!(pick_within(seed, pick) == Some(pick), "search seed {seed}");
            if pick > 0 {
                check!(pick_within(seed, pick - 1) == None, "search seed {seed}");
            }
        }
    }

    /// Recorded (seed, start chunk) pairs of real strongholds, all from the innermost ring.
    fn recorded_strongholds() -> Vec<(i64, ChunkPos)> {
        let mut recorded = Vec::new();
        for entry in std::fs::read_dir("tests/data/stronghold_truth").unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            let world: serde_json::Value = serde_json::from_str(&text).unwrap();
            let seed = world["seed"].as_i64().unwrap();
            for stronghold in world["strongholds"].as_array().unwrap() {
                let coordinate = |axis: usize| stronghold["start_chunk"][axis].as_i64().unwrap();
                recorded.push((
                    seed,
                    ChunkPos::new(coordinate(0) as i32, coordinate(1) as i32),
                ));
            }
        }
        recorded
    }

    #[test]
    fn certain_predictions_match_a_real_server() {
        let recorded = recorded_strongholds();
        assert!(recorded.len() == 30);
        let mut certain = 0;
        for (seed, start) in recorded {
            let mut finder = StrongholdFinder::new(seed);
            let rings = generate_ring_strongholds(seed);
            let distance = |ring: ChunkPos| {
                i64::from(ring.x - start.x).pow(2) + i64::from(ring.z - start.z).pow(2)
            };
            let index = (0..3)
                .min_by_key(|&index| distance(rings[index].ring))
                .unwrap();
            let pick = pick_within(rings[index].search_seed, MAX_PICK).unwrap();
            if finder.leads_with_preferred(index, pick + 1) {
                certain += 1;
                check!(
                    predicted_start(rings[index].ring, pick) == start,
                    "seed {seed}"
                );
            }
        }
        check!(
            certain >= 3,
            "only {certain} recorded strongholds have a certain prediction"
        );
    }

    /// Whether the predicted start is real, for each stronghold of `seed` where it must be.
    fn certain_predictions(seed: i64) -> Vec<bool> {
        let mut finder = StrongholdFinder::new(seed);
        generate_ring_strongholds(seed)
            .into_iter()
            .enumerate()
            .filter_map(|(index, stronghold)| {
                let pick = pick_within(stronghold.search_seed, MAX_PICK)?;
                finder.leads_with_preferred(index, pick + 1).then(|| {
                    predicted_start(stronghold.ring, pick) == finder.placement(index).start
                })
            })
            .collect()
    }

    #[test]
    fn predicted_start_is_real_when_the_quarts_up_to_the_pick_are_preferred() {
        let mut rng = StdRng::seed_from_u64(0x57A7);
        let seeds: Vec<i64> = (0..16).map(|_| rng.random()).collect();
        let certain: Vec<bool> = seeds
            .par_iter()
            .flat_map_iter(|&seed| certain_predictions(seed))
            .collect();
        check!(
            certain.len() >= 200,
            "only {} predictions apply",
            certain.len()
        );
        assert!(certain.iter().all(|&real| real));
    }
}
