//! `NoiseBasedChunkGenerator.applyCarvers` with `CaveWorldCarver` and `CanyonWorldCarver`.
//!
//! The port records which carve call claimed each cell of a chunk (the `CarvingMask` bit) and
//! leaves block states to the caller: a claim is made before the game looks at the block.

use std::sync::OnceLock;

use super::config::{CanyonConfig, Carver, CarverConfig, CaveConfig};
use crate::rng::LegacyRandom;
use crate::stronghold::ChunkPos;

/// `LevelGenerator` range of source chunks that can carve into a chunk.
const SOURCE_RADIUS: i32 = 8;
/// `WorldCarver.getRange() * 2 - 1` in blocks for caves.
const CAVE_REACH: i32 = 7 << 4;
/// Blocks below the world top that ellipsoids never reach (`isUpgrading() ? 0 : 7`).
const TOP_MARGIN: i32 = 7;

const TWO_PI: f32 = (std::f64::consts::PI * 2.0) as f32;
const HALF_PI: f32 = (std::f64::consts::PI / 2.0) as f32;
const PI_F: f32 = std::f64::consts::PI as f32;

/// `Mth.SIN`, built from `(float) Math.sin(i / 10430.378350470453)`.
fn sin_table() -> &'static [f32] {
    static TABLE: OnceLock<Box<[f32]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..65536)
            .map(|index| (f64::from(index) / 10430.378350470453).sin() as f32)
            .collect()
    })
}

/// `Mth.sin`.
#[inline]
pub(crate) fn sin(angle: f64) -> f32 {
    sin_table()[((angle * 10430.378350470453) as i64 & 65535) as usize]
}

/// `Mth.cos`.
#[inline]
pub(crate) fn cos(angle: f64) -> f32 {
    sin_table()[((angle * 10430.378350470453 + 16384.0) as i64 & 65535) as usize]
}

/// A 32-bit FNV-1a hash over the bit patterns of `Mth.SIN`, to compare against the game's table.
pub fn sin_table_checksum() -> u32 {
    sin_table().iter().fold(0x811c9dc5_u32, |hash, value| {
        value
            .to_bits()
            .to_le_bytes()
            .iter()
            .fold(hash, |hash, byte| {
                (hash ^ u32::from(*byte)).wrapping_mul(0x01000193)
            })
    })
}

/// `Mth.floor(double)`.
#[inline]
fn floor(value: f64) -> i32 {
    let truncated = value as i32;
    if value < f64::from(truncated) {
        truncated - 1
    } else {
        truncated
    }
}

/// The carve call that claimed a cell: a carver's index in the biome list and its source chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Claim {
    pub carver: usize,
    pub source: ChunkPos,
}

/// The `CarvingMask` of one chunk after every source chunk carved, remembering who claimed what.
#[derive(Debug, Clone)]
pub struct ChunkClaims {
    chunk: ChunkPos,
    min_y: i32,
    height: i32,
    /// Per cell, `1 + index into claimers`, or 0 when no carve call visited it.
    cells: Vec<u32>,
    claimers: Vec<Claim>,
}

impl ChunkClaims {
    pub fn chunk(&self) -> ChunkPos {
        self.chunk
    }

    fn index(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        let offset = y - self.min_y;
        if offset < 0 || offset >= self.height {
            return None;
        }
        Some(((x & 15) | ((z & 15) << 4) | (offset << 8)) as usize)
    }

    /// The carve call that claimed block (x, y, z) of this chunk, if any.
    pub fn claim_at(&self, x: i32, y: i32, z: i32) -> Option<Claim> {
        let index = self.index(x, y, z)?;
        match self.cells[index] {
            0 => None,
            slot => Some(self.claimers[slot as usize - 1]),
        }
    }

    /// The mask as `java.util.BitSet.toLongArray` returns it: bit `x | z << 4 | (y - min_y) << 8`.
    pub fn mask_words(&self) -> Vec<u64> {
        let mut words = vec![0_u64; self.cells.len().div_ceil(64)];
        for (index, slot) in self.cells.iter().enumerate() {
            if *slot != 0 {
                words[index / 64] |= 1 << (index % 64);
            }
        }
        while words.last() == Some(&0) {
            words.pop();
        }
        words
    }

    /// How many cells some carve call claimed.
    pub fn claimed_cells(&self) -> usize {
        self.cells.iter().filter(|slot| **slot != 0).count()
    }
}

