//! `Aquifer.NoiseBasedAquifer.computeSubstance`.
//!
//! A carver asks the aquifer of the chunk it carves what fills a cell it just emptied (density
//! argument 0): nothing (the aquifer's barrier keeps it solid), air, water or lava. The noise
//! stage asks the same question with the cell's terrain density.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::biome::data::{DataError, WorldgenData};
use crate::biome::density::{ChunkGrid, Graph, Interpolation, Scratch};
use crate::biome::noise::{BlendedNoise, NormalNoise};
use crate::biome::random::{PositionalFactory, XoroshiroRandom};
use crate::stronghold::ChunkPos;

/// What fills a carved cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Substance {
    /// `computeSubstance` returned null: the cell keeps its block.
    Solid,
    Air,
    Water,
    Lava,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fluid {
    Air,
    Water,
    Lava,
}

/// `Aquifer.FluidStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FluidStatus {
    level: i32,
    fluid: Fluid,
}

impl FluidStatus {
    #[inline]
    fn at(self, y: i32) -> Fluid {
        if y < self.level {
            self.fluid
        } else {
            Fluid::Air
        }
    }
}

/// `DimensionType.WAY_BELOW_MIN_Y`.
const WAY_BELOW_MIN_Y: i32 = -2032 << 4;
/// Height of the lava below which `createFluidPicker` fills (`-54`).
const LAVA_LEVEL: i32 = -54;

