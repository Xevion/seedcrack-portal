//! The structures that decorate a chunk before the stronghold, computed from their own ports.
//!
//! Mineshafts and trial chambers write through the region like features do. Ancient cities have
//! no block-level port, so a chunk one of them reaches is reported and its pieces are given to the
//! order analysis as writes of unknown value.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use crate::features::blocks::XFlags;
use crate::features::{Block, FeatureTerrain, Region, StructureHook};
use crate::stronghold::ChunkPos;
use crate::structures::jigsaw::JigsawStarts;
use crate::structures::mineshaft::{Mineshafts, Placed};
use crate::structures::trial_chambers::TrialChambers;
use crate::structures::{BlockFlags, Terrain};

/// What the hook did, for callers that report how much of a chunk's structures were modelled.
#[derive(Debug, Default)]
pub struct HookReport {
    /// Chunks (any decorated) where a mineshaft wrote cells.
    pub mineshaft_chunks: Vec<ChunkPos>,
    /// Chunks where a trial chamber wrote cells.
    pub trial_chunks: Vec<ChunkPos>,
    /// Chunks where a trial chamber piece uses something the port does not place.
    pub trial_unsupported: Vec<ChunkPos>,
    /// Chunks an ancient city reaches, whose writes are not modelled.
    pub city_chunks: Vec<ChunkPos>,
    /// Block names written with flags that are partly assumed.
    pub assumed_flags: BTreeSet<String>,
}

fn interned(name: &str) -> &'static str {
    static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&known) = names.get(name) {
        return known;
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(name.to_owned(), leaked);
    leaked
}

/// A `structures::Terrain` over what the region holds right now.
struct View<'r, 't, T: FeatureTerrain>(&'r Region<'t, T>);

impl<T: FeatureTerrain> Terrain for View<'_, '_, T> {
    fn block(&self, x: i32, y: i32, z: i32) -> BlockFlags {
        self.0.block(x, y, z).block_flags()
    }

    fn ocean_floor(&self, x: i32, z: i32) -> i32 {
        self.0.ocean_floor_wg(x, z)
    }
}

/// `isSolid` of the blocks a mineshaft writes: planks, logs, fences, spawners and chains.
fn placed_block(placed: Placed) -> Block {
    match placed {
        Placed::CaveAir => Block::expect_named("minecraft:cave_air"),
        other => {
            let solid = !matches!(placed, Placed::Rail | Placed::Cobweb | Placed::WallTorch);
            let mut flags = u64::from(other.flags().0);
            if solid {
                flags |= XFlags::SOLID.0;
            }
            if other == Placed::Spawner {
                flags |= XFlags::SPAWNER.0;
            }
            Block {
                state: other.name(),
                flags: XFlags(flags),
            }
        }
    }
}

/// A trial chamber block known by name; only air, fluids and the protected bit are exact.
fn trial_block(name: &str, known: BlockFlags, assumed: &mut BTreeSet<String>) -> Block {
    match name {
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" => Block::expect_named(name),
        "minecraft:water" => Block::expect_named("minecraft:water[level=0]"),
        "minecraft:lava" => Block::expect_named("minecraft:lava[level=0]"),
        _ => {
            assumed.insert(name.to_owned());
            let mut flags = u64::from(known.0) | XFlags::SOLID.0;
            if name == "minecraft:chest" {
                flags |= XFlags::CHEST.0;
            }
            Block {
                state: interned(name),
                flags: XFlags(flags),
            }
        }
    }
}

/// Mineshafts, trial chambers and ancient cities of one world seed as a [`StructureHook`].
pub struct ChainStructures<'s> {
    center: ChunkPos,
    mineshafts: &'s mut Mineshafts,
    trial: &'s mut TrialChambers,
    city: &'s mut JigsawStarts,
    stronghold: Vec<([i32; 3], [i32; 3])>,
    /// Spider corridors whose spawner an earlier decorated chunk already placed.
    spiders_placed: HashSet<(ChunkPos, usize)>,
    pub report: HookReport,
}

impl<'s> ChainStructures<'s> {
    /// `stronghold` holds the bounding boxes of the stronghold's pieces (`[min, max]`), which
    /// rewrite the chunks they cross when the stronghold places.
    pub fn new(
        center: ChunkPos,
        mineshafts: &'s mut Mineshafts,
        trial: &'s mut TrialChambers,
        city: &'s mut JigsawStarts,
        stronghold: Vec<([i32; 3], [i32; 3])>,
    ) -> Self {
        Self {
            center,
            mineshafts,
            trial,
            city,
            stronghold,
            spiders_placed: HashSet::new(),
            report: HookReport::default(),
        }
    }

