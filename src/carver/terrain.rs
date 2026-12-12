//! The noise stage: what `NoiseBasedChunkGenerator.doFill` leaves in a cell.
//!
//! A cell is air, water or lava when the aquifer says so for its terrain density (the router's
//! final density plus the structure beardifier), and otherwise stone, or an ore vein block.

use std::sync::OnceLock;

use super::aquifer::{ChunkAquifer, Substance, WorldFluids};
use crate::biome::density::{ChunkGrid, Interpolation};
use crate::stronghold::ChunkPos;

/// `TerrainAdjustment` of a structure that reshapes the terrain around its pieces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adaptation {
    Bury,
    BeardThin,
    BeardBox,
    Encapsulate,
}

/// A structure piece as `Beardifier.Rigid` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainPiece {
    pub min: [i32; 3],
    pub max: [i32; 3],
    pub adaptation: Adaptation,
    /// `PoolElementStructurePiece.getGroundLevelDelta`; 0 for every other piece.
    pub ground_level_delta: i32,
}

/// `Beardifier` for one chunk: the pieces and jigsaw junctions that bend its terrain.
#[derive(Debug, Clone, Default)]
pub struct Beardifier {
    pieces: Vec<TerrainPiece>,
    junctions: Vec<[i32; 3]>,
}

/// `Beardifier.BEARD_KERNEL_RADIUS`.
const KERNEL_RADIUS: i32 = 12;

impl Beardifier {
    /// `forStructuresInChunk`: keeps the pieces within 12 blocks of the chunk and the junctions
    /// whose source column lies within 12 of it (`[source x, source ground y, source z]`).
    pub fn new(chunk: ChunkPos, pieces: &[TerrainPiece], junctions: &[[i32; 3]]) -> Self {
        let (min_x, min_z) = (chunk.x * 16, chunk.z * 16);
        let pieces = pieces
            .iter()
            .filter(|piece| {
                piece.max[0] >= min_x - KERNEL_RADIUS
                    && piece.min[0] <= min_x + 15 + KERNEL_RADIUS
                    && piece.max[2] >= min_z - KERNEL_RADIUS
                    && piece.min[2] <= min_z + 15 + KERNEL_RADIUS
            })
            .copied()
            .collect();
        let junctions = junctions
            .iter()
            .filter(|&&[x, _, z]| {
                x > min_x - KERNEL_RADIUS
                    && z > min_z - KERNEL_RADIUS
                    && x < min_x + 15 + KERNEL_RADIUS
                    && z < min_z + 15 + KERNEL_RADIUS
            })
            .copied()
            .collect();
        Self { pieces, junctions }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty() && self.junctions.is_empty()
    }

    /// `Beardifier.compute` at a block.
    pub fn contribution(&self, x: i32, y: i32, z: i32) -> f64 {
        let mut total = 0.0;
        for piece in &self.pieces {
            let m = 0.max((piece.min[0] - x).max(x - piece.max[0]));
            let n = 0.max((piece.min[2] - z).max(z - piece.max[2]));
            let o = piece.min[1] + piece.ground_level_delta;
            let p = y - o;
            let q = match piece.adaptation {
                Adaptation::Bury | Adaptation::BeardThin => p,
                Adaptation::BeardBox => 0.max((o - y).max(y - piece.max[1])),
                Adaptation::Encapsulate => 0.max((piece.min[1] - y).max(y - piece.max[1])),
            };
            total += match piece.adaptation {
                Adaptation::Bury => {
                    bury_contribution(f64::from(m), f64::from(q) / 2.0, f64::from(n))
                }
                Adaptation::BeardThin | Adaptation::BeardBox => {
                    beard_contribution(m, q, n, p) * 0.8
                }
                Adaptation::Encapsulate => {
                    bury_contribution(f64::from(m) / 2.0, f64::from(q) / 2.0, f64::from(n) / 2.0)
                        * 0.8
                }
            };
        }
        for &[source_x, source_ground_y, source_z] in &self.junctions {
            let r = x - source_x;
            let l = y - source_ground_y;
            let m = z - source_z;
            total += beard_contribution(r, l, m, l) * 0.4;
        }
        total
    }
}