/// `Aquifer.NoiseBasedAquifer.SURFACE_SAMPLING_OFFSETS_IN_CHUNKS`.
const SURFACE_SAMPLING_OFFSETS: [[i32; 2]; 13] = [
    [0, 0],
    [-2, -1],
    [-1, -1],
    [0, -1],
    [1, -1],
    [-3, 0],
    [-2, 0],
    [-1, 0],
    [1, 0],
    [-2, 1],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// Router entries the aquifer and the noise stage read, beyond the climate roots.
pub(super) struct Roots {
    preliminary_surface_level: usize,
    barrier: usize,
    fluid_level_floodedness: usize,
    fluid_level_spread: usize,
    lava: usize,
    pub(super) final_density: usize,
    pub(super) vein_toggle: usize,
    pub(super) vein_ridged: usize,
    pub(super) vein_gap: usize,
}

pub(super) struct AquiferGraph {
    graph: Graph,
    pub(super) roots: Roots,
}

impl AquiferGraph {
    fn global() -> Result<&'static Self, &'static DataError> {
        static GRAPH: OnceLock<Result<AquiferGraph, &'static DataError>> = OnceLock::new();
        GRAPH
            .get_or_init(|| {
                let data = WorldgenData::global()?;
                let (graph, extra) = Graph::build_with(
                    data,
                    &[
                        "preliminary_surface_level",
                        "barrier",
                        "fluid_level_floodedness",
                        "fluid_level_spread",
                        "lava",
                        "final_density",
                        "vein_toggle",
                        "vein_ridged",
                        "vein_gap",
                    ],
                )
                .map_err(|why| &*Box::leak(Box::new(why)))?;
                Ok(Self {
                    graph,
                    roots: Roots {
                        preliminary_surface_level: extra[0],
                        barrier: extra[1],
                        fluid_level_floodedness: extra[2],
                        fluid_level_spread: extra[3],
                        lava: extra[4],
                        final_density: extra[5],
                        vein_toggle: extra[6],
                        vein_ridged: extra[7],
                        vein_gap: extra[8],
                    },
                })
            })
            .as_ref()
            .map_err(|why| *why)
    }
}

/// The noise state of one world seed that its chunks' aquifers share.
pub struct WorldFluids {
    pub(super) graph: &'static AquiferGraph,
    noises: Vec<NormalNoise>,
    blended: Option<BlendedNoise>,
    scratch: Scratch,
    aquifer_random: PositionalFactory,
    pub(super) ore_random: PositionalFactory,
    sea_level: i32,
    surface_levels: HashMap<(i32, i32), i32>,
}

impl WorldFluids {
    pub fn try_new(world_seed: i64, sea_level: i32) -> Result<Self, &'static DataError> {
        let data = WorldgenData::global()?;
        let graph = AquiferGraph::global()?;
        let root = XoroshiroRandom::new(world_seed).fork_positional();
        let noises = graph
            .graph
            .noise_names
            .iter()
            .map(|name| {
                #[expect(clippy::expect_used, reason = "graph invariant")]
                let parameters = data
                    .noise(name)
                    .expect("the graph only names noises the data holds");
                let mut random = root.from_hash_of(&format!("minecraft:{name}"));
                NormalNoise::create(&mut random, parameters)
            })
            .collect();
        let aquifer_random = root.from_hash_of("minecraft:aquifer").fork_positional();
        let ore_random = root.from_hash_of("minecraft:ore").fork_positional();
        let blended =
            graph
                .graph
                .blended_noise
                .map(|[xz_scale, y_scale, xz_factor, y_factor, smear]| {
                    BlendedNoise::create(
                        &mut root.from_hash_of("minecraft:terrain"),
                        xz_scale,
                        y_scale,
                        xz_factor,
                        y_factor,
                        smear,
                    )
                });
        Ok(Self {
            graph,
            noises,
            blended,
            scratch: graph.graph.scratch(),
            aquifer_random,
            ore_random,
            sea_level,
            surface_levels: HashMap::new(),
        })
    }

    fn compute(&mut self, root: usize, position: [i32; 3]) -> f64 {
        self.scratch.next_point();
        self.graph
            .graph
            .compute(root, &self.noises, &mut self.scratch, position)
    }

    /// A router entry as one chunk's `NoiseChunk` evaluates it at a block.
    pub(super) fn chunk_density(
        &mut self,
        root: usize,
        grid: &ChunkGrid,
        how: Interpolation,
        position: [i32; 3],
    ) -> f64 {
        self.scratch.next_point();
        self.graph.graph.compute_in_chunk(
            root,
            &self.noises,
            self.blended.as_ref(),
            grid,
            how,
            &mut self.scratch,
            position,
        )
    }

    /// `NoiseChunk.preliminarySurfaceLevel`, which snaps to the quart column first.
    fn preliminary_surface_level(&mut self, x: i32, z: i32) -> i32 {
        let key = ((x >> 2) << 2, (z >> 2) << 2);
        if let Some(&cached) = self.surface_levels.get(&key) {
            return cached;
        }
        let root = self.graph.roots.preliminary_surface_level;
        let level = floor(self.compute(root, [key.0, 0, key.1]));
        self.surface_levels.insert(key, level);
        level
    }

    /// The router's erosion and depth, as the chunk's flat caches answer them: snapped to quart
    /// columns inside the chunk's cache range, evaluated at the exact block outside it.
    fn erosion_and_depth(&mut self, chunk: ChunkPos, x: i32, y: i32, z: i32) -> (f64, f64) {
        let first_quart_x = (chunk.x * 16) >> 2;
        let first_quart_z = (chunk.z * 16) >> 2;
        let inside = (0..5).contains(&((x >> 2) - first_quart_x))
            && (0..5).contains(&((z >> 2) - first_quart_z));
        let (px, pz) = if inside {
            ((x >> 2) << 2, (z >> 2) << 2)
        } else {
            (x, z)
        };
        let roots = self.graph.graph.roots;
        let erosion = self.compute(roots.erosion, [px, 0, pz]);
        let depth = self.compute(roots.depth, [px, y, pz]);
        (erosion, depth)
    }

    /// `OverworldBiomeBuilder.isDeepDarkRegion`.
    fn is_deep_dark(&mut self, chunk: ChunkPos, x: i32, y: i32, z: i32) -> bool {
        let (erosion, depth) = self.erosion_and_depth(chunk, x, y, z);
        erosion < f64::from(-0.225_f32) && depth > f64::from(0.9_f32)
    }

    /// `createFluidPicker`.
    fn global_fluid(&self, y: i32) -> FluidStatus {
        if y < LAVA_LEVEL.min(self.sea_level) {
            FluidStatus {
                level: LAVA_LEVEL,
                fluid: Fluid::Lava,
            }
        } else {
            FluidStatus {
                level: self.sea_level,
                fluid: Fluid::Water,
            }
        }
    }
}

