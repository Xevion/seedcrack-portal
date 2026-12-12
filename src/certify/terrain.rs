//! The carved terrain as the feature ports read it, computed from the noise stage and carvers.
//!
//! A cell's block comes from [`Carvers::cell_blocks`] plus the surface rule's deepslate gradient
//! (only the default stone block is replaced, so ore vein blocks stay). Chunks are filled whole
//! on first use because the aquifer and noise caches live per chunk.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::carver::{Beardifier, CarverConfig, Carvers, CellState, PreCarver, TerrainPiece};
use crate::features::blocks::VOID_AIR;
use crate::features::{Block, FeatureTerrain, XFlags};
use crate::stronghold::ChunkPos;
use crate::structures::BlockFlags;
use crate::structures::jigsaw::{JigsawStarts, TerrainInput};

const MIN_Y: i32 = -64;
const HEIGHT: usize = 384;

const AIR: u8 = 0;
const WATER: u8 = 1;
const LAVA: u8 = 2;
const STONE: u8 = 3;
const DEEPSLATE: u8 = 4;
const BEDROCK: u8 = 5;
const COPPER_ORE: u8 = 6;
const RAW_COPPER: u8 = 7;
const GRANITE: u8 = 8;
const IRON_ORE: u8 = 9;
const RAW_IRON: u8 = 10;
const TUFF: u8 = 11;

/// Flags the game reports for ore blocks (recorded decoration palettes).
const ORE: u64 = 4_294_975_472;
const GRANITE_FLAGS: u64 = 416_611_835_888;
const TUFF_FLAGS: u64 = 691_489_742_832;

fn palette() -> &'static [Block; 12] {
    use std::sync::OnceLock;
    static PALETTE: OnceLock<[Block; 12]> = OnceLock::new();
    PALETTE.get_or_init(|| {
        let named = Block::expect_named;
        let raw = |state, flags| Block {
            state,
            flags: XFlags(flags),
        };
        [
            named("minecraft:air"),
            named("minecraft:water[level=0]"),
            named("minecraft:lava[level=0]"),
            named("minecraft:stone"),
            named("minecraft:deepslate[axis=y]"),
            named("minecraft:bedrock"),
            raw("minecraft:copper_ore", ORE),
            raw("minecraft:raw_copper_block", ORE),
            raw("minecraft:granite", GRANITE_FLAGS),
            raw("minecraft:deepslate_iron_ore", ORE),
            raw("minecraft:raw_iron_block", ORE),
            raw("minecraft:tuff", TUFF_FLAGS),
        ]
    })
}

fn vein_code(name: &str) -> u8 {
    match name {
        "minecraft:copper_ore" => COPPER_ORE,
        "minecraft:raw_copper_block" => RAW_COPPER,
        "minecraft:granite" => GRANITE,
        "minecraft:deepslate_iron_ore" => IRON_ORE,
        "minecraft:raw_iron_block" => RAW_IRON,
        _ => TUFF,
    }
}

struct ChunkCells {
    cells: Vec<u8>,
    world_surface: Vec<i32>,
    ocean_floor: Vec<i32>,
}

impl ChunkCells {
    fn index(x: i32, y: i32, z: i32) -> usize {
        (((z & 15) * 16 + (x & 15)) as usize) * HEIGHT + (y - MIN_Y) as usize
    }
}

struct Inner<'c> {
    carvers: &'c mut Carvers,
    pieces: Vec<TerrainPiece>,
    foreign: Vec<&'c mut JigsawStarts>,
    chunks: HashMap<(i32, i32), ChunkCells>,
}

