//! Trial chambers: where they start, what pieces they have, and which cells of a chunk they
//! rewrite when the chunk is decorated (`JigsawStructure`, `StructureTemplate.placeInWorld`).
//!
//! Placement and layout live in [`super::jigsaw`] and depend on the world seed alone. A trial
//! chamber is an `underground_structures` structure, so it decorates a chunk after the
//! mineshafts (its feature index is higher) and before the strongholds, and every piece is
//! clipped to the chunk being decorated.
//!
//! The only terrain a piece reads is the existing block under a cell, for the
//! `protected_blocks` processor of its pool elements: a block in `features_cannot_replace`
//! (bedrock, spawners, chests, vaults, ...) stays. That comes from the caller's [`Terrain`],
//! which must hold the chunk as it is right before the chambers place, so mineshaft writes
//! included. The written blocks are known by name; only air, fluids and the protected bit are
//! reported as [`BlockFlags`].
//!
//! Checked against the game with `scripts/ground-truth/run_oracle.sh run --jigsaw-out ...` and
//! `cargo run --release --example trial_compare`.

use std::collections::HashMap;
use std::sync::Arc;

use snafu::Snafu;

use super::jigsaw::{
    Element, ElementKind, JigsawData, JigsawStart, JigsawStarts, Kind, PlacedPiece, Processor,
    TerrainInput, position_seed,
};
use super::{BlockFlags, BoundingBox, Terrain};
use crate::biome::DataError;
use crate::biome::data::strip_namespace;
use crate::rng::LegacyRandom;
use crate::stronghold::ChunkPos;

const WORLD_MIN_Y: i32 = -64;
const WORLD_MAX_Y: i32 = 319;

#[derive(Debug, Snafu)]
#[snafu(module, context(suffix(false)), visibility(pub(crate)))]
pub enum DecorateError {
    /// A piece of this chunk uses something whose effect on the blocks is not ported.
    #[snafu(display("trial chamber piece {template} uses the unported {what}"))]
    Unsupported { template: String, what: String },
}

/// The block names of a chunk's trial chamber writes.
#[derive(Clone)]
pub struct ChunkWrites {
    data: &'static JigsawData,
    cells: HashMap<[i32; 3], Arc<str>>,
    /// The start chunks with a piece in the chunk, in placement order.
    pub starts: Vec<ChunkPos>,
}

impl ChunkWrites {
    /// The block a chamber left at `pos`, as `namespace:name`, if it wrote one.
    pub fn get(&self, pos: [i32; 3]) -> Option<&str> {
        self.cells.get(&pos).map(|name| &**name)
    }

    /// The flags of a written block that are known from its name.
    pub fn flags(&self, pos: [i32; 3]) -> Option<BlockFlags> {
        self.get(pos).map(|name| block_flags(self.data, name))
    }

    /// Whether `pos` holds air once the chambers are done.
    pub fn is_air<T: Terrain>(&self, terrain: &T, pos: [i32; 3]) -> bool {
        self.flags(pos).map_or_else(
            || terrain.block(pos[0], pos[1], pos[2]).is_air(),
            BlockFlags::is_air,
        )
    }

    /// Every written cell.
    pub fn cells(&self) -> impl Iterator<Item = ([i32; 3], &str)> + '_ {
        self.cells.iter().map(|(&pos, name)| (pos, &**name))
    }
}

/// The flags of a block known from its name alone.
fn block_flags(data: &JigsawData, name: &str) -> BlockFlags {
    let short = strip_namespace(name);
    let mut flags = match short {
        "air" | "cave_air" | "void_air" => BlockFlags::AIR,
        "water" => BlockFlags::LIQUID,
        "lava" => BlockFlags::LIQUID | BlockFlags::LAVA,
        _ => BlockFlags::NONE,
    };
    if data.protected_blocks.contains(short) {
        flags = flags | BlockFlags::FEATURES_CANNOT_REPLACE;
    }
    flags
}

/// The trial chambers of one world seed.
pub struct TrialChambers {
    starts: JigsawStarts,
}