/// `Mth.floor(double)`.
fn floor(value: f64) -> i32 {
    let truncated = value as i32;
    if value < f64::from(truncated) {
        truncated - 1
    } else {
        truncated
    }
}

fn grid_y(y: i32) -> i32 {
    y.div_euclid(12)
}

fn similarity(i: i32, j: i32) -> f64 {
    1.0 - f64::from(j - i) / 25.0
}

/// One chunk's aquifer.
pub struct ChunkAquifer<'w> {
    pub(super) world: &'w mut WorldFluids,
    chunk: ChunkPos,
    locations: HashMap<[i32; 3], [i32; 3]>,
    statuses: HashMap<[i32; 3], FluidStatus>,
    skip_sampling_above_y: i32,
}

impl<'w> ChunkAquifer<'w> {
    pub fn new(world: &'w mut WorldFluids, chunk: ChunkPos) -> Self {
        let (min_x, min_z) = (chunk.x * 16, chunk.z * 16);
        let min_grid_x = (min_x - 5) >> 4;
        let max_grid_x = ((min_x + 15 - 5) >> 4) + 1;
        let min_grid_z = (min_z - 5) >> 4;
        let max_grid_z = ((min_z + 15 - 5) >> 4) + 1;
        let (from_x, from_z) = (min_grid_x << 4, min_grid_z << 4);
        let (to_x, to_z) = ((max_grid_x << 4) + 9, (max_grid_z << 4) + 9);
        let mut highest = i32::MIN;
        let mut z = from_z;
        while z <= to_z {
            let mut x = from_x;
            while x <= to_x {
                highest = highest.max(world.preliminary_surface_level(x, z));
                x += 4;
            }
            z += 4;
        }
        let surface = highest + 8;
        let q = grid_y(surface + 12) + 1;
        Self {
            world,
            chunk,
            locations: HashMap::new(),
            statuses: HashMap::new(),
            skip_sampling_above_y: q * 12 + 11 - 1,
        }
    }

    /// `computeSubstance(ctx, 0.0)` at a block of this chunk.
    pub fn substance(&mut self, x: i32, y: i32, z: i32) -> Substance {
        self.substance_with_density(x, y, z, 0.0)
    }