/// `Mth.clampedMap(length, 0, 6, 1, 0)`.
fn bury_contribution(d: f64, e: f64, f: f64) -> f64 {
    let g = (d * d + e * e + f * f).sqrt();
    let t = (g - 0.0) / (6.0 - 0.0);
    if t < 0.0 {
        1.0
    } else if t > 1.0 {
        0.0
    } else {
        1.0 + t * (0.0 - 1.0)
    }
}

fn kernel() -> &'static [f32] {
    static KERNEL: OnceLock<Vec<f32>> = OnceLock::new();
    KERNEL.get_or_init(|| {
        let mut table = vec![0.0_f32; 24 * 24 * 24];
        for i in 0..24_i32 {
            for j in 0..24_i32 {
                for k in 0..24_i32 {
                    let (x, y, z) = (
                        f64::from(j - 12),
                        f64::from(k - 12) + 0.5,
                        f64::from(i - 12),
                    );
                    let squared = x * x + y * y + z * z;
                    table[(i * 24 * 24 + j * 24 + k) as usize] =
                        std::f64::consts::E.powf(-squared / 16.0) as f32;
                }
            }
        }
        table
    })
}

/// `Mth.fastInvSqrt`.
fn fast_inv_sqrt(value: f64) -> f64 {
    let half = 0.5 * value;
    let bits = (6_910_469_410_427_058_090_i64 - ((value.to_bits() as i64) >> 1)) as u64;
    let guess = f64::from_bits(bits);
    guess * (1.5 - half * guess * guess)
}

/// `Beardifier.getBeardContribution`.
fn beard_contribution(i: i32, j: i32, k: i32, l: i32) -> f64 {
    let (m, n, o) = (i + 12, j + 12, k + 12);
    if (0..24).contains(&m) && (0..24).contains(&n) && (0..24).contains(&o) {
        let d = f64::from(l) + 0.5;
        let e = f64::from(i) * f64::from(i) + d * d + f64::from(k) * f64::from(k);
        let f = -d * fast_inv_sqrt(e / 2.0) / 2.0;
        f * f64::from(kernel()[(o * 24 * 24 + m * 24 + n) as usize])
    } else {
        0.0
    }
}

/// What the noise stage leaves in a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseBlock {
    Air,
    Water,
    Lava,
    Stone,
    /// An ore vein's ore, raw block or filler.
    Vein(&'static str),
}

/// `Mth.clampedMap` on doubles.
fn clamped_map(value: f64, from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> f64 {
    let t = (value - from_min) / (from_max - from_min);
    if t < 0.0 {
        to_min
    } else if t > 1.0 {
        to_max
    } else {
        to_min + t * (to_max - to_min)
    }
}

/// `OreVeinifier.VeinType`.
struct VeinType {
    ore: &'static str,
    raw_ore_block: &'static str,
    filler: &'static str,
    min_y: i32,
    max_y: i32,
}

const COPPER: VeinType = VeinType {
    ore: "minecraft:copper_ore",
    raw_ore_block: "minecraft:raw_copper_block",
    filler: "minecraft:granite",
    min_y: 0,
    max_y: 50,
};
const IRON: VeinType = VeinType {
    ore: "minecraft:deepslate_iron_ore",
    raw_ore_block: "minecraft:raw_iron_block",
    filler: "minecraft:tuff",
    min_y: -60,
    max_y: -8,
};

/// One chunk's noise stage: the terrain density, its aquifer and its ore veins.
pub struct ChunkNoise<'w> {
    aquifer: ChunkAquifer<'w>,
    grid: ChunkGrid,
    beardifier: Beardifier,
}

impl<'w> ChunkNoise<'w> {
    pub fn new(world: &'w mut WorldFluids, chunk: ChunkPos, beardifier: Beardifier) -> Self {
        Self {
            aquifer: ChunkAquifer::new(world, chunk),
            grid: ChunkGrid::new(chunk.x, chunk.z),
            beardifier,
        }
    }

