//! The overworld noise stage and carvers: what a cell of a chunk holds once both have run.
//!
//! [`Carvers`] answers, for a world seed and a set of block positions, whether a cell is air,
//! water or lava before features and structures decorate the chunk, and why: the noise stage
//! (terrain density, structure beardifier, aquifer, ore veins, bedrock floor) or one of the
//! carvers. [`Carvers::classify`] takes a caller-supplied terrain model instead, and
//! [`Carvers::air_shell_cells`] is the stronghold-facing entry point.
//!
//! Checked against the game with `scripts/ground-truth/run_oracle.sh run --carve-detail
//! --carve-only --noise-detail --full-masks` and
//! `cargo run --release --example carver_compare`.

mod aquifer;
pub mod carve;
pub mod config;
mod terrain;

use std::collections::BTreeMap;

pub use aquifer::{ChunkAquifer, Substance, WorldFluids};
pub use carve::{ChunkClaims, Claim, claim_chunk};
pub use config::{BedrockFloor, CarverConfig};
pub use terrain::{Adaptation, Beardifier, ChunkNoise, NoiseBlock, TerrainPiece};

use crate::biome::data::DataError;
use crate::biome::random::PositionalFactory;
use crate::biome::random::XoroshiroRandom;
use crate::stronghold::ChunkPos;
use crate::stronghold_gen::{BoundingBox, Stronghold};

/// What the carvers do to one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellOutcome {
    /// No carve call visited the cell.
    NotCarved,
    /// A carve call visited the cell and left its block: not replaceable, or held by the aquifer.
    Unchanged,
    Air,
    Water,
    Lava,
}

impl CellOutcome {
    /// Whether the cell holds air once the carvers are done.
    pub fn is_air(self) -> bool {
        self == Self::Air
    }
}

/// The block a cell holds when the carvers start: after the noise and surface stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreCarver {
    Air,
    Water,
    Lava,
    Bedrock,
    Stone,
    /// An ore vein block.
    Vein(&'static str),
}

/// Why a cell is air.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AirCause {
    /// The noise stage left it empty.
    Noise,
    /// The named carver emptied it.
    Carver(&'static str),
}

/// What a cell holds once the noise stage and the carvers are done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellState {
    /// Stone, ore or bedrock: anything that is neither air nor fluid.
    Solid,
    Water,
    Lava,
    Air(AirCause),
}

/// A cell at each step: after the noise stage, when the carvers start, and when they are done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellReport {
    pub noise: NoiseBlock,
    pub pre: PreCarver,
    pub state: CellState,
}

/// A surface cell of a stronghold piece that is air before the piece decorates its chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AirCell {
    /// Index into [`Stronghold::pieces`].
    pub piece: usize,
    pub pos: [i32; 3],
    pub cause: AirCause,
}

/// The carvers of one world seed.
pub struct Carvers {
    config: &'static CarverConfig,
    world_seed: i64,
    fluids: WorldFluids,
    bedrock: PositionalFactory,
    deepslate: PositionalFactory,
}