    /// `computeSubstance(ctx, density)` at a block of this chunk.
    pub fn substance_with_density(&mut self, x: i32, y: i32, z: i32, density: f64) -> Substance {
        if density > 0.0 {
            return Substance::Solid;
        }
        let global = self.world.global_fluid(y);
        if y > self.skip_sampling_above_y {
            return to_substance(global.at(y));
        }
        if global.at(y) == Fluid::Lava {
            return Substance::Lava;
        }
        let (l, m, n) = ((x - 5) >> 4, grid_y(y + 1), (z - 5) >> 4);
        let mut distances = [i32::MAX; 4];
        let mut keys = [[0; 3]; 4];
        for w in 0..=1 {
            for dy in -1..=1 {
                for dz in 0..=1 {
                    let key = [l + w, m + dy, n + dz];
                    let center = self.location(key);
                    let (ax, ay, az) = (center[0] - x, center[1] - y, center[2] - z);
                    let distance = ax * ax + ay * ay + az * az;
                    if distances[0] >= distance {
                        distances.copy_within(0..3, 1);
                        keys.copy_within(0..3, 1);
                        distances[0] = distance;
                        keys[0] = key;
                    } else if distances[1] >= distance {
                        distances.copy_within(1..3, 2);
                        keys.copy_within(1..3, 2);
                        distances[1] = distance;
                        keys[1] = key;
                    } else if distances[2] >= distance {
                        distances[3] = distances[2];
                        keys[3] = keys[2];
                        distances[2] = distance;
                        keys[2] = key;
                    } else if distances[3] >= distance {
                        distances[3] = distance;
                        keys[3] = key;
                    }
                }
            }
        }
        let [o, p, q, _] = distances;
        let status2 = self.status(keys[0]);
        let e = similarity(o, p);
        let fluid = status2.at(y);
        let outcome = to_substance(fluid);
        if e <= 0.0 {
            return outcome;
        }
        if fluid == Fluid::Water && self.world.global_fluid(y - 1).at(y - 1) == Fluid::Lava {
            return outcome;
        }
        let mut barrier: Option<f64> = None;
        let status4 = self.status(keys[1]);
        let f = e * self.pressure([x, y, z], &mut barrier, status2, status4);
        if density + f > 0.0 {
            return Substance::Solid;
        }
        let status5 = self.status(keys[2]);
        let g = similarity(o, q);
        if g > 0.0 {
            let h = e * g * self.pressure([x, y, z], &mut barrier, status2, status5);
            if density + h > 0.0 {
                return Substance::Solid;
            }
        }
        let h = similarity(p, q);
        if h > 0.0 {
            let pressure = e * h * self.pressure([x, y, z], &mut barrier, status4, status5);
            if density + pressure > 0.0 {
                return Substance::Solid;
            }
        }
        outcome
    }

    /// `calculatePressure`.
    fn pressure(
        &mut self,
        at: [i32; 3],
        barrier: &mut Option<f64>,
        first: FluidStatus,
        second: FluidStatus,
    ) -> f64 {
        let y = at[1];
        let (a, b) = (first.at(y), second.at(y));
        if (a == Fluid::Lava && b == Fluid::Water) || (a == Fluid::Water && b == Fluid::Lava) {
            return 2.0;
        }
        let j = (first.level - second.level).abs();
        if j == 0 {
            return 0.0;
        }
        let d = 0.5 * f64::from(first.level + second.level);
        let e = f64::from(y) + 0.5 - d;
        let f = f64::from(j) / 2.0;
        let o = f - e.abs();
        let q = if e > 0.0 {
            let p = 0.0 + o;
            if p > 0.0 { p / 1.5 } else { p / 2.5 }
        } else {
            let p = 3.0 + o;
            if p > 0.0 { p / 3.0 } else { p / 10.0 }
        };
        let r = if (-2.0..=2.0).contains(&q) {
            *barrier.get_or_insert_with(|| {
                let root = self.world.graph.roots.barrier;
                self.world.compute(root, at)
            })
        } else {
            0.0
        };
        2.0 * (r + q)
    }

    /// The jittered centre of aquifer grid cell `key`.
    fn location(&mut self, key: [i32; 3]) -> [i32; 3] {
        if let Some(&center) = self.locations.get(&key) {
            return center;
        }
        let mut random = self.world.aquifer_random.at(key[0], key[1], key[2]);
        let x = (key[0] << 4) + random.next_int_bounded(10);
        let y = key[1] * 12 + random.next_int_bounded(9);
        let z = (key[2] << 4) + random.next_int_bounded(10);
        self.locations.insert(key, [x, y, z]);
        [x, y, z]
    }

    fn status(&mut self, key: [i32; 3]) -> FluidStatus {
        if let Some(&status) = self.statuses.get(&key) {
            return status;
        }
        let [x, y, z] = self.location(key);
        let status = self.compute_fluid(x, y, z);
        self.statuses.insert(key, status);
        status
    }