impl Inner<'_> {
    fn fill(&mut self, chunk: ChunkPos) -> ChunkCells {
        let mut input = TerrainInput::default();
        for starts in &mut self.foreign {
            input.extend(starts.terrain_input(chunk));
        }
        let mut pieces = self.pieces.clone();
        pieces.extend(input.pieces);
        let beardifier = Beardifier::new(chunk, &pieces, &input.junctions);
        let mut positions = Vec::with_capacity(256 * HEIGHT);
        for z in chunk.z * 16..chunk.z * 16 + 16 {
            for x in chunk.x * 16..chunk.x * 16 + 16 {
                for y in MIN_Y..MIN_Y + HEIGHT as i32 {
                    positions.push([x, y, z]);
                }
            }
        }
        let reports = self.carvers.cell_blocks(chunk, &positions, &beardifier);
        let table = palette();
        let cells: Vec<u8> = positions
            .iter()
            .zip(&reports)
            .map(|(&[x, y, z], report)| match report.state {
                CellState::Air(_) => AIR,
                CellState::Water => WATER,
                CellState::Lava => LAVA,
                CellState::Solid => match report.pre {
                    PreCarver::Bedrock => BEDROCK,
                    PreCarver::Vein(name) => vein_code(name),
                    _ if self.carvers.is_deepslate(x, y, z) => DEEPSLATE,
                    _ => STONE,
                },
            })
            .collect();
        let mut world_surface = vec![MIN_Y; 256];
        let mut ocean_floor = vec![MIN_Y; 256];
        for column in 0..256 {
            let base = column * HEIGHT;
            let slice = &cells[base..base + HEIGHT];
            if let Some(top) = slice.iter().rposition(|&code| code != AIR) {
                world_surface[column] = MIN_Y + top as i32 + 1;
            }
            let blocks_motion = |&code: &u8| {
                table[usize::from(code)]
                    .flags
                    .block_flags()
                    .has(BlockFlags::BLOCKS_MOTION)
            };
            if let Some(top) = slice.iter().rposition(blocks_motion) {
                ocean_floor[column] = MIN_Y + top as i32 + 1;
            }
        }
        ChunkCells {
            cells,
            world_surface,
            ocean_floor,
        }
    }

    fn chunk(&mut self, x: i32, z: i32) -> &ChunkCells {
        let key = (x >> 4, z >> 4);
        if !self.chunks.contains_key(&key) {
            let filled = self.fill(ChunkPos::new(key.0, key.1));
            self.chunks.insert(key, filled);
        }
        &self.chunks[&key]
    }
}

/// The carved terrain around one stronghold, filled lazily chunk by chunk.
pub struct ChainTerrain<'c> {
    inner: RefCell<Inner<'c>>,
}

impl<'c> ChainTerrain<'c> {
    /// `pieces` are the stronghold's own terrain-burying pieces; `foreign` are the other
    /// structures whose pieces bend the terrain (trial chambers, ancient cities).
    pub fn new(
        carvers: &'c mut Carvers,
        pieces: Vec<TerrainPiece>,
        foreign: Vec<&'c mut JigsawStarts>,
    ) -> Self {
        Self {
            inner: RefCell::new(Inner {
                carvers,
                pieces,
                foreign,
                chunks: HashMap::new(),
            }),
        }
    }

    /// The carver config the terrain was built with.
    pub fn config(&self) -> &'static CarverConfig {
        self.inner.borrow().carvers.config()
    }

    /// The block state at a cell, for diagnostics.
    pub fn state_at(&self, x: i32, y: i32, z: i32) -> &'static str {
        palette()[usize::from(self.code(x, y, z))].state
    }

    fn code(&self, x: i32, y: i32, z: i32) -> u8 {
        let mut inner = self.inner.borrow_mut();
        inner.chunk(x, z).cells[ChunkCells::index(x, y, z)]
    }

    fn height(&self, x: i32, z: i32, ocean: bool) -> i32 {
        let mut inner = self.inner.borrow_mut();
        let chunk = inner.chunk(x, z);
        let column = ((z & 15) * 16 + (x & 15)) as usize;
        if ocean {
            chunk.ocean_floor[column]
        } else {
            chunk.world_surface[column]
        }
    }
}

impl FeatureTerrain for ChainTerrain<'_> {
    fn block(&self, x: i32, y: i32, z: i32) -> XFlags {
        if !(MIN_Y..MIN_Y + HEIGHT as i32).contains(&y) {
            return XFlags(VOID_AIR);
        }
        palette()[usize::from(self.code(x, y, z))].flags
    }

    fn world_surface_wg(&self, x: i32, z: i32) -> i32 {
        self.height(x, z, false)
    }

    fn ocean_floor_wg(&self, x: i32, z: i32) -> i32 {
        self.height(x, z, true)
    }
}