impl Carvers {
    pub fn try_new(world_seed: i64) -> Result<Self, &'static DataError> {
        let config = CarverConfig::global()?;
        let fluids = WorldFluids::try_new(world_seed, config.sea_level)?;
        let root = XoroshiroRandom::new(world_seed).fork_positional();
        let bedrock = root
            .from_hash_of(&config.bedrock_floor.random_name)
            .fork_positional();
        let deepslate = root
            .from_hash_of(&config.deepslate_band.random_name)
            .fork_positional();
        Ok(Self {
            config,
            world_seed,
            fluids,
            bedrock,
            deepslate,
        })
    }

    /// Whether the surface rule turns this stone cell into deepslate.
    pub fn is_deepslate(&self, x: i32, y: i32, z: i32) -> bool {
        bedrock_at(&self.deepslate, &self.config.deepslate_band, x, y, z)
    }

    pub fn config(&self) -> &'static CarverConfig {
        self.config
    }

    /// Every cell of `chunk` the carvers visit, and which carve call visited it.
    pub fn claims(&self, chunk: ChunkPos) -> ChunkClaims {
        claim_chunk(self.config, self.world_seed, chunk)
    }

    /// Whether the bedrock floor rule makes this stone cell bedrock.
    pub fn is_bedrock(&self, x: i32, y: i32, z: i32) -> bool {
        bedrock_at(&self.bedrock, &self.config.bedrock_floor, x, y, z)
    }

    /// The default terrain model: every block is replaceable except the bedrock floor.
    pub fn stone_terrain(&self) -> impl Fn(i32, i32, i32) -> bool + use<> {
        let (factory, config) = (self.bedrock, self.config);
        move |x, y, z| !bedrock_at(&factory, &config.bedrock_floor, x, y, z)
    }

    /// The outcome of carving for each cell, given which blocks the carvers may replace.
    pub fn classify(
        &mut self,
        claims: &ChunkClaims,
        cells: &[[i32; 3]],
        replaceable: impl Fn(i32, i32, i32) -> bool,
    ) -> Vec<CellOutcome> {
        let config = self.config;
        let any_claimed = cells
            .iter()
            .any(|&[x, y, z]| claims.claim_at(x, y, z).is_some());
        let mut aquifer = any_claimed.then(|| ChunkAquifer::new(&mut self.fluids, claims.chunk()));
        let mut out = Vec::with_capacity(cells.len());
        for &[x, y, z] in cells {
            let Some(claim) = claims.claim_at(x, y, z) else {
                out.push(CellOutcome::NotCarved);
                continue;
            };
            if !replaceable(x, y, z) {
                out.push(CellOutcome::Unchanged);
                continue;
            }
            if y <= config.carvers[claim.carver].1.common().lava_level {
                out.push(CellOutcome::Lava);
                continue;
            }
            out.push(
                match aquifer.as_mut().map(|aquifer| aquifer.substance(x, y, z)) {
                    Some(Substance::Air) => CellOutcome::Air,
                    Some(Substance::Water) => CellOutcome::Water,
                    Some(Substance::Lava) => CellOutcome::Lava,
                    Some(Substance::Solid) | None => CellOutcome::Unchanged,
                },
            );
        }
        out
    }

    /// Each cell's block before the carvers and after them, for cells of `chunk`.
    ///
    /// `beardifier` is the terrain bend of the structures near the chunk.
    pub fn cell_blocks(
        &mut self,
        chunk: ChunkPos,
        cells: &[[i32; 3]],
        beardifier: &Beardifier,
    ) -> Vec<CellReport> {
        let claims = self.claims(chunk);
        let config = self.config;
        let bedrock = self.bedrock;
        let mut noise = ChunkNoise::new(&mut self.fluids, chunk, beardifier.clone());
        let mut out = Vec::with_capacity(cells.len());
        for &[x, y, z] in cells {
            let noise_block = noise.block(x, y, z);
            let pre = match noise_block {
                NoiseBlock::Air => PreCarver::Air,
                NoiseBlock::Water => PreCarver::Water,
                NoiseBlock::Lava => PreCarver::Lava,
                NoiseBlock::Stone if bedrock_at(&bedrock, &config.bedrock_floor, x, y, z) => {
                    PreCarver::Bedrock
                }
                NoiseBlock::Stone => PreCarver::Stone,
                NoiseBlock::Vein(name) => PreCarver::Vein(name),
            };
            let kept = match pre {
                PreCarver::Air => CellState::Air(AirCause::Noise),
                PreCarver::Water => CellState::Water,
                PreCarver::Lava => CellState::Lava,
                PreCarver::Bedrock | PreCarver::Stone | PreCarver::Vein(_) => CellState::Solid,
            };
            let state = match claims.claim_at(x, y, z) {
                Some(claim) if replaceable(config, pre) => {
                    let (name, carver) = &config.carvers[claim.carver];
                    let name: &'static str = name;
                    if y <= carver.common().lava_level {
                        CellState::Lava
                    } else {
                        match noise.aquifer().substance(x, y, z) {
                            Substance::Air => CellState::Air(AirCause::Carver(name)),
                            Substance::Water => CellState::Water,
                            Substance::Lava => CellState::Lava,
                            Substance::Solid => kept,
                        }
                    }
                }
                _ => kept,
            };
            out.push(CellReport {
                noise: noise_block,
                pre,
                state,
            });
        }
        out
    }

    /// The surface cells of the stronghold's pieces before the portal room, inside `chunk`, that
    /// are air once the noise stage and the carvers are done.
    ///
    /// `stronghold` must come from `generate_stronghold` (final heights, every piece): its pieces
    /// bury the terrain around them. `other_pieces` and `other_junctions` are the terrain-shaping
    /// pieces of any other structure near the chunk.
    pub fn air_shell_cells(
        &mut self,
        stronghold: &Stronghold,
        chunk: ChunkPos,
        other_pieces: &[TerrainPiece],
        other_junctions: &[[i32; 3]],
    ) -> Vec<AirCell> {
        let pieces: Vec<TerrainPiece> = stronghold
            .pieces
            .iter()
            .map(|piece| TerrainPiece {
                min: [piece.bb.min_x, piece.bb.min_y, piece.bb.min_z],
                max: [piece.bb.max_x, piece.bb.max_y, piece.bb.max_z],
                adaptation: Adaptation::Bury,
                ground_level_delta: 0,
            })
            .chain(other_pieces.iter().copied())
            .collect();
        let beardifier = Beardifier::new(chunk, &pieces, other_junctions);

        let mut cells = Vec::new();
        let mut owners = Vec::new();
        for (index, piece) in stronghold.pieces[..stronghold.portal_room]
            .iter()
            .enumerate()
        {
            for cell in shell_cells(&piece.bb, chunk, self.config) {
                cells.push(cell);
                owners.push(index);
            }
        }
        let blocks = self.cell_blocks(chunk, &cells, &beardifier);
        cells
            .into_iter()
            .zip(owners)
            .zip(blocks)
            .filter_map(|((pos, piece), report)| match report.state {
                CellState::Air(cause) => Some(AirCell { piece, pos, cause }),
                _ => None,
            })
            .collect()
    }

    /// The outcome for arbitrary cells under the default terrain model (stone, bedrock floor).
    pub fn outcomes(&mut self, cells: &[[i32; 3]]) -> Vec<CellOutcome> {
        let mut by_chunk: BTreeMap<(i32, i32), Vec<usize>> = BTreeMap::new();
        for (index, cell) in cells.iter().enumerate() {
            by_chunk
                .entry((cell[0] >> 4, cell[2] >> 4))
                .or_default()
                .push(index);
        }
        let mut out = vec![CellOutcome::NotCarved; cells.len()];
        for ((cx, cz), indices) in by_chunk {
            let claims = self.claims(ChunkPos::new(cx, cz));
            let chunk_cells: Vec<[i32; 3]> = indices.iter().map(|&index| cells[index]).collect();
            let terrain = self.stone_terrain();
            let outcomes = self.classify(&claims, &chunk_cells, terrain);
            for (index, outcome) in indices.into_iter().zip(outcomes) {
                out[index] = outcome;
            }
        }
        out
    }
}