impl TrialChambers {
    pub fn try_new(world_seed: i64) -> Result<Self, &'static DataError> {
        Ok(Self {
            starts: JigsawStarts::try_new(world_seed, Kind::TrialChambers)?,
        })
    }

    /// The structure's `(step, feature index)`, which orders it among the other structures a
    /// chunk's decoration places.
    pub fn order(&self) -> (i32, i32) {
        let def = self.starts.def();
        (def.step, def.feature_index)
    }

    /// The trial chamber that starts in `chunk`, if any.
    pub fn start_at(&mut self, chunk: ChunkPos) -> Option<Arc<JigsawStart>> {
        self.starts.start_at(chunk)
    }

    /// The starts that reference `chunk`, in the order the game iterates them.
    pub fn referencing(&mut self, chunk: ChunkPos) -> Vec<Arc<JigsawStart>> {
        self.starts.referencing(chunk)
    }

    /// The pieces and junctions that bend `chunk`'s terrain, for `Carvers::air_shell_cells`.
    pub fn terrain_input(&mut self, chunk: ChunkPos) -> TerrainInput {
        self.starts.terrain_input(chunk)
    }

    /// Places every trial chamber piece that intersects `chunk` over `terrain` and returns what
    /// they write.
    pub fn decorate<T: Terrain>(
        &mut self,
        chunk: ChunkPos,
        terrain: &T,
    ) -> Result<ChunkWrites, DecorateError> {
        let area = BoundingBox::new(
            chunk.x * 16,
            WORLD_MIN_Y + 1,
            chunk.z * 16,
            chunk.x * 16 + 15,
            WORLD_MAX_Y,
            chunk.z * 16 + 15,
        );
        let mut writes = ChunkWrites {
            data: self.starts.data(),
            cells: HashMap::new(),
            starts: Vec::new(),
        };
        for start in self.starts.referencing(chunk) {
            if !start
                .pieces
                .iter()
                .any(|piece| piece.bounds.intersects(&area))
            {
                continue;
            }
            writes.starts.push(start.chunk);
            for piece in &start.pieces {
                if piece.bounds.intersects(&area) {
                    place_piece(piece, &area, terrain, &mut writes)?;
                }
            }
        }
        Ok(writes)
    }
}

/// `PoolElementStructurePiece.postProcess`.
fn place_piece<T: Terrain>(
    piece: &PlacedPiece,
    area: &BoundingBox,
    terrain: &T,
    writes: &mut ChunkWrites,
) -> Result<(), DecorateError> {
    place_element(&piece.element, piece, area, terrain, writes)
}

fn place_element<T: Terrain>(
    element: &Element,
    piece: &PlacedPiece,
    area: &BoundingBox,
    terrain: &T,
    writes: &mut ChunkWrites,
) -> Result<(), DecorateError> {
    match &element.kind {
        ElementKind::Empty => Ok(()),
        ElementKind::List(items) => items
            .iter()
            .try_for_each(|item| place_element(item, piece, area, terrain, writes)),
        ElementKind::Feature => Err(DecorateError::Unsupported {
            template: element.template_name(),
            what: "feature pool element".to_owned(),
        }),
        ElementKind::Single {
            location,
            template,
            processors,
        } => {
            for processor in processors.iter() {
                let what = match processor {
                    Processor::Unsupported(what) => what.as_str(),
                    Processor::Protected { tag } if tag != "features_cannot_replace" => tag,
                    _ => continue,
                };
                return Err(DecorateError::Unsupported {
                    template: location.clone(),
                    what: format!("{what} processor"),
                });
            }
            for block in &template.blocks {
                let [x, y, z] = piece.rotation.transform(block.pos);
                let pos = [
                    x + piece.position[0],
                    y + piece.position[1],
                    z + piece.position[2],
                ];
                if !area.contains(pos[0], pos[1], pos[2]) {
                    continue;
                }
                let palette_name = &template.palette[usize::from(block.state)];
                // BlockIgnoreProcessor.STRUCTURE_BLOCK
                if &**palette_name == "minecraft:structure_block" {
                    continue;
                }
                // JigsawReplacementProcessor
                let mut name: Arc<str> = match &block.final_state {
                    Some(state) => {
                        let bare = state.split_once('[').map_or(&**state, |(bare, _)| bare);
                        if strip_namespace(bare) == "structure_void" {
                            continue;
                        }
                        if bare.contains(':') {
                            Arc::from(bare)
                        } else {
                            Arc::from(format!("minecraft:{bare}"))
                        }
                    }
                    None => palette_name.clone(),
                };
                let mut kept = true;
                for processor in processors.iter() {
                    match processor {
                        Processor::Rule(rules) => {
                            let mut rng = LegacyRandom::new(position_seed(pos[0], pos[1], pos[2]));
                            for rule in rules {
                                let matched = rule.input.as_ref().is_none_or(|input| {
                                    strip_namespace(&name) == input
                                        && rule.probability.is_none_or(|probability| {
                                            rng.next_float() < probability
                                        })
                                });
                                if matched {
                                    name = rule.output.clone();
                                    break;
                                }
                            }
                        }
                        Processor::Protected { .. } => {
                            let existing = writes
                                .flags(pos)
                                .unwrap_or_else(|| terrain.block(pos[0], pos[1], pos[2]));
                            if existing.has(BlockFlags::FEATURES_CANNOT_REPLACE) {
                                kept = false;
                                break;
                            }
                        }
                        Processor::Unsupported(_) => {}
                    }
                }
                if kept {
                    writes.cells.insert(pos, name);
                }
            }
            Ok(())
        }
    }
}