    /// The structures that place in `step`, ordered by their index within it.
    fn order(&self, step: usize) -> Vec<(i32, Which)> {
        let step = step as i32;
        let entries = &self.mineshafts.data().entries;
        let mut list = Vec::new();
        if let Some(first) = entries
            .iter()
            .filter(|entry| entry.step == step)
            .map(|entry| entry.feature_index)
            .min()
        {
            list.push((first, Which::Mineshafts));
        }
        let (trial_step, trial_index) = self.trial.order();
        if trial_step == step {
            list.push((trial_index, Which::Trial));
        }
        let def = self.city.def();
        if def.step == step {
            list.push((def.feature_index, Which::City));
        }
        list.sort_by_key(|&(index, _)| index);
        list
    }
}

#[derive(Clone, Copy)]
enum Which {
    Mineshafts,
    Trial,
    City,
}

impl<T: FeatureTerrain> StructureHook<T> for ChainStructures<'_> {
    fn reset(&mut self) {
        self.spiders_placed.clear();
    }

    fn before_step(&mut self, chunk: ChunkPos, step: usize, region: &mut Region<'_, T>) {
        for (index, which) in self.order(step) {
            match which {
                Which::Mineshafts => {
                    let written = {
                        let mut surface = |x, z| region.world_surface_wg(x, z);
                        let view = View(region);
                        self.mineshafts
                            .decorate(chunk, &view, &mut surface, &self.spiders_placed)
                    };
                    self.spiders_placed.extend(written.spawners.iter().copied());
                    let mut cells: Vec<([i32; 3], Placed)> = written.cells().collect();
                    cells.sort_by_key(|&(pos, _)| pos);
                    if !cells.is_empty() {
                        self.report.mineshaft_chunks.push(chunk);
                        region.begin_call(step as i32, index, "mineshaft");
                    }
                    for (pos, placed) in cells {
                        region.set_block(pos[0], pos[1], pos[2], placed_block(placed));
                    }
                }
                Which::Trial => {
                    let result = self.trial.decorate(chunk, &View(region));
                    match result {
                        Ok(written) => {
                            let mut cells: Vec<([i32; 3], String, BlockFlags)> = written
                                .cells()
                                .map(|(pos, name)| {
                                    (
                                        pos,
                                        name.to_owned(),
                                        written.flags(pos).unwrap_or(BlockFlags::NONE),
                                    )
                                })
                                .collect();
                            cells.sort_by_key(|(pos, ..)| *pos);
                            if !cells.is_empty() {
                                self.report.trial_chunks.push(chunk);
                                region.begin_call(step as i32, index, "trial_chambers");
                            }
                            for (pos, name, known) in cells {
                                let block =
                                    trial_block(&name, known, &mut self.report.assumed_flags);
                                region.set_block(pos[0], pos[1], pos[2], block);
                            }
                        }
                        Err(_) => self.report.trial_unsupported.push(chunk),
                    }
                }
                Which::City => {
                    if !self.city_boxes(chunk).is_empty() {
                        self.report.city_chunks.push(chunk);
                    }
                }
            }
        }
    }

    fn opaque_writes(&mut self, chunk: ChunkPos) -> Vec<([i32; 3], [i32; 3])> {
        let mut boxes = self.city_boxes(chunk);
        if self.report.trial_unsupported.contains(&chunk) {
            for start in self.trial.referencing(chunk) {
                boxes.extend(start.pieces.iter().map(|piece| {
                    let b = piece.bounds;
                    ([b.min_x, b.min_y, b.min_z], [b.max_x, b.max_y, b.max_z])
                }));
            }
        }
        if chunk != self.center {
            boxes.extend(self.stronghold.iter().copied());
        }
        boxes
    }
}

impl ChainStructures<'_> {
    /// The ancient city pieces that reach the chunk's columns.
    fn city_boxes(&mut self, chunk: ChunkPos) -> Vec<([i32; 3], [i32; 3])> {
        let (min_x, min_z) = (chunk.x * 16, chunk.z * 16);
        let mut boxes = Vec::new();
        for start in self.city.referencing(chunk) {
            for piece in &start.pieces {
                let b = piece.bounds;
                if b.intersects_xz(min_x, min_z, min_x + 15, min_z + 15) {
                    boxes.push(([b.min_x, b.min_y, b.min_z], [b.max_x, b.max_y, b.max_z]));
                }
            }
        }
        boxes
    }
}