/// `WorldgenRandom.setLargeFeatureSeed` as a fresh legacy random.
fn large_feature_random(seed: i64, chunk_x: i32, chunk_z: i32) -> LegacyRandom {
    let mut random = LegacyRandom::new(seed);
    let m = random.next_long();
    let n = random.next_long();
    LegacyRandom::new(
        (i64::from(chunk_x).wrapping_mul(m) ^ i64::from(chunk_z).wrapping_mul(n)) ^ seed,
    )
}

/// Runs every source chunk's carvers against `chunk` and returns the cells they visited.
pub fn claim_chunk(config: &CarverConfig, world_seed: i64, chunk: ChunkPos) -> ChunkClaims {
    let mut run = Run {
        config,
        target: chunk,
        claims: ChunkClaims {
            chunk,
            min_y: config.min_gen_y,
            height: config.gen_depth,
            cells: vec![0; 256 * config.gen_depth as usize],
            claimers: Vec::new(),
        },
        source: chunk,
        carver: 0,
        slot: 0,
    };
    for dx in -SOURCE_RADIUS..=SOURCE_RADIUS {
        for dz in -SOURCE_RADIUS..=SOURCE_RADIUS {
            let source = ChunkPos::new(chunk.x + dx, chunk.z + dz);
            for (index, (_, carver)) in config.carvers.iter().enumerate() {
                let mut random =
                    large_feature_random(world_seed.wrapping_add(index as i64), source.x, source.z);
                if random.next_float() > carver.common().probability {
                    continue;
                }
                run.source = source;
                run.carver = index;
                run.slot = 0;
                match carver {
                    Carver::Cave(cave) => run.carve_cave(cave, &mut random),
                    Carver::Canyon(canyon) => run.carve_canyon(canyon, &mut random),
                }
            }
        }
    }
    run.claims
}

/// Which cells a carved ellipsoid skips.
#[derive(Clone, Copy)]
enum Skip<'a> {
    /// A cave's floor cut and ellipsoid test.
    Cave { floor: f64 },
    /// A canyon's per-height width factors.
    Canyon { factors: &'a [f32], min_gen_y: i32 },
}

impl Skip<'_> {
    #[inline]
    fn should_skip(&self, d: f64, e: f64, f: f64, y: i32) -> bool {
        match *self {
            Self::Cave { floor } => e <= floor || d * d + e * e + f * f >= 1.0,
            Self::Canyon { factors, min_gen_y } => {
                let j = y - min_gen_y;
                (d * d + f * f) * f64::from(factors[(j - 1) as usize]) + e * e / 6.0 >= 1.0
            }
        }
    }
}

struct Run<'a> {
    config: &'a CarverConfig,
    target: ChunkPos,
    claims: ChunkClaims,
    source: ChunkPos,
    carver: usize,
    /// 1 + index of this carve call in `claims.claimers`, 0 until it claims a cell.
    slot: u32,
}

