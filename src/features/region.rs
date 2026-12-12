//! A `WorldGenRegion` over a block of chunks: reads fall through to the caller's terrain, writes
//! land in an overlay and are logged with the feature call that made them.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use super::blocks::{Block, XFlags};
use crate::stronghold::ChunkPos;

/// The chunks as the carvers left them, plus the decoration of chunks that went first.
pub trait FeatureTerrain {
    /// The block at any position of the chunks the region covers.
    fn block(&self, x: i32, y: i32, z: i32) -> XFlags;

    /// `WorldGenRegion.getHeight(WORLD_SURFACE_WG)`: one above the topmost non-air block as the
    /// carvers left it. The worldgen heightmaps stop updating once the carvers are done.
    fn world_surface_wg(&self, x: i32, z: i32) -> i32;

    /// `WorldGenRegion.getHeight(OCEAN_FLOOR_WG)`: one above the topmost block that blocks motion.
    fn ocean_floor_wg(&self, x: i32, z: i32) -> i32;
}

/// The overworld's build limits.
pub const MIN_Y: i32 = -64;
pub const MAX_Y: i32 = 319;

/// The feature or structure call a write belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// The chunk whose decoration ran the call.
    pub center: ChunkPos,
    pub step: i32,
    pub index: i32,
    /// Placed feature name without namespace, or the structure's.
    pub name: String,
}

/// One block written through the region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Write {
    pub pos: [i32; 3],
    pub block: Block,
    /// Index into [`Region::calls`].
    pub call: usize,
    /// False when the cell already held this very block from an earlier write.
    pub changed: bool,
}

/// The write radius of the features status, in chunks.
const WRITE_RADIUS: i32 = 1;

pub struct Region<'t, T: FeatureTerrain> {
    terrain: &'t T,
    center: ChunkPos,
    cells: HashMap<[i32; 3], Block>,
    undo: Vec<([i32; 3], Option<Block>)>,
    pub calls: Vec<Call>,
    pub writes: Vec<Write>,
    /// Writes outside the write radius, which the game refuses.
    pub refused: u32,
    reads: RefCell<Option<HashSet<[i32; 3]>>>,
}

impl<'t, T: FeatureTerrain> Region<'t, T> {
    pub fn new(terrain: &'t T, center: ChunkPos) -> Self {
        Self {
            terrain,
            center,
            cells: HashMap::new(),
            undo: Vec::new(),
            calls: Vec::new(),
            writes: Vec::new(),
            refused: 0,
            reads: RefCell::new(None),
        }
    }

    /// Starts (or with `false` stops) logging the cells read through [`Region::block`].
    pub fn track_reads(&self, on: bool) {
        *self.reads.borrow_mut() = on.then(HashSet::new);
    }

    /// The cells read since tracking started or the last call, in no order.
    pub fn take_reads(&self) -> HashSet<[i32; 3]> {
        self.reads
            .borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub fn center(&self) -> ChunkPos {
        self.center
    }

    /// Moves the region to another chunk's decoration; written blocks stay.
    pub fn set_center(&mut self, center: ChunkPos) {
        self.center = center;
    }

    pub fn terrain(&self) -> &T {
        self.terrain
    }

    /// Opens a call; later writes are attributed to it.
    pub fn begin_call(&mut self, step: i32, index: i32, name: &str) {
        self.calls.push(Call {
            center: self.center,
            step,
            index,
            name: name.to_owned(),
        });
    }

    #[inline]
    pub fn block(&self, x: i32, y: i32, z: i32) -> XFlags {
        if let Some(reads) = self.reads.borrow_mut().as_mut() {
            reads.insert([x, y, z]);
        }
        if !(MIN_Y..=MAX_Y).contains(&y) {
            return XFlags(super::blocks::VOID_AIR);
        }
        self.cells
            .get(&[x, y, z])
            .map_or_else(|| self.terrain.block(x, y, z), |block| block.flags)
    }

    /// The block written at a position, if any.
    pub fn written(&self, pos: [i32; 3]) -> Option<Block> {
        self.cells.get(&pos).copied()
    }

    /// `WorldGenRegion.setBlock`: refused outside the write radius and the build height.
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, block: Block) -> bool {
        let (dx, dz) = ((x >> 4) - self.center.x, (z >> 4) - self.center.z);
        if dx.abs() > WRITE_RADIUS || dz.abs() > WRITE_RADIUS {
            self.refused += 1;
            return false;
        }
        if !(MIN_Y..=MAX_Y).contains(&y) {
            return true;
        }
        let previous = self.cells.insert([x, y, z], block);
        self.undo.push(([x, y, z], previous));
        self.writes.push(Write {
            pos: [x, y, z],
            block,
            call: self.calls.len().saturating_sub(1),
            changed: previous != Some(block),
        });
        true
    }

    /// A position to roll back to: the number of writes so far.
    pub fn checkpoint(&self) -> usize {
        self.writes.len()
    }

    /// Undoes every write since `mark`, newest first.
    pub fn rollback(&mut self, mark: usize) {
        while self.undo.len() > mark {
            let (pos, previous) = self.undo.pop().unwrap_or(([0; 3], None));
            match previous {
                Some(block) => self.cells.insert(pos, block),
                None => self.cells.remove(&pos),
            };
            self.writes.pop();
        }
    }

    pub fn world_surface_wg(&self, x: i32, z: i32) -> i32 {
        self.terrain.world_surface_wg(x, z)
    }

    pub fn ocean_floor_wg(&self, x: i32, z: i32) -> i32 {
        self.terrain.ocean_floor_wg(x, z)
    }
}