    /// The chunk's aquifer, which the carvers share.
    pub fn aquifer(&mut self) -> &mut ChunkAquifer<'w> {
        &mut self.aquifer
    }

    /// The terrain density the aquifer is asked about: final density plus the beardifier.
    pub fn density(&mut self, x: i32, y: i32, z: i32) -> f64 {
        let root = self.aquifer.world.graph.roots.final_density;
        let terrain =
            self.aquifer
                .world
                .chunk_density(root, &self.grid, Interpolation::Cell, [x, y, z]);
        terrain + self.beardifier.contribution(x, y, z)
    }

    /// The block `doFill` places at a cell of this chunk.
    pub fn block(&mut self, x: i32, y: i32, z: i32) -> NoiseBlock {
        let density = self.density(x, y, z);
        match self.aquifer.substance_with_density(x, y, z, density) {
            Substance::Air => NoiseBlock::Air,
            Substance::Water => NoiseBlock::Water,
            Substance::Lava => NoiseBlock::Lava,
            Substance::Solid => self
                .vein(x, y, z)
                .map_or(NoiseBlock::Stone, NoiseBlock::Vein),
        }
    }

    /// `OreVeinifier`: the vein block at a solid cell, if any.
    fn vein(&mut self, x: i32, y: i32, z: i32) -> Option<&'static str> {
        let roots = &self.aquifer.world.graph.roots;
        let (toggle_root, ridged_root, gap_root) =
            (roots.vein_toggle, roots.vein_ridged, roots.vein_gap);
        let at = |root: usize, aquifer: &mut ChunkAquifer<'w>, grid: &ChunkGrid| {
            aquifer
                .world
                .chunk_density(root, grid, Interpolation::Stepwise, [x, y, z])
        };
        let toggle = at(toggle_root, &mut self.aquifer, &self.grid);
        let vein = if toggle > 0.0 { &COPPER } else { &IRON };
        let e = toggle.abs();
        let j = vein.max_y - y;
        let k = y - vein.min_y;
        if k < 0 || j < 0 {
            return None;
        }
        let f = clamped_map(f64::from(j.min(k)), 0.0, 20.0, -0.2, 0.0);
        if e + f < f64::from(0.4_f32) {
            return None;
        }
        let mut random = self.aquifer.world.ore_random.at(x, y, z);
        if random.next_float() > 0.7_f32 {
            return None;
        }
        if at(ridged_root, &mut self.aquifer, &self.grid) >= 0.0 {
            return None;
        }
        let g = clamped_map(
            e,
            f64::from(0.4_f32),
            f64::from(0.6_f32),
            f64::from(0.1_f32),
            f64::from(0.3_f32),
        );
        if f64::from(random.next_float()) < g
            && at(gap_root, &mut self.aquifer, &self.grid) > f64::from(-0.3_f32)
        {
            Some(if random.next_float() < 0.02_f32 {
                vein.raw_ore_block
            } else {
                vein.ore
            })
        } else {
            Some(vein.filler)
        }
    }
}

#[cfg(test)]
mod tests {
    use assert2::check;

    use super::*;