impl Run<'_> {
    /// `CaveWorldCarver.carve`.
    fn carve_cave(&mut self, config: &CaveConfig, random: &mut LegacyRandom) {
        let common = &config.common;
        let caves = {
            let a = random.next_int_bounded(15);
            let b = random.next_int_bounded(a + 1);
            random.next_int_bounded(b + 1)
        };
        for _ in 0..caves {
            let d = f64::from(self.source.x * 16 + random.next_int_bounded(16));
            let e = f64::from(common.y.sample(random));
            let f = f64::from(self.source.z * 16 + random.next_int_bounded(16));
            let g = f64::from(config.horizontal_radius_multiplier.sample(random));
            let h = f64::from(config.vertical_radius_multiplier.sample(random));
            let floor = f64::from(config.floor_level.sample(random));
            let skip = Skip::Cave { floor };
            let mut tunnels = 1;
            if random.next_int_bounded(4) == 0 {
                let y_scale = f64::from(common.y_scale.sample(random));
                let size = 1.0_f32 + random.next_float() * 6.0_f32;
                self.create_room(d, e, f, size, y_scale, skip);
                tunnels += random.next_int_bounded(4);
            }
            for _ in 0..tunnels {
                let yaw = random.next_float() * TWO_PI;
                let pitch = (random.next_float() - 0.5_f32) / 4.0_f32;
                let thickness = cave_thickness(random);
                let length = CAVE_REACH - random.next_int_bounded(CAVE_REACH / 4);
                let seed = random.next_long();
                self.create_tunnel(
                    seed, d, e, f, g, h, thickness, yaw, pitch, 0, length, 1.0, skip,
                );
            }
        }
    }

    /// `CaveWorldCarver.createRoom`.
    fn create_room(&mut self, d: f64, e: f64, f: f64, size: f32, y_scale: f64, skip: Skip<'_>) {
        let radius = 1.5 + f64::from(sin(f64::from(HALF_PI)) * size);
        let vertical = radius * y_scale;
        self.carve_ellipsoid(d + 1.0, e, f, radius, vertical, skip);
    }

    /// `CaveWorldCarver.createTunnel`.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the game's parameter list"
    )]
    fn create_tunnel(
        &mut self,
        seed: i64,
        mut d: f64,
        mut e: f64,
        mut f: f64,
        g: f64,
        h: f64,
        i: f32,
        mut j: f32,
        mut k: f32,
        m: i32,
        n: i32,
        o: f64,
        skip: Skip<'_>,
    ) {
        let mut random = LegacyRandom::new(seed);
        let p = random.next_int_bounded(n / 2) + n / 4;
        let wide_turns = random.next_int_bounded(6) == 0;
        let mut q = 0.0_f32;
        let mut r = 0.0_f32;
        for s in m..n {
            let t = 1.5 + f64::from(sin(f64::from(PI_F * s as f32 / n as f32)) * i);
            let u = t * o;
            let v = cos(f64::from(k));
            d += f64::from(cos(f64::from(j)) * v);
            e += f64::from(sin(f64::from(k)));
            f += f64::from(sin(f64::from(j)) * v);
            k *= if wide_turns { 0.92_f32 } else { 0.7_f32 };
            k += r * 0.1_f32;
            j += q * 0.1_f32;
            r *= 0.9_f32;
            q *= 0.75_f32;
            r += {
                let a = random.next_float();
                let b = random.next_float();
                let c = random.next_float();
                (a - b) * c * 2.0_f32
            };
            q += {
                let a = random.next_float();
                let b = random.next_float();
                let c = random.next_float();
                (a - b) * c * 4.0_f32
            };
            if s == p && i > 1.0_f32 {
                let first_seed = random.next_long();
                let first_thickness = random.next_float() * 0.5_f32 + 0.5_f32;
                self.create_tunnel(
                    first_seed,
                    d,
                    e,
                    f,
                    g,
                    h,
                    first_thickness,
                    j - HALF_PI,
                    k / 3.0_f32,
                    s,
                    n,
                    1.0,
                    skip,
                );
                let second_seed = random.next_long();
                let second_thickness = random.next_float() * 0.5_f32 + 0.5_f32;
                self.create_tunnel(
                    second_seed,
                    d,
                    e,
                    f,
                    g,
                    h,
                    second_thickness,
                    j + HALF_PI,
                    k / 3.0_f32,
                    s,
                    n,
                    1.0,
                    skip,
                );
                return;
            }
            if random.next_int_bounded(4) != 0 {
                if !self.can_reach(d, f, s, n, i) {
                    return;
                }
                self.carve_ellipsoid(d, e, f, t * g, u * h, skip);
            }
        }
    }

    /// `CanyonWorldCarver.carve`.
    fn carve_canyon(&mut self, config: &CanyonConfig, random: &mut LegacyRandom) {
        let common = &config.common;
        let reach = (4 * 2 - 1) * 16;
        let d = f64::from(self.source.x * 16 + random.next_int_bounded(16));
        let y = common.y.sample(random);
        let e = f64::from(self.source.z * 16 + random.next_int_bounded(16));
        let yaw = random.next_float() * TWO_PI;
        let pitch = config.vertical_rotation.sample(random);
        let y_scale = f64::from(common.y_scale.sample(random));
        let thickness = config.thickness.sample(random);
        let length = (reach as f32 * config.distance_factor.sample(random)) as i32;
        let seed = random.next_long();
        self.do_carve_canyon(
            config,
            seed,
            d,
            f64::from(y),
            e,
            thickness,
            yaw,
            pitch,
            0,
            length,
            y_scale,
        );
    }

    /// `CanyonWorldCarver.doCarve`.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the game's parameter list"
    )]
    fn do_carve_canyon(
        &mut self,
        config: &CanyonConfig,
        seed: i64,
        mut d: f64,
        mut e: f64,
        mut f: f64,
        g: f32,
        mut h: f32,
        mut i: f32,
        j: i32,
        k: i32,
        m: f64,
    ) {
        let mut random = LegacyRandom::new(seed);
        let factors = self.canyon_width_factors(config, &mut random);
        let mut n = 0.0_f32;
        let mut o = 0.0_f32;
        for p in j..k {
            let mut q = 1.5 + f64::from(sin(f64::from(p as f32 * PI_F / k as f32)) * g);
            let mut r = q * m;
            q *= f64::from(config.horizontal_radius_factor.sample(&mut random));
            r = update_vertical_radius(config, &mut random, r, k as f32, p as f32);
            let s = cos(f64::from(i));
            let t = sin(f64::from(i));
            d += f64::from(cos(f64::from(h)) * s);
            e += f64::from(t);
            f += f64::from(sin(f64::from(h)) * s);
            i *= 0.7_f32;
            i += o * 0.05_f32;
            h += n * 0.05_f32;
            o *= 0.8_f32;
            n *= 0.5_f32;
            o += {
                let a = random.next_float();
                let b = random.next_float();
                let c = random.next_float();
                (a - b) * c * 2.0_f32
            };
            n += {
                let a = random.next_float();
                let b = random.next_float();
                let c = random.next_float();
                (a - b) * c * 4.0_f32
            };
            if random.next_int_bounded(4) != 0 {
                if !self.can_reach(d, f, p, k, g) {
                    return;
                }
                let skip = Skip::Canyon {
                    factors: &factors,
                    min_gen_y: self.config.min_gen_y,
                };
                self.carve_ellipsoid(d, e, f, q, r, skip);
            }
        }
    }

    /// `CanyonWorldCarver.initWidthFactors`.
    fn canyon_width_factors(&self, config: &CanyonConfig, random: &mut LegacyRandom) -> Vec<f32> {
        let mut factors = Vec::with_capacity(self.config.gen_depth as usize);
        let mut f = 1.0_f32;
        for j in 0..self.config.gen_depth {
            if j == 0 || random.next_int_bounded(config.width_smoothness) == 0 {
                let a = random.next_float();
                let b = random.next_float();
                f = 1.0_f32 + a * b;
            }
            factors.push(f * f);
        }
        factors
    }

    /// `WorldCarver.canReach`.
    fn can_reach(&self, d: f64, e: f64, i: i32, j: i32, f: f32) -> bool {
        let g = f64::from(self.target.x * 16 + 8);
        let h = f64::from(self.target.z * 16 + 8);
        let k = d - g;
        let l = e - h;
        let m = f64::from(j - i);
        let n = f64::from(f + 2.0_f32 + 16.0_f32);
        k * k + l * l - m * m <= n * n
    }

    /// `WorldCarver.carveEllipsoid`: claims every cell of the ellipsoid no skip rule rejects.
    fn carve_ellipsoid(&mut self, d: f64, e: f64, f: f64, g: f64, h: f64, skip: Skip<'_>) {
        let min_gen_y = self.config.min_gen_y;
        let gen_depth = self.config.gen_depth;
        let mid_x = f64::from(self.target.x * 16 + 8);
        let mid_z = f64::from(self.target.z * 16 + 8);
        let reach = 16.0 + g * 2.0;
        if (d - mid_x).abs() > reach || (f - mid_z).abs() > reach {
            return;
        }
        let min_x = self.target.x * 16;
        let min_z = self.target.z * 16;
        let n = (floor(d - g) - min_x - 1).max(0);
        let o = (floor(d + g) - min_x).min(15);
        let p = (floor(e - h) - 1).max(min_gen_y + 1);
        let r = (floor(e + h) + 1).min(min_gen_y + gen_depth - 1 - TOP_MARGIN);
        let s = (floor(f - g) - min_z - 1).max(0);
        let t = (floor(f + g) - min_z).min(15);
        for u in n..=o {
            let w = (f64::from(min_x + u) + 0.5 - d) / g;
            for x in s..=t {
                let z = (f64::from(min_z + x) + 0.5 - f) / g;
                if w * w + z * z >= 1.0 {
                    continue;
                }
                for y in ((p + 1)..=r).rev() {
                    let ab = (f64::from(y) - 0.5 - e) / h;
                    if skip.should_skip(w, ab, z, y) {
                        continue;
                    }
                    let index = (u | (x << 4) | ((y - min_gen_y) << 8)) as usize;
                    if self.claims.cells[index] != 0 {
                        continue;
                    }
                    if self.slot == 0 {
                        self.claims.claimers.push(Claim {
                            carver: self.carver,
                            source: self.source,
                        });
                        self.slot = self.claims.claimers.len() as u32;
                    }
                    self.claims.cells[index] = self.slot;
                }
            }
        }
    }
}