/// Whether a carver may replace the block (`overworld_carver_replaceables`).
fn replaceable(config: &CarverConfig, block: PreCarver) -> bool {
    match block {
        PreCarver::Air | PreCarver::Lava | PreCarver::Bedrock => false,
        PreCarver::Water => config.replaceable.contains("water"),
        PreCarver::Stone => config.replaceable.contains("stone"),
        PreCarver::Vein(name) => config
            .replaceable
            .contains(name.trim_start_matches("minecraft:")),
    }
}

/// The cells on the surface of `bb` that lie inside the chunk column and the world's height.
pub fn shell_cells(bb: &BoundingBox, chunk: ChunkPos, config: &CarverConfig) -> Vec<[i32; 3]> {
    let (min_x, max_x) = (bb.min_x.max(chunk.x * 16), bb.max_x.min(chunk.x * 16 + 15));
    let (min_z, max_z) = (bb.min_z.max(chunk.z * 16), bb.max_z.min(chunk.z * 16 + 15));
    let (min_y, max_y) = (
        bb.min_y.max(config.min_gen_y),
        bb.max_y.min(config.min_gen_y + config.gen_depth - 1),
    );
    let mut cells = Vec::new();
    for y in min_y..=max_y {
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                let on_surface = x == bb.min_x
                    || x == bb.max_x
                    || y == bb.min_y
                    || y == bb.max_y
                    || z == bb.min_z
                    || z == bb.max_z;
                if on_surface {
                    cells.push([x, y, z]);
                }
            }
        }
    }
    cells
}

/// The bedrock floor's `VerticalGradientCondition`.
fn bedrock_at(factory: &PositionalFactory, floor: &BedrockFloor, x: i32, y: i32, z: i32) -> bool {
    if y <= floor.true_at_and_below {
        true
    } else if y >= floor.false_at_and_above {
        false
    } else {
        // Mth.map(y, trueAt, falseAt, 1.0, 0.0)
        let t = f64::from(y - floor.true_at_and_below)
            / f64::from(floor.false_at_and_above - floor.true_at_and_below);
        let chance = 1.0 + t * (0.0 - 1.0);
        f64::from(factory.at(x, y, z).next_float()) < chance
    }
}