    /// `Beardifier.compute` of one piece (box 100,10,200 to 110,20,215, ground delta 3), as raw bits.
    #[test]
    fn piece_contributions_match_the_game() {
        let expected: [(&str, i32, i32, i32, i64); 40] = [
            ("BURY", 105, 15, 205, 4605681218924227243),
            ("BURY", 100, 8, 200, 4603429419110541994),
            ("BURY", 95, 12, 210, 4595023073241232812),
            ("BURY", 115, 22, 205, 0),
            ("BURY", 105, 40, 205, 0),
            ("BURY", 99, 4, 216, 4596872234702199120),
            ("BURY", 110, 10, 215, 4604930618986332160),
            ("BURY", 102, 30, 190, 0),
            ("BURY", 120, 19, 215, 0),
            ("BURY", 105, 5, 205, 4599676419421066582),
            ("BEARD_THIN", 105, 15, 205, -4622808387305677619),
            ("BEARD_THIN", 100, 8, 200, 4594906740272857712),
            ("BEARD_THIN", 95, 12, 210, 4577847108599165345),
            ("BEARD_THIN", 115, 22, 205, -4667868206196261039),
            ("BEARD_THIN", 105, 40, 205, 0),
            ("BEARD_THIN", 99, 4, 216, 4572850923723874244),
            ("BEARD_THIN", 110, 10, 215, 4600563649549098189),
            ("BEARD_THIN", 102, 30, 190, 0),
            ("BEARD_THIN", 120, 19, 215, -4681984715124585694),
            ("BEARD_THIN", 105, 5, 205, 4580497953493825623),
            ("BEARD_BOX", 105, 15, 205, -4620182895368051706),
            ("BEARD_BOX", 100, 8, 200, 4590807851634671896),
            ("BEARD_BOX", 95, 12, 210, 4577060603065318019),
            ("BEARD_BOX", 115, 22, 205, -4633594926316570596),
            ("BEARD_BOX", 105, 40, 205, 0),
            ("BEARD_BOX", 99, 4, 216, 4565695374860721418),
            ("BEARD_BOX", 110, 10, 215, 4598408438061689706),
            ("BEARD_BOX", 102, 30, 190, -4706211807134701881),
            ("BEARD_BOX", 120, 19, 215, -4664829619845545617),
            ("BEARD_BOX", 105, 5, 205, 4573773245379364872),
            ("ENCAPSULATE", 105, 15, 205, 4605380978949069210),
            ("ENCAPSULATE", 100, 8, 200, 4604180019048437078),
            ("ENCAPSULATE", 95, 12, 210, 4602078339222330845),
            ("ENCAPSULATE", 115, 22, 205, 4601615771733827597),
            ("ENCAPSULATE", 105, 40, 205, 0),
            ("ENCAPSULATE", 99, 4, 216, 4600679924697030562),
            ("ENCAPSULATE", 110, 10, 215, 4605380978949069210),
            ("ENCAPSULATE", 102, 30, 190, 0),
            ("ENCAPSULATE", 120, 19, 215, 4593971859893063952),
            ("ENCAPSULATE", 105, 5, 205, 4602078339222330845),
        ];
        for (kind, x, y, z, bits) in expected {
            let adaptation = match kind {
                "BURY" => Adaptation::Bury,
                "BEARD_THIN" => Adaptation::BeardThin,
                "BEARD_BOX" => Adaptation::BeardBox,
                _ => Adaptation::Encapsulate,
            };
            let piece = TerrainPiece {
                min: [100, 10, 200],
                max: [110, 20, 215],
                adaptation,
                ground_level_delta: 3,
            };
            let beard = Beardifier::new(ChunkPos::new(6, 12), &[piece], &[]);
            check!(
                beard.contribution(x, y, z).to_bits() as i64 == bits,
                "{kind} {x} {y} {z}"
            );
        }
    }

    /// A jigsaw junction at (104, 12, 207), as raw bits.
    #[test]
    fn junction_contributions_match_the_game() {
        let expected: [(i32, i32, i32, i64); 10] = [
            (105, 15, 205, -4632868783953449072),
            (100, 8, 200, 4561438374908421855),
            (95, 12, 210, -4680458033096255920),
            (115, 22, 205, -4722763420659444432),
            (105, 40, 205, 0),
            (99, 4, 216, 4529367448131803959),
            (110, 10, 215, 4544819497328421207),
            (102, 30, 190, 0),
            (120, 19, 215, 0),
            (105, 5, 205, 4579187684972321527),
        ];
        let beard = Beardifier::new(ChunkPos::new(6, 12), &[], &[[104, 12, 207]]);
        for (x, y, z, bits) in expected {
            check!(
                beard.contribution(x, y, z).to_bits() as i64 == bits,
                "{x} {y} {z}"
            );
        }
    }
}