/// `CaveWorldCarver.getThickness`.
fn cave_thickness(random: &mut LegacyRandom) -> f32 {
    let a = random.next_float();
    let b = random.next_float();
    let mut f = a * 2.0_f32 + b;
    if random.next_int_bounded(10) == 0 {
        let c = random.next_float();
        let d = random.next_float();
        f *= c * d * 3.0_f32 + 1.0_f32;
    }
    f
}

/// `CanyonWorldCarver.updateVerticalRadius`.
fn update_vertical_radius(
    config: &CanyonConfig,
    random: &mut LegacyRandom,
    d: f64,
    f: f32,
    g: f32,
) -> f64 {
    let h = 1.0_f32 - (0.5_f32 - g / f).abs() * 2.0_f32;
    let i = config.vertical_radius_default_factor + config.vertical_radius_center_factor * h;
    // Mth.randomBetween(random, 0.75F, 1.0F)
    let between = random.next_float() * (1.0_f32 - 0.75_f32) + 0.75_f32;
    f64::from(i) * d * f64::from(between)
}

#[cfg(test)]
mod tests {
    use assert2::check;

    use super::*;

    /// The checksum of the game's own `Mth.SIN`, so the table built here is the same table.
    #[test]
    fn sin_table_is_the_games() {
        check!(sin_table_checksum() == 3853815334);
    }

