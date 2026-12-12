//! `LakeFeature`: lava lakes (the water variant is not ported).

use serde_json::Value;

use super::blocks::{Block, XFlags};
use super::geode::simple_block;
use super::random::FeatureRandom;
use super::region::{FeatureTerrain, MIN_Y, Region};

/// `LakeFeature.Configuration` for a lava lake.
#[derive(Debug, Clone)]
pub struct LakeConfig {
    fluid: Block,
    barrier: Block,
}

impl LakeConfig {
    /// `None` for lakes whose fluid is not lava.
    pub fn parse(config: &Value) -> Option<Self> {
        let fluid = simple_block(&config["fluid"])?;
        let barrier = simple_block(&config["barrier"])?;
        fluid
            .flags
            .has(XFlags::LAVA_FLUID)
            .then_some(Self { fluid, barrier })
    }

    pub fn place<T: FeatureTerrain>(
        &self,
        region: &mut Region<'_, T>,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        if origin[1] <= MIN_Y + 4 {
            return false;
        }
        let [ox, oy, oz] = [origin[0], origin[1] - 4, origin[2]];
        let mut shape = [false; 2048];
        let ellipsoids = random.next_int(4) + 4;
        for _ in 0..ellipsoids {
            let d = random.next_double() * 6.0 + 3.0;
            let e = random.next_double() * 4.0 + 2.0;
            let f = random.next_double() * 6.0 + 3.0;
            let g = random.next_double() * (16.0 - d - 2.0) + 1.0 + d / 2.0;
            let h = random.next_double() * (8.0 - e - 4.0) + 2.0 + e / 2.0;
            let k = random.next_double() * (16.0 - f - 2.0) + 1.0 + f / 2.0;
            for l in 1..15 {
                for m in 1..15 {
                    for n in 1..7 {
                        let o = (f64::from(l) - g) / (d / 2.0);
                        let p = (f64::from(n) - h) / (e / 2.0);
                        let q = (f64::from(m) - k) / (f / 2.0);
                        if o * o + p * p + q * q < 1.0 {
                            shape[((l * 16 + m) * 8 + n) as usize] = true;
                        }
                    }
                }
            }
        }

        let at = |s: i32, t: i32, u: i32| shape[((s * 16 + t) * 8 + u) as usize];
        let rim = |s: i32, t: i32, u: i32| {
            !at(s, t, u)
                && (s < 15 && at(s + 1, t, u)
                    || s > 0 && at(s - 1, t, u)
                    || t < 15 && at(s, t + 1, u)
                    || t > 0 && at(s, t - 1, u)
                    || u < 7 && at(s, t, u + 1)
                    || u > 0 && at(s, t, u - 1))
        };

        for s in 0..16 {
            for t in 0..16 {
                for u in 0..8 {
                    if !rim(s, t, u) {
                        continue;
                    }
                    let state = region.block(ox + s, oy + u, oz + t);
                    if u >= 4 && state.is_liquid() {
                        return false;
                    }
                    if u < 4
                        && !state.has(XFlags::SOLID)
                        && !(state.has(XFlags::LAVA_FLUID)
                            && state.has(XFlags::FLUID_SOURCE)
                            && state.has(XFlags::LAVA_SOURCE))
                    {
                        return false;
                    }
                }
            }
        }

        let air = Block::expect_named("minecraft:cave_air");
        for s in 0..16 {
            for t in 0..16 {
                for u in 0..8 {
                    if at(s, t, u) {
                        let (x, y, z) = (ox + s, oy + u, oz + t);
                        if !region.block(x, y, z).cannot_replace() {
                            region.set_block(x, y, z, if u >= 4 { air } else { self.fluid });
                        }
                    }
                }
            }
        }

        if !self.barrier.flags.is_air() {
            for t in 0..16 {
                for u in 0..16 {
                    for v in 0..8 {
                        let on_rim = !at(t, u, v)
                            && (t < 15 && at(t + 1, u, v)
                                || t > 0 && at(t - 1, u, v)
                                || u < 15 && at(t, u + 1, v)
                                || u > 0 && at(t, u - 1, v)
                                || v < 7 && at(t, u, v + 1)
                                || v > 0 && at(t, u, v - 1));
                        if on_rim && (v < 4 || random.next_int(2) != 0) {
                            let (x, y, z) = (ox + t, oy + v, oz + u);
                            let state = region.block(x, y, z);
                            if state.has(XFlags::SOLID)
                                && !state.has(XFlags::LAVA_POOL_STONE_CANNOT_REPLACE)
                            {
                                region.set_block(x, y, z, self.barrier);
                            }
                        }
                    }
                }
            }
        }
        true
    }
}