    /// `NoiseBasedAquifer.computeFluid`: the fluid around an aquifer centre.
    fn compute_fluid(&mut self, i: i32, j: i32, k: i32) -> FluidStatus {
        let global = self.world.global_fluid(j);
        let mut lowest = i32::MAX;
        let (m, n) = (j + 12, j - 12);
        let mut surface_fluid = false;
        for [dx, dz] in SURFACE_SAMPLING_OFFSETS {
            let o = i + (dx << 4);
            let p = k + (dz << 4);
            let q = self.world.preliminary_surface_level(o, p);
            let r = q + 8;
            let center = dx == 0 && dz == 0;
            if center && n > r {
                return global;
            }
            let above = m > r;
            if above || center {
                let status = self.world.global_fluid(r);
                if status.at(r) != Fluid::Air {
                    if center {
                        surface_fluid = true;
                    }
                    if above {
                        return status;
                    }
                }
            }
            lowest = lowest.min(q);
        }
        let level = self.surface_level(i, j, k, global, lowest, surface_fluid);
        FluidStatus {
            level,
            fluid: self.fluid_type(i, j, k, global, level),
        }
    }

    /// `computeSurfaceLevel`.
    fn surface_level(
        &mut self,
        i: i32,
        j: i32,
        k: i32,
        global: FluidStatus,
        lowest: i32,
        surface_fluid: bool,
    ) -> i32 {
        let (d, e);
        if self.world.is_deep_dark(self.chunk, i, j, k) {
            d = -1.0;
            e = -1.0;
        } else {
            let m = lowest + 8 - j;
            let f = if surface_fluid {
                clamped_map(f64::from(m), 0.0, 64.0, 1.0, 0.0)
            } else {
                0.0
            };
            let root = self.world.graph.roots.fluid_level_floodedness;
            let g = self.world.compute(root, [i, j, k]).clamp(-1.0, 1.0);
            let h = map(f, 1.0, 0.0, -0.3, 0.8);
            let o = map(f, 1.0, 0.0, -0.8, 0.4);
            d = g - o;
            e = g - h;
        }
        if e > 0.0 {
            global.level
        } else if d > 0.0 {
            self.randomized_fluid_surface_level(i, j, k, lowest)
        } else {
            WAY_BELOW_MIN_Y
        }
    }

    /// `computeRandomizedFluidSurfaceLevel`.
    fn randomized_fluid_surface_level(&mut self, i: i32, j: i32, k: i32, lowest: i32) -> i32 {
        let o = i.div_euclid(16);
        let p = j.div_euclid(40);
        let q = k.div_euclid(16);
        let r = p * 40 + 20;
        let root = self.world.graph.roots.fluid_level_spread;
        let d = self.world.compute(root, [o, p, q]) * 10.0;
        // Mth.quantize(d, 3)
        let quantized = floor(d / 3.0) * 3;
        lowest.min(r + quantized)
    }

    /// `computeFluidType`.
    fn fluid_type(&mut self, i: i32, j: i32, k: i32, global: FluidStatus, level: i32) -> Fluid {
        if level <= -10 && level != WAY_BELOW_MIN_Y && global.fluid != Fluid::Lava {
            let root = self.world.graph.roots.lava;
            let d = self
                .world
                .compute(root, [i.div_euclid(64), j.div_euclid(40), k.div_euclid(64)]);
            if d.abs() > 0.3 {
                return Fluid::Lava;
            }
        }
        global.fluid
    }
}

fn to_substance(fluid: Fluid) -> Substance {
    match fluid {
        Fluid::Air => Substance::Air,
        Fluid::Water => Substance::Water,
        Fluid::Lava => Substance::Lava,
    }
}

/// `Mth.clampedMap`.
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

/// `Mth.map`.
fn map(value: f64, from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> f64 {
    let t = (value - from_min) / (from_max - from_min);
    to_min + t * (to_max - to_min)
}