    /// `sin` and `cos` bit patterns the game's `Mth` returns for arguments in and out of range.
    #[test]
    fn sin_and_cos_index_the_table_like_the_game() {
        let cases: [(f64, i32, i32); 6] = [
            (0.0, 0, 1065353216),
            (1.2345, 1064413252, 1051261042),
            (-2.5, -1088865733, -1085467599),
            (3.3, -1105100309, -1082340424),
            (100.5, -1124227936, 1065345172),
            (-77.7, -1086416239, -1087707662),
        ];
        for (angle, sin_bits, cos_bits) in cases {
            check!(sin(angle).to_bits() as i32 == sin_bits, "sin {angle}");
            check!(cos(angle).to_bits() as i32 == cos_bits, "cos {angle}");
        }
    }

    /// `setLargeFeatureSeed(seed + carverIndex, x, z)` and the draws that follow, from the game:
    /// [seed, carver index, chunk x, chunk z, nextFloat bits, nextInt(16), nextLong].
    #[test]
    fn carver_streams_are_seeded_like_the_game() {
        let cases: [[i64; 7]; 12] = [
            [0, 0, 0, 0, 1060839604, 13, 4437113781045784766],
            [0, 1, 0, 0, 1060838101, 1, 7564655870752979346],
            [0, 2, 0, 0, 1060842610, 4, -1817970389778669801],
            [
                -4009611042014201934,
                0,
                123,
                -456,
                1038991704,
                10,
                -3211771333234919467,
            ],
            [
                -4009611042014201934,
                1,
                123,
                -456,
                1059415656,
                10,
                -3125166486009446389,
            ],
            [
                -4009611042014201934,
                2,
                123,
                -456,
                1061065220,
                14,
                6232343889204065172,
            ],
            [1234567890123, 0, -8, 8, 1024688048, 12, 1796445248020224866],
            [
                1234567890123,
                1,
                -8,
                8,
                1034800600,
                11,
                -5482716584489799109,
            ],
            [1234567890123, 2, -8, 8, 1044855004, 10, 3997788460189442540],
            [
                i64::MIN + 7,
                0,
                100000,
                -99999,
                1057795924,
                11,
                6410883082176746830,
            ],
            [
                i64::MIN + 7,
                1,
                100000,
                -99999,
                1040023032,
                7,
                5305305266067179302,
            ],
            [
                i64::MIN + 7,
                2,
                100000,
                -99999,
                1063111855,
                9,
                -6952649650149603046,
            ],
        ];
        for [seed, index, x, z, float_bits, int16, long] in cases {
            let mut random = large_feature_random(seed.wrapping_add(index), x as i32, z as i32);
            check!(
                i64::from(random.next_float().to_bits()) == float_bits,
                "{seed}+{index}"
            );
            check!(
                i64::from(random.next_int_bounded(16)) == int16,
                "{seed}+{index}"
            );
            check!(random.next_long() == long, "{seed}+{index}");
        }
    }
}
