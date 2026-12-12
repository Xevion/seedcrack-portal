//! Abandoned mineshafts: where they start, what pieces they have, and which cells of a chunk
//! they rewrite when the chunk is decorated (`MineshaftStructure`, `MineshaftPieces`).
//!
//! A mineshaft is a `random_spread` structure set with one start per chunk at most. Its pieces
//! are generated from the start chunk's large-feature seed alone. The pieces write when the
//! chunk is decorated, as an `underground_structures` structure ahead of the strongholds, and
//! each write is clipped to the chunk being decorated, so a chunk's result does not depend on
//! the order chunks are generated in. What a write depends on is the terrain it meets: whether a
//! piece skips itself over liquid, where the ocean-floor heightmap lies, which neighbours are
//! sturdy. Those reads come from the caller's [`Terrain`].
//!
//! Checked against the game with `scripts/ground-truth/run_oracle.sh run --mineshaft-out ...`
//! and `cargo run --release --example mineshaft_compare`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::data::{FrequencyMethod, RandomSpread, SpreadType, StructureData};
use super::zoom::Biomes;
use super::{BlockFlags, BoundingBox, Direction, Terrain};
use crate::biome::{ClimateSampler, DataError, OverworldBiomes};
use crate::rng::{LegacyRandom, WorldgenRandom, Xoroshiro128PlusPlus};
use crate::stronghold::{ChunkPos, calculate_large_feature_seed};

/// The overworld's sea level and lowest block.
const SEA_LEVEL: i32 = 63;
const WORLD_MIN_Y: i32 = -64;
const WORLD_MAX_Y: i32 = 319;
/// The y the room is generated at before the whole shaft is moved.
const ROOM_Y: i32 = 50;
/// Chunks around a chunk whose starts reference it (`createReferences`).
const REFERENCE_RADIUS: i32 = 8;

/// A block a mineshaft writes. Mesa mineshafts use dark oak, normal ones oak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Placed {
    CaveAir,
    Planks { mesa: bool },
    Log { mesa: bool },
    Fence { mesa: bool },
    Rail,
    Cobweb,
    WallTorch,
    Spawner,
    Chain,
}

impl Placed {
    /// The game's block id.
    pub const fn name(self) -> &'static str {
        match self {
            Self::CaveAir => "minecraft:cave_air",
            Self::Planks { mesa: false } => "minecraft:oak_planks",
            Self::Planks { mesa: true } => "minecraft:dark_oak_planks",
            Self::Log { mesa: false } => "minecraft:oak_log",
            Self::Log { mesa: true } => "minecraft:dark_oak_log",
            Self::Fence { mesa: false } => "minecraft:oak_fence",
            Self::Fence { mesa: true } => "minecraft:dark_oak_fence",
            Self::Rail => "minecraft:rail",
            Self::Cobweb => "minecraft:cobweb",
            Self::WallTorch => "minecraft:wall_torch",
            Self::Spawner => "minecraft:spawner",
            Self::Chain => "minecraft:iron_chain",
        }
    }

    pub const fn flags(self) -> BlockFlags {
        const PILLAR: u32 = BlockFlags::BLOCKS_MOTION.0 | BlockFlags::SUPPORT_CENTER_DOWN.0;
        const CUBE: u32 = PILLAR | BlockFlags::FULL_FACES.0;
        match self {
            Self::CaveAir => BlockFlags::AIR,
            Self::Planks { mesa } => BlockFlags(
                CUBE | BlockFlags::SOLID_RENDER.0
                    | if mesa {
                        BlockFlags::DARK_OAK_PLANKS.0
                    } else {
                        BlockFlags::OAK_PLANKS.0
                    },
            ),
            Self::Log { mesa } => BlockFlags(
                CUBE | BlockFlags::SOLID_RENDER.0
                    | if mesa {
                        BlockFlags::DARK_OAK_LOG.0
                    } else {
                        BlockFlags::OAK_LOG.0
                    },
            ),
            Self::Fence { mesa } => BlockFlags(
                PILLAR
                    | if mesa {
                        BlockFlags::DARK_OAK_FENCE.0
                    } else {
                        BlockFlags::OAK_FENCE.0
                    },
            ),
            Self::Rail | Self::Cobweb | Self::WallTorch => BlockFlags::NONE,
            Self::Spawner => BlockFlags(CUBE | BlockFlags::FEATURES_CANNOT_REPLACE.0),
            Self::Chain => BlockFlags(PILLAR | BlockFlags::IRON_CHAIN.0),
        }
    }
}

/// What a mineshaft piece is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PieceKind {
    /// `MineShaftRoom`; `entrances` are the boxes its children leave through.
    Room { entrances: Vec<BoundingBox> },
    /// `MineShaftCorridor`.
    Corridor {
        has_rails: bool,
        spider: bool,
        sections: i32,
    },
    /// `MineShaftCrossing`; `direction` is the way it was entered.
    Crossing {
        direction: Direction,
        two_floored: bool,
    },
    /// `MineShaftStairs`.
    Stairs,
}

/// One piece of a mineshaft and the box it occupies once the shaft sits at its final height.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub kind: PieceKind,
    pub bounds: BoundingBox,
    /// `None` for rooms and crossings, which address blocks absolutely.
    pub orientation: Option<Direction>,
    pub depth: i32,
}

impl Piece {
    fn shifted_y(&mut self, dy: i32) {
        self.bounds = self.bounds.moved(0, dy, 0);
        if let PieceKind::Room { entrances } = &mut self.kind {
            for entrance in entrances {
                *entrance = entrance.moved(0, dy, 0);
            }
        }
    }
}

/// A mineshaft that starts in one chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MineshaftStart {
    pub chunk: ChunkPos,
    /// Index into the structure set's entries.
    pub entry: usize,
    pub mesa: bool,
    pub pieces: Vec<Piece>,
    /// The union of the pieces' boxes, which decides which chunks reference the start.
    pub bounds: BoundingBox,
}

/// Placement and layout.
struct Layout<'a> {
    rng: &'a mut LegacyRandom,
    pieces: Vec<Piece>,
}

impl Layout<'_> {
    fn collides(&self, bounds: &BoundingBox) -> bool {
        self.pieces
            .iter()
            .any(|piece| piece.bounds.intersects(bounds))
    }

    /// `MineshaftPieces.generateAndAddPiece`; the root room is piece 0.
    fn generate_and_add(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
        depth: i32,
    ) -> Option<usize> {
        if depth > 8 {
            return None;
        }
        let root = self.pieces[0].bounds;
        if (x - root.min_x).abs() > 80 || (z - root.min_z).abs() > 80 {
            return None;
        }
        let piece = self.create_random_piece(x, y, z, direction, depth + 1)?;
        self.pieces.push(piece);
        let index = self.pieces.len() - 1;
        self.add_children(index);
        Some(index)
    }

    /// `createRandomShaftPiece`.
    fn create_random_piece(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
        depth: i32,
    ) -> Option<Piece> {
        let roll = self.rng.next_int_bounded(100);
        if roll >= 80 {
            let bounds = self.find_crossing(x, y, z, direction)?;
            Some(Piece {
                kind: PieceKind::Crossing {
                    direction,
                    two_floored: bounds.y_span() > 3,
                },
                bounds,
                orientation: None,
                depth,
            })
        } else if roll >= 70 {
            let bounds = self.find_stairs(x, y, z, direction)?;
            Some(Piece {
                kind: PieceKind::Stairs,
                bounds,
                orientation: Some(direction),
                depth,
            })
        } else {
            let bounds = self.find_corridor(x, y, z, direction)?;
            let has_rails = self.rng.next_int_bounded(3) == 0;
            let spider = !has_rails && self.rng.next_int_bounded(23) == 0;
            let sections = if direction.is_z_axis() {
                bounds.z_span() / 5
            } else {
                bounds.x_span() / 5
            };
            Some(Piece {
                kind: PieceKind::Corridor {
                    has_rails,
                    spider,
                    sections,
                },
                bounds,
                orientation: Some(direction),
                depth,
            })
        }
    }

    fn find_corridor(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
    ) -> Option<BoundingBox> {
        let mut length = self.rng.next_int_bounded(3) + 2;
        while length > 0 {
            let m = length * 5;
            let bounds = match direction {
                Direction::South => BoundingBox::new(0, 0, 0, 2, 2, m - 1),
                Direction::West => BoundingBox::new(-(m - 1), 0, 0, 0, 2, 2),
                Direction::East => BoundingBox::new(0, 0, 0, m - 1, 2, 2),
                _ => BoundingBox::new(0, 0, -(m - 1), 2, 2, 0),
            }
            .moved(x, y, z);
            if !self.collides(&bounds) {
                return Some(bounds);
            }
            length -= 1;
        }
        None
    }

    fn find_crossing(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        direction: Direction,
    ) -> Option<BoundingBox> {
        let height = if self.rng.next_int_bounded(4) == 0 {
            6
        } else {
            2
        };
        let bounds = match direction {
            Direction::South => BoundingBox::new(-1, 0, 0, 3, height, 4),
            Direction::West => BoundingBox::new(-4, 0, -1, 0, height, 3),
            Direction::East => BoundingBox::new(0, 0, -1, 4, height, 3),
            _ => BoundingBox::new(-1, 0, -4, 3, height, 0),
        }
        .moved(x, y, z);
        (!self.collides(&bounds)).then_some(bounds)
    }

    fn find_stairs(&self, x: i32, y: i32, z: i32, direction: Direction) -> Option<BoundingBox> {
        let bounds = match direction {
            Direction::South => BoundingBox::new(0, -5, 0, 2, 2, 8),
            Direction::West => BoundingBox::new(-8, -5, 0, 0, 2, 2),
            Direction::East => BoundingBox::new(0, -5, 0, 8, 2, 2),
            _ => BoundingBox::new(0, -5, -8, 2, 2, 0),
        }
        .moved(x, y, z);
        (!self.collides(&bounds)).then_some(bounds)
    }

    /// Each piece's `addChildren`.
    fn add_children(&mut self, index: usize) {
        let piece = self.pieces[index].clone();
        let b = piece.bounds;
        let depth = piece.depth;
        match piece.kind {
            PieceKind::Room { .. } => self.room_children(index),
            PieceKind::Corridor { .. } => {
                let direction = piece.orientation.unwrap_or(Direction::North);
                self.corridor_children(b, direction, depth);
            }
            PieceKind::Crossing {
                direction,
                two_floored,
            } => {
                let (x1, z1) = (b.min_x + 1, b.min_z + 1);
                let branches: [(i32, i32, Direction); 3] = match direction {
                    Direction::South => [
                        (x1, b.max_z + 1, Direction::South),
                        (b.min_x - 1, z1, Direction::West),
                        (b.max_x + 1, z1, Direction::East),
                    ],
                    Direction::West => [
                        (x1, b.min_z - 1, Direction::North),
                        (x1, b.max_z + 1, Direction::South),
                        (b.min_x - 1, z1, Direction::West),
                    ],
                    Direction::East => [
                        (x1, b.min_z - 1, Direction::North),
                        (x1, b.max_z + 1, Direction::South),
                        (b.max_x + 1, z1, Direction::East),
                    ],
                    _ => [
                        (x1, b.min_z - 1, Direction::North),
                        (b.min_x - 1, z1, Direction::West),
                        (b.max_x + 1, z1, Direction::East),
                    ],
                };
                for (x, z, to) in branches {
                    self.generate_and_add(x, b.min_y, z, to, depth);
                }
                if two_floored {
                    let y = b.min_y + 3 + 1;
                    if self.rng.next_boolean() {
                        self.generate_and_add(x1, y, b.min_z - 1, Direction::North, depth);
                    }
                    if self.rng.next_boolean() {
                        self.generate_and_add(b.min_x - 1, y, z1, Direction::West, depth);
                    }
                    if self.rng.next_boolean() {
                        self.generate_and_add(b.max_x + 1, y, z1, Direction::East, depth);
                    }
                    if self.rng.next_boolean() {
                        self.generate_and_add(x1, y, b.max_z + 1, Direction::South, depth);
                    }
                }
            }
            PieceKind::Stairs => match piece.orientation.unwrap_or(Direction::North) {
                Direction::South => {
                    self.generate_and_add(b.min_x, b.min_y, b.max_z + 1, Direction::South, depth);
                }
                Direction::West => {
                    self.generate_and_add(b.min_x - 1, b.min_y, b.min_z, Direction::West, depth);
                }
                Direction::East => {
                    self.generate_and_add(b.max_x + 1, b.min_y, b.min_z, Direction::East, depth);
                }
                _ => {
                    self.generate_and_add(b.min_x, b.min_y, b.min_z - 1, Direction::North, depth);
                }
            },
        }
    }

    fn corridor_children(&mut self, b: BoundingBox, direction: Direction, depth: i32) {
        let j = self.rng.next_int_bounded(4);
        // Each branch is (x, z, direction); the y is rolled once per branch taken.
        let (x, z, to) = match direction {
            Direction::South => match j {
                0 | 1 => (b.min_x, b.max_z + 1, direction),
                2 => (b.min_x - 1, b.max_z - 3, Direction::West),
                _ => (b.max_x + 1, b.max_z - 3, Direction::East),
            },
            Direction::West => match j {
                0 | 1 => (b.min_x - 1, b.min_z, direction),
                2 => (b.min_x, b.min_z - 1, Direction::North),
                _ => (b.min_x, b.max_z + 1, Direction::South),
            },
            Direction::East => match j {
                0 | 1 => (b.max_x + 1, b.min_z, direction),
                2 => (b.max_x - 3, b.min_z - 1, Direction::North),
                _ => (b.max_x - 3, b.max_z + 1, Direction::South),
            },
            _ => match j {
                0 | 1 => (b.min_x, b.min_z - 1, direction),
                2 => (b.min_x - 1, b.min_z, Direction::West),
                _ => (b.max_x + 1, b.min_z, Direction::East),
            },
        };
        let y = b.min_y - 1 + self.rng.next_int_bounded(3);
        self.generate_and_add(x, y, z, to, depth);

        if depth < 8 {
            if direction == Direction::North || direction == Direction::South {
                let mut k = b.min_z + 3;
                while k + 3 <= b.max_z {
                    match self.rng.next_int_bounded(5) {
                        0 => {
                            self.generate_and_add(
                                b.min_x - 1,
                                b.min_y,
                                k,
                                Direction::West,
                                depth + 1,
                            );
                        }
                        1 => {
                            self.generate_and_add(
                                b.max_x + 1,
                                b.min_y,
                                k,
                                Direction::East,
                                depth + 1,
                            );
                        }
                        _ => {}
                    }
                    k += 5;
                }
            } else {
                let mut k = b.min_x + 3;
                while k + 3 <= b.max_x {
                    match self.rng.next_int_bounded(5) {
                        0 => {
                            self.generate_and_add(
                                k,
                                b.min_y,
                                b.min_z - 1,
                                Direction::North,
                                depth + 1,
                            );
                        }
                        1 => {
                            self.generate_and_add(
                                k,
                                b.min_y,
                                b.max_z + 1,
                                Direction::South,
                                depth + 1,
                            );
                        }
                        _ => {}
                    }
                    k += 5;
                }
            }
        }
    }

    fn room_children(&mut self, index: usize) {
        let b = self.pieces[index].bounds;
        let depth = self.pieces[index].depth;
        let rise = (b.y_span() - 3 - 1).max(1);

        // (axis span, direction); each side walks its edge in random strides.
        let sides = [
            Direction::North,
            Direction::South,
            Direction::West,
            Direction::East,
        ];
        for side in sides {
            let span = if side.is_z_axis() {
                b.x_span()
            } else {
                b.z_span()
            };
            let mut k = 0;
            while k < span {
                k += self.rng.next_int_bounded(span);
                if k + 3 > span {
                    break;
                }
                let (x, z) = match side {
                    Direction::North => (b.min_x + k, b.min_z - 1),
                    Direction::South => (b.min_x + k, b.max_z + 1),
                    Direction::West => (b.min_x - 1, b.min_z + k),
                    _ => (b.max_x + 1, b.min_z + k),
                };
                let y = b.min_y + self.rng.next_int_bounded(rise) + 1;
                if let Some(child) = self.generate_and_add(x, y, z, side, depth) {
                    let c = self.pieces[child].bounds;
                    let entrance = match side {
                        Direction::North => BoundingBox::new(
                            c.min_x,
                            c.min_y,
                            b.min_z,
                            c.max_x,
                            c.max_y,
                            b.min_z + 1,
                        ),
                        Direction::South => BoundingBox::new(
                            c.min_x,
                            c.min_y,
                            b.max_z - 1,
                            c.max_x,
                            c.max_y,
                            b.max_z,
                        ),
                        Direction::West => BoundingBox::new(
                            b.min_x,
                            c.min_y,
                            c.min_z,
                            b.min_x + 1,
                            c.max_y,
                            c.max_z,
                        ),
                        _ => BoundingBox::new(
                            b.max_x - 1,
                            c.min_y,
                            c.min_z,
                            b.max_x,
                            c.max_y,
                            c.max_z,
                        ),
                    };
                    if let PieceKind::Room { entrances } = &mut self.pieces[index].kind {
                        entrances.push(entrance);
                    }
                }
                k += 4;
            }
        }
    }
}

fn union_of(pieces: &[Piece]) -> BoundingBox {
    pieces
        .iter()
        .skip(1)
        .fold(pieces[0].bounds, |bounds, piece| {
            bounds.union(&piece.bounds)
        })
}

fn large_feature_with_salt(world_seed: i64, x: i32, z: i32, salt: i32) -> i64 {
    i64::from(x)
        .wrapping_mul(341_873_128_712)
        .wrapping_add(i64::from(z).wrapping_mul(132_897_987_541))
        .wrapping_add(world_seed)
        .wrapping_add(i64::from(salt))
}

/// `StructurePlacement.isStructureChunk` for a `random_spread` placement.
pub fn is_structure_chunk(placement: &RandomSpread, world_seed: i64, x: i32, z: i32) -> bool {
    let k = x.div_euclid(placement.spacing);
    let m = z.div_euclid(placement.spacing);
    let mut rng = LegacyRandom::new(large_feature_with_salt(world_seed, k, m, placement.salt));
    let span = placement.spacing - placement.separation;
    let mut evaluate = || match placement.spread {
        SpreadType::Linear => rng.next_int_bounded(span),
        SpreadType::Triangular => {
            let first = rng.next_int_bounded(span);
            i32::midpoint(first, rng.next_int_bounded(span))
        }
    };
    let offset_x = evaluate();
    let offset_z = evaluate();
    if k * placement.spacing + offset_x != x || m * placement.spacing + offset_z != z {
        return false;
    }
    if placement.frequency >= 1.0 {
        return true;
    }
    let frequency = placement.frequency;
    match placement.method {
        FrequencyMethod::Default => {
            let mut rng =
                LegacyRandom::new(large_feature_with_salt(world_seed, placement.salt, x, z));
            rng.next_float() < frequency
        }
        FrequencyMethod::LegacyType1 => {
            let mut rng =
                LegacyRandom::new(i64::from(x >> 4) ^ (i64::from(z >> 4) << 4) ^ world_seed);
            rng.next_int();
            rng.next_int_bounded((1.0 / frequency) as i32) == 0
        }
        FrequencyMethod::LegacyType2 => {
            let mut rng = LegacyRandom::new(large_feature_with_salt(world_seed, x, z, 10_387_320));
            rng.next_float() < frequency
        }
        FrequencyMethod::LegacyType3 => {
            let mut rng = LegacyRandom::new(calculate_large_feature_seed(world_seed, x, z));
            rng.next_double() < f64::from(frequency)
        }
    }
}

/// `LongOpenHashSet` as the game's chunk references use it, to reproduce its iteration order.
pub(super) struct LongSet {
    keys: Vec<i64>,
    mask: usize,
    max_fill: usize,
    size: usize,
    contains_zero: bool,
}

impl LongSet {
    const LOAD: f32 = 0.75;

    fn array_size(expected: usize) -> usize {
        ((expected as f32 / Self::LOAD).ceil() as usize)
            .next_power_of_two()
            .max(2)
    }

    fn max_fill(n: usize) -> usize {
        ((n as f32 * Self::LOAD).ceil() as usize).min(n - 1)
    }

    pub(super) fn new() -> Self {
        let n = Self::array_size(16);
        Self {
            keys: vec![0; n + 1],
            mask: n - 1,
            max_fill: Self::max_fill(n),
            size: 0,
            contains_zero: false,
        }
    }

    /// `HashCommon.mix`.
    fn mix(x: i64) -> usize {
        let mut h = x.wrapping_mul(-7_046_029_254_386_353_131);
        h ^= ((h as u64) >> 32) as i64;
        (h ^ (((h as u64) >> 16) as i64)) as usize
    }

    pub(super) fn add(&mut self, key: i64) {
        if key == 0 {
            if self.contains_zero {
                return;
            }
            self.contains_zero = true;
        } else {
            let mut pos = Self::mix(key) & self.mask;
            while self.keys[pos] != 0 {
                if self.keys[pos] == key {
                    return;
                }
                pos = (pos + 1) & self.mask;
            }
            self.keys[pos] = key;
        }
        let before = self.size;
        self.size += 1;
        if before >= self.max_fill {
            self.rehash(Self::array_size(self.size + 1));
        }
    }

    fn rehash(&mut self, new_n: usize) {
        let mask = new_n - 1;
        let mut keys = vec![0_i64; new_n + 1];
        let mut i = self.mask + 1;
        let stored = self.size - usize::from(self.contains_zero);
        for _ in 0..stored {
            loop {
                i -= 1;
                if self.keys[i] != 0 {
                    break;
                }
            }
            let mut pos = Self::mix(self.keys[i]) & mask;
            while keys[pos] != 0 {
                pos = (pos + 1) & mask;
            }
            keys[pos] = self.keys[i];
        }
        self.mask = mask;
        self.max_fill = Self::max_fill(new_n);
        self.keys = keys;
    }

    /// The keys in the order the set's iterator returns them: zero first, then table slots
    /// from the top down.
    pub(super) fn iteration_order(&self) -> Vec<i64> {
        let mut out = Vec::with_capacity(self.size);
        if self.contains_zero {
            out.push(0);
        }
        for pos in (0..=self.mask).rev() {
            if self.keys[pos] != 0 {
                out.push(self.keys[pos]);
            }
        }
        out
    }
}

pub(super) fn chunk_key(x: i32, z: i32) -> i64 {
    i64::from(x as u32) | (i64::from(z as u32) << 32)
}

pub(super) fn chunk_from_key(key: i64) -> ChunkPos {
    ChunkPos::new(key as i32, (key >> 32) as i32)
}

/// What the invalid-location check decided for one piece of a start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceVerdict {
    pub start: ChunkPos,
    pub piece: usize,
    /// The piece wrote nothing: blocking biome or liquid on the faces of its clipped box.
    pub skipped: bool,
    /// The biome the check looked up at the clipped box's center.
    pub biome: &'static str,
    /// The biome of the quart containing the center, before the lookup's zoom.
    pub quart_biome: &'static str,
    /// The block position the biome was read at.
    pub center: [i32; 3],
}

/// A chunk's mineshaft writes, with which start made each.
#[derive(Debug, Clone, Default)]
pub struct ChunkWrites {
    cells: HashMap<[i32; 3], (Placed, u16)>,
    /// The start chunks with a piece in the chunk, in placement order.
    pub starts: Vec<ChunkPos>,
    /// Each structure entry's decoration random once all its starts were placed, to compare
    /// draw counts with the game.
    pub randoms: Vec<(usize, Xoroshiro128PlusPlus)>,
    /// One verdict per piece that intersects the chunk, in placement order.
    pub verdicts: Vec<PieceVerdict>,
    /// Spider corridors (start chunk, piece index) that were placed in this chunk. Their result
    /// depends on `spiders_placed`, so a caller unsure of generation order can decorate with and
    /// without each of them.
    pub spider_corridors: Vec<(ChunkPos, usize)>,
    /// The subset of `spider_corridors` whose spawner was placed here.
    pub spawners: Vec<(ChunkPos, usize)>,
}

impl ChunkWrites {
    /// The block a mineshaft left at `pos`, if it wrote one.
    pub fn get(&self, pos: [i32; 3]) -> Option<Placed> {
        self.cells.get(&pos).map(|&(placed, _)| placed)
    }

    /// The start that last wrote `pos`.
    pub fn writer(&self, pos: [i32; 3]) -> Option<ChunkPos> {
        self.cells
            .get(&pos)
            .map(|&(_, start)| self.starts[usize::from(start)])
    }

    /// Whether `pos` holds air once the mineshafts are done.
    pub fn is_air<T: Terrain>(&self, terrain: &T, pos: [i32; 3]) -> bool {
        self.get(pos).map_or_else(
            || terrain.block(pos[0], pos[1], pos[2]).is_air(),
            |placed| placed.flags().is_air(),
        )
    }

    /// Every written cell.
    pub fn cells(&self) -> impl Iterator<Item = ([i32; 3], Placed)> + '_ {
        self.cells.iter().map(|(&pos, &(placed, _))| (pos, placed))
    }
}

/// The mineshafts of one world seed.
pub struct Mineshafts {
    world_seed: i64,
    data: &'static StructureData,
    biomes: Biomes,
    starts: HashMap<ChunkPos, Option<Arc<MineshaftStart>>>,
}

impl Mineshafts {
    pub fn try_new(world_seed: i64) -> Result<Self, &'static DataError> {
        let data = StructureData::global()?;
        let sampler = ClimateSampler::try_new(world_seed)?;
        let list = OverworldBiomes::global()?;
        Ok(Self {
            world_seed,
            data,
            biomes: Biomes::new(world_seed, sampler, list),
            starts: HashMap::new(),
        })
    }

    pub fn data(&self) -> &'static StructureData {
        self.data
    }

    /// Fixes what `start_at` answers for `chunk`, for a caller that knows the game's answer.
    pub fn set_known_start(&mut self, chunk: ChunkPos, start: Option<MineshaftStart>) {
        self.starts.insert(chunk, start.map(Arc::new));
    }

    /// The mineshaft that starts in `chunk`, if any.
    ///
    /// `surface(x, z)` answers `getBaseHeight(WORLD_SURFACE_WG)`, which only mesa mineshafts read.
    pub fn start_at(
        &mut self,
        chunk: ChunkPos,
        surface: &mut dyn FnMut(i32, i32) -> i32,
    ) -> Option<Arc<MineshaftStart>> {
        if let Some(known) = self.starts.get(&chunk) {
            return known.clone();
        }
        let start = self.generate_start(chunk, surface).map(Arc::new);
        self.starts.insert(chunk, start.clone());
        start
    }

    /// `ChunkGenerator.createStructures` for the mineshaft set.
    fn generate_start(
        &mut self,
        chunk: ChunkPos,
        surface: &mut dyn FnMut(i32, i32) -> i32,
    ) -> Option<MineshaftStart> {
        let data = self.data;
        if !is_structure_chunk(&data.placement, self.world_seed, chunk.x, chunk.z) {
            return None;
        }
        let seed = calculate_large_feature_seed(self.world_seed, chunk.x, chunk.z);
        if data.entries.len() == 1 {
            return self.try_generate(0, chunk, surface);
        }
        let mut selector = LegacyRandom::new(seed);
        let mut remaining: Vec<usize> = (0..data.entries.len()).collect();
        let mut total: i32 = data.entries.iter().map(|entry| entry.weight).sum();
        while !remaining.is_empty() {
            let mut roll = selector.next_int_bounded(total);
            let mut pick = 0;
            for &entry in &remaining {
                roll -= data.entries[entry].weight;
                if roll < 0 {
                    break;
                }
                pick += 1;
            }
            let entry = remaining[pick];
            if let Some(start) = self.try_generate(entry, chunk, surface) {
                return Some(start);
            }
            total -= data.entries[entry].weight;
            remaining.remove(pick);
        }
        None
    }

    /// `Structure.generate` for one entry: the pieces, then the biome at the start position.
    fn try_generate(
        &mut self,
        entry: usize,
        chunk: ChunkPos,
        surface: &mut dyn FnMut(i32, i32) -> i32,
    ) -> Option<MineshaftStart> {
        let data = self.data;
        let set_entry = &data.entries[entry];
        let mut rng = LegacyRandom::new(calculate_large_feature_seed(
            self.world_seed,
            chunk.x,
            chunk.z,
        ));
        rng.next_double();

        let x = (chunk.x << 4) + 2;
        let z = (chunk.z << 4) + 2;
        let room_bounds = BoundingBox::new(
            x,
            ROOM_Y,
            z,
            x + 7 + rng.next_int_bounded(6),
            54 + rng.next_int_bounded(6),
            z + 7 + rng.next_int_bounded(6),
        );
        let mut layout = Layout {
            rng: &mut rng,
            pieces: vec![Piece {
                kind: PieceKind::Room {
                    entrances: Vec::new(),
                },
                bounds: room_bounds,
                orientation: None,
                depth: 0,
            }],
        };
        layout.room_children(0);
        let mut pieces = layout.pieces;

        let bounds = union_of(&pieces);
        let shift = if set_entry.mesa {
            let [cx, cy, cz] = bounds.center();
            let height = surface(cx, cz);
            let target = if height <= SEA_LEVEL {
                SEA_LEVEL
            } else {
                rng.next_int_bounded(height - SEA_LEVEL + 1) + SEA_LEVEL
            };
            target - cy
        } else {
            let limit = SEA_LEVEL - 10;
            let mut low = bounds.y_span() + WORLD_MIN_Y + 1;
            if low < limit {
                low += rng.next_int_bounded(limit - low);
            }
            low - bounds.max_y
        };
        for piece in &mut pieces {
            piece.shifted_y(shift);
        }

        let (qx, qy, qz) = (
            (chunk.x * 16 + 8) >> 2,
            (ROOM_Y + shift) >> 2,
            (chunk.z * 16) >> 2,
        );
        if !set_entry
            .biomes
            .contains(self.biomes.noise_biome(qx, qy, qz))
        {
            return None;
        }
        let bounds = union_of(&pieces);
        Some(MineshaftStart {
            chunk,
            entry,
            mesa: set_entry.mesa,
            pieces,
            bounds,
        })
    }

    /// The starts that reference `chunk` for one entry, in the order the game iterates them.
    fn referencing(
        &mut self,
        chunk: ChunkPos,
        entry: usize,
        surface: &mut dyn FnMut(i32, i32) -> i32,
    ) -> Vec<Arc<MineshaftStart>> {
        let (min_x, min_z) = (chunk.x * 16, chunk.z * 16);
        let mut set = LongSet::new();
        for x in chunk.x - REFERENCE_RADIUS..=chunk.x + REFERENCE_RADIUS {
            for z in chunk.z - REFERENCE_RADIUS..=chunk.z + REFERENCE_RADIUS {
                let referenced = self
                    .start_at(ChunkPos::new(x, z), surface)
                    .is_some_and(|start| {
                        start.entry == entry
                            && start
                                .bounds
                                .intersects_xz(min_x, min_z, min_x + 15, min_z + 15)
                    });
                if referenced {
                    set.add(chunk_key(x, z));
                }
            }
        }
        set.iteration_order()
            .into_iter()
            .filter_map(|key| self.start_at(chunk_from_key(key), surface))
            .collect()
    }

    /// Every mineshaft start that decorates `chunk`, in the order the game places them.
    pub fn starts_for_chunk(
        &mut self,
        chunk: ChunkPos,
        surface: &mut dyn FnMut(i32, i32) -> i32,
    ) -> Vec<Arc<MineshaftStart>> {
        let data = self.data;
        let mut order: Vec<usize> = (0..data.entries.len()).collect();
        order.sort_by_key(|&entry| (data.entries[entry].step, data.entries[entry].feature_index));
        let mut out = Vec::new();
        for entry in order {
            out.extend(self.referencing(chunk, entry, surface));
        }
        out
    }

    /// The decoration random of one structure in a chunk, as `applyBiomeDecoration` seeds it.
    pub fn decoration_random(&self, chunk: ChunkPos, entry: usize) -> Xoroshiro128PlusPlus {
        let set_entry = &self.data.entries[entry];
        let mut random = WorldgenRandom::new(0);
        let decoration_seed =
            random.set_decoration_seed(self.world_seed, chunk.x * 16, chunk.z * 16);
        Xoroshiro128PlusPlus::from_seed(
            decoration_seed
                .wrapping_add(i64::from(set_entry.feature_index))
                .wrapping_add(10000_i64.wrapping_mul(i64::from(set_entry.step))),
        )
    }

    /// Runs every mineshaft placement of `chunk` over `terrain` and returns what they write.
    ///
    /// A spider corridor places its spawner in the first chunk decorated and remembers it, so
    /// `spiders_placed` lists the (start chunk, piece index) corridors already done by an earlier
    /// chunk. That is the one piece state that makes a chunk depend on generation order.
    pub fn decorate<T: Terrain>(
        &mut self,
        chunk: ChunkPos,
        terrain: &T,
        surface: &mut dyn FnMut(i32, i32) -> i32,
        spiders_placed: &HashSet<(ChunkPos, usize)>,
    ) -> ChunkWrites {
        let data = self.data;
        let mut order: Vec<usize> = (0..data.entries.len()).collect();
        order.sort_by_key(|&entry| (data.entries[entry].step, data.entries[entry].feature_index));
        let mut work = Vec::new();
        for entry in order {
            let rng = self.decoration_random(chunk, entry);
            work.push((entry, rng, self.referencing(chunk, entry, surface)));
        }
        let mut world = World::new(terrain);
        let mut placer = Placer {
            world: &mut world,
            rng: DecoRng(Xoroshiro128PlusPlus::new(1, 1)),
            area: BoundingBox::new(
                chunk.x * 16,
                WORLD_MIN_Y + 1,
                chunk.z * 16,
                chunk.x * 16 + 15,
                WORLD_MAX_Y,
                chunk.z * 16 + 15,
            ),
            biomes: &mut self.biomes,
            blocking: &data.blocking_biomes,
            verdicts: Vec::new(),
            spider_corridors: Vec::new(),
            spawners: Vec::new(),
            mesa: false,
            spiders_placed,
            start: chunk,
        };
        let mut starts = Vec::new();
        let mut randoms = Vec::new();
        for (entry, rng, group) in work {
            placer.rng = DecoRng(rng);
            for start in group {
                if !start
                    .pieces
                    .iter()
                    .any(|piece| piece.bounds.intersects(&placer.area))
                {
                    continue;
                }
                placer.world.writer = starts.len() as u16;
                starts.push(start.chunk);
                placer.place_start(&start);
            }
            randoms.push((entry, placer.rng.0.clone()));
        }
        let (verdicts, spider_corridors, spawners) =
            (placer.verdicts, placer.spider_corridors, placer.spawners);
        world.into_writes(starts, randoms, verdicts, spider_corridors, spawners)
    }
}

/// The decoration random, with `WorldgenRandom`'s bit-based draws over a Xoroshiro stream.
pub struct DecoRng(pub Xoroshiro128PlusPlus);

impl DecoRng {
    /// `WorldgenRandom.next(bits)`.
    #[inline]
    fn next_bits(&mut self, bits: u32) -> i32 {
        (self.0.next_long() as u64 >> (64 - bits)) as i32
    }

    /// `BitRandomSource.nextInt(bound)`.
    pub fn next_int_bounded(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next_bits(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next_bits(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * 5.9604645E-8
    }

    pub fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }

    pub fn next_long(&mut self) -> i64 {
        let high = i64::from(self.next_bits(32));
        let low = i64::from(self.next_bits(32));
        (high << 32).wrapping_add(low)
    }
}

/// The chunk as the placements see it: the caller's terrain under a layer of writes.
struct World<'t, T: Terrain> {
    terrain: &'t T,
    cells: HashMap<[i32; 3], (Placed, u16)>,
    writer: u16,
}

impl<'t, T: Terrain> World<'t, T> {
    fn new(terrain: &'t T) -> Self {
        Self {
            terrain,
            cells: HashMap::new(),
            writer: 0,
        }
    }

    fn block(&self, x: i32, y: i32, z: i32) -> BlockFlags {
        self.cells.get(&[x, y, z]).map_or_else(
            || self.terrain.block(x, y, z),
            |&(placed, _)| placed.flags(),
        )
    }

    /// `WorldGenRegion.setBlock`. The worldgen heightmaps stay as the carvers left them while a
    /// chunk is decorated, so a write never moves the ocean floor.
    fn set(&mut self, x: i32, y: i32, z: i32, placed: Placed) {
        self.cells.insert([x, y, z], (placed, self.writer));
    }

    fn into_writes(
        self,
        starts: Vec<ChunkPos>,
        randoms: Vec<(usize, Xoroshiro128PlusPlus)>,
        verdicts: Vec<PieceVerdict>,
        spider_corridors: Vec<(ChunkPos, usize)>,
        spawners: Vec<(ChunkPos, usize)>,
    ) -> ChunkWrites {
        ChunkWrites {
            cells: self.cells,
            starts,
            randoms,
            verdicts,
            spider_corridors,
            spawners,
        }
    }
}

/// `StructurePiece`'s block helpers over one chunk.
struct Placer<'w, 't, T: Terrain> {
    world: &'w mut World<'t, T>,
    rng: DecoRng,
    area: BoundingBox,
    biomes: &'w mut Biomes,
    blocking: &'w HashSet<String>,
    verdicts: Vec<PieceVerdict>,
    spider_corridors: Vec<(ChunkPos, usize)>,
    spawners: Vec<(ChunkPos, usize)>,
    mesa: bool,
    spiders_placed: &'w HashSet<(ChunkPos, usize)>,
    start: ChunkPos,
}

impl<T: Terrain> Placer<'_, '_, T> {
    fn planks(&self) -> Placed {
        Placed::Planks { mesa: self.mesa }
    }

    fn place_start(&mut self, start: &MineshaftStart) {
        self.mesa = start.mesa;
        self.start = start.chunk;
        for (index, piece) in start.pieces.iter().enumerate() {
            if piece.bounds.intersects(&self.area) {
                self.post_process(piece, index);
            }
        }
    }

    fn post_process(&mut self, piece: &Piece, index: usize) {
        if self.in_invalid_location(piece, index) {
            return;
        }
        let planks = self.planks();
        let b = piece.bounds;
        match &piece.kind {
            PieceKind::Room { entrances } => {
                self.generate_box(
                    piece,
                    [
                        b.min_x,
                        b.min_y + 1,
                        b.min_z,
                        b.max_x,
                        (b.min_y + 3).min(b.max_y),
                        b.max_z,
                    ],
                    Placed::CaveAir,
                );
                for e in entrances {
                    self.generate_box(
                        piece,
                        [e.min_x, e.max_y - 2, e.min_z, e.max_x, e.max_y, e.max_z],
                        Placed::CaveAir,
                    );
                }
                self.upper_half_sphere(
                    piece,
                    [b.min_x, b.min_y + 4, b.min_z, b.max_x, b.max_y, b.max_z],
                );
            }
            PieceKind::Corridor {
                has_rails,
                spider,
                sections,
            } => self.corridor(piece, index, *has_rails, *spider, *sections),
            PieceKind::Crossing { two_floored, .. } => {
                let (x0, x1, z0, z1) = (b.min_x, b.max_x, b.min_z, b.max_z);
                if *two_floored {
                    let low_top = b.min_y + 3 - 1;
                    for bx in [
                        [x0 + 1, b.min_y, z0, x1 - 1, low_top, z1],
                        [x0, b.min_y, z0 + 1, x1, low_top, z1 - 1],
                        [x0 + 1, b.max_y - 2, z0, x1 - 1, b.max_y, z1],
                        [x0, b.max_y - 2, z0 + 1, x1, b.max_y, z1 - 1],
                        [x0 + 1, b.min_y + 3, z0 + 1, x1 - 1, b.min_y + 3, z1 - 1],
                    ] {
                        self.generate_box(piece, bx, Placed::CaveAir);
                    }
                } else {
                    for bx in [
                        [x0 + 1, b.min_y, z0, x1 - 1, b.max_y, z1],
                        [x0, b.min_y, z0 + 1, x1, b.max_y, z1 - 1],
                    ] {
                        self.generate_box(piece, bx, Placed::CaveAir);
                    }
                }
                for (x, z) in [
                    (x0 + 1, z0 + 1),
                    (x0 + 1, z1 - 1),
                    (x1 - 1, z0 + 1),
                    (x1 - 1, z1 - 1),
                ] {
                    if !self.get_block(piece, x, b.max_y + 1, z).is_air() {
                        self.generate_box(piece, [x, b.min_y, z, x, b.max_y, z], planks);
                    }
                }
                for x in x0..=x1 {
                    for z in z0..=z1 {
                        self.set_planks_block(piece, x, b.min_y - 1, z);
                    }
                }
            }
            PieceKind::Stairs => {
                self.generate_box(piece, [0, 5, 0, 2, 7, 1], Placed::CaveAir);
                self.generate_box(piece, [0, 0, 7, 2, 2, 8], Placed::CaveAir);
                for i in 0..5 {
                    self.generate_box(
                        piece,
                        [0, 5 - i - i32::from(i < 4), 2 + i, 2, 7 - i, 2 + i],
                        Placed::CaveAir,
                    );
                }
            }
        }
    }

    fn corridor(
        &mut self,
        piece: &Piece,
        index: usize,
        has_rails: bool,
        spider: bool,
        sections: i32,
    ) {
        let m = sections * 5 - 1;
        self.generate_box(piece, [0, 0, 0, 2, 1, m], Placed::CaveAir);
        self.generate_maybe_box(
            piece,
            0.8,
            [0, 2, 0, 2, 2, m],
            [Placed::CaveAir, Placed::CaveAir],
            false,
        );
        if spider {
            self.generate_maybe_box(
                piece,
                0.6,
                [0, 0, 0, 2, 1, m],
                [Placed::Cobweb, Placed::CaveAir],
                true,
            );
        }
        let mut has_placed_spider = self.spiders_placed.contains(&(self.start, index));
        if spider {
            self.spider_corridors.push((self.start, index));
        }
        for n in 0..sections {
            let o = 2 + n * 5;
            self.place_support(piece, 0, 0, o, 2, 2);
            for (f, x, z) in [
                (0.1, 0, o - 1),
                (0.1, 2, o - 1),
                (0.1, 0, o + 1),
                (0.1, 2, o + 1),
                (0.05, 0, o - 2),
                (0.05, 2, o - 2),
                (0.05, 0, o + 2),
                (0.05, 2, o + 2),
            ] {
                self.maybe_place_cobweb(piece, f, x, 2, z);
            }
            if self.rng.next_int_bounded(100) == 0 {
                self.create_chest(piece, 2, 0, o - 1);
            }
            if self.rng.next_int_bounded(100) == 0 {
                self.create_chest(piece, 0, 0, o + 1);
            }
            if spider && !has_placed_spider {
                let q = o - 1 + self.rng.next_int_bounded(3);
                let [x, y, z] = world_pos(piece, 1, 0, q);
                if self.area.contains(x, y, z) && self.is_interior(piece, 1, 0, q) {
                    has_placed_spider = true;
                    self.spawners.push((self.start, index));
                    self.world.set(x, y, z, Placed::Spawner);
                }
            }
        }

        for n in 0..=2 {
            for ox in 0..=m {
                self.set_planks_block(piece, n, -1, ox);
            }
        }
        self.place_double_support(piece, 0, -1, 2);
        if sections > 1 {
            self.place_double_support(piece, 0, -1, m - 2);
        }
        if has_rails {
            for p in 0..=m {
                let below = self.get_block(piece, 1, -1, p);
                if !below.is_air() && below.has(BlockFlags::SOLID_RENDER) {
                    let f = if self.is_interior(piece, 1, 0, p) {
                        0.7
                    } else {
                        0.9
                    };
                    self.maybe_generate_block(piece, f, 1, 0, p, Placed::Rail);
                }
            }
        }
    }

    fn place_double_support(&mut self, piece: &Piece, i: i32, j: i32, k: i32) {
        let planks = if self.mesa {
            BlockFlags::DARK_OAK_PLANKS
        } else {
            BlockFlags::OAK_PLANKS
        };
        if self.get_block(piece, i, j, k).has(planks) {
            self.fill_pillar_down_or_chain_up(piece, i, j, k);
        }
        if self.get_block(piece, i + 2, j, k).has(planks) {
            self.fill_pillar_down_or_chain_up(piece, i + 2, j, k);
        }
    }

    /// `MineShaftCorridor.fillPillarDownOrChainUp`.
    fn fill_pillar_down_or_chain_up(&mut self, piece: &Piece, i: i32, j: i32, k: i32) {
        let mesa = self.mesa;
        let [x, l, z] = world_pos(piece, i, j, k);
        if !self.area.contains(x, l, z) {
            return;
        }
        let mut m = 1;
        let mut down = true;
        let mut up = true;
        while down || up {
            if down {
                let y = l - m;
                let state = self.world.block(x, y, z);
                let replaceable = state.replaceable_by_structures() && !state.has(BlockFlags::LAVA);
                if !replaceable && state.face_sturdy(Direction::Up) {
                    for fill in l - m + 1..l {
                        self.world.set(x, fill, z, Placed::Log { mesa });
                    }
                    return;
                }
                down = m <= 20 && replaceable && y > WORLD_MIN_Y + 1;
            }
            if up {
                let y = l + m;
                let state = self.world.block(x, y, z);
                let replaceable = state.replaceable_by_structures();
                if !replaceable
                    && state.has(BlockFlags::SUPPORT_CENTER_DOWN)
                    && !state.has(BlockFlags::FALLING)
                {
                    self.world.set(x, l + 1, z, Placed::Fence { mesa });
                    for fill in l + 2..l + m {
                        self.world.set(x, fill, z, Placed::Chain);
                    }
                    return;
                }
                up = m <= 50 && replaceable && y < WORLD_MAX_Y;
            }
            m += 1;
        }
    }

    /// `MineShaftCorridor.placeSupport`.
    fn place_support(&mut self, piece: &Piece, i: i32, j: i32, k: i32, l: i32, m: i32) {
        // isSupportingBox: every cell above the beam must be solid.
        if (i..=m).any(|x| self.get_block(piece, x, l + 1, k).is_air()) {
            return;
        }
        let planks = self.planks();
        let fence = Placed::Fence { mesa: self.mesa };
        self.generate_box(piece, [i, j, k, i, l - 1, k], fence);
        self.generate_box(piece, [m, j, k, m, l - 1, k], fence);
        if self.rng.next_int_bounded(4) == 0 {
            self.generate_box(piece, [i, l, k, i, l, k], planks);
            self.generate_box(piece, [m, l, k, m, l, k], planks);
        } else {
            self.generate_box(piece, [i, l, k, m, l, k], planks);
            self.maybe_generate_block(piece, 0.05, i + 1, l, k - 1, Placed::WallTorch);
            self.maybe_generate_block(piece, 0.05, i + 1, l, k + 1, Placed::WallTorch);
        }
    }

    fn maybe_place_cobweb(&mut self, piece: &Piece, f: f32, i: i32, j: i32, k: i32) {
        if self.is_interior(piece, i, j, k)
            && self.rng.next_float() < f
            && self.has_sturdy_neighbours(piece, i, j, k, 2)
        {
            self.place_block(piece, Placed::Cobweb, i, j, k);
        }
    }

    fn has_sturdy_neighbours(&self, piece: &Piece, i: i32, j: i32, k: i32, needed: i32) -> bool {
        let [x, y, z] = world_pos(piece, i, j, k);
        let mut count = 0;
        for direction in Direction::ALL {
            let [dx, dy, dz] = direction.step();
            let (nx, ny, nz) = (x + dx, y + dy, z + dz);
            if self.area.contains(nx, ny, nz)
                && self
                    .world
                    .block(nx, ny, nz)
                    .face_sturdy(direction.opposite())
            {
                count += 1;
                if count >= needed {
                    return true;
                }
            }
        }
        false
    }

    /// `MineShaftCorridor.createChest`: a rail with a chest minecart over solid ground.
    fn create_chest(&mut self, piece: &Piece, i: i32, j: i32, k: i32) {
        let [x, y, z] = world_pos(piece, i, j, k);
        if self.area.contains(x, y, z)
            && self.world.block(x, y, z).is_air()
            && !self.world.block(x, y - 1, z).is_air()
        {
            // The rail's shape and the minecart's loot seed take one boolean and one long.
            self.rng.next_boolean();
            self.place_block(piece, Placed::Rail, i, j, k);
            self.rng.next_long();
        }
    }

    /// `MineShaftPiece.isInInvalidLocation`.
    fn in_invalid_location(&mut self, piece: &Piece, index: usize) -> bool {
        let b = piece.bounds;
        let i = (b.min_x - 1).max(self.area.min_x);
        let j = (b.min_y - 1).max(self.area.min_y);
        let k = (b.min_z - 1).max(self.area.min_z);
        let l = (b.max_x + 1).min(self.area.max_x);
        let m = (b.max_y + 1).min(self.area.max_y);
        let n = (b.max_z + 1).min(self.area.max_z);
        #[expect(
            clippy::manual_midpoint,
            reason = "Java's int division of a sum truncates toward zero"
        )]
        let center = [(i + l) / 2, (j + m) / 2, (k + n) / 2];
        let biome = self.biomes.biome_at(center[0], center[1], center[2]);
        let skipped = self.blocking.contains(biome) || self.liquid_on_faces([i, j, k], [l, m, n]);
        self.verdicts.push(PieceVerdict {
            start: self.start,
            piece: index,
            skipped,
            biome,
            quart_biome: self
                .biomes
                .stored_biome(center[0] >> 2, center[1] >> 2, center[2] >> 2),
            center,
        });
        skipped
    }

    fn liquid_on_faces(&self, [i, j, k]: [i32; 3], [l, m, n]: [i32; 3]) -> bool {
        let liquid = |x: i32, y: i32, z: i32| self.world.block(x, y, z).is_liquid();
        (i..=l).any(|o| (k..=n).any(|p| liquid(o, j, p) || liquid(o, m, p)))
            || (i..=l).any(|o| (j..=m).any(|p| liquid(o, p, k) || liquid(o, p, n)))
            || (k..=n).any(|o| (j..=m).any(|p| liquid(i, p, o) || liquid(l, p, o)))
    }

    /// `MineShaftPiece.setPlanksBlock`.
    fn set_planks_block(&mut self, piece: &Piece, i: i32, j: i32, k: i32) {
        if self.is_interior(piece, i, j, k) {
            let [x, y, z] = world_pos(piece, i, j, k);
            if !self.world.block(x, y, z).face_sturdy(Direction::Up) {
                self.world.set(x, y, z, self.planks());
            }
        }
    }

    /// `StructurePiece.isInterior`: the cell above lies in the chunk and under the ocean floor.
    fn is_interior(&self, piece: &Piece, i: i32, j: i32, k: i32) -> bool {
        let [x, y, z] = world_pos(piece, i, j + 1, k);
        self.area.contains(x, y, z) && y < self.world.terrain.ocean_floor(x, z)
    }

    /// `StructurePiece.getBlock`: air outside the chunk's box.
    fn get_block(&self, piece: &Piece, i: i32, j: i32, k: i32) -> BlockFlags {
        let [x, y, z] = world_pos(piece, i, j, k);
        if self.area.contains(x, y, z) {
            self.world.block(x, y, z)
        } else {
            BlockFlags::AIR
        }
    }

    /// `MineShaftPiece.canBeReplaced`: the shaft does not overwrite its own wood.
    fn can_be_replaced(&self, piece: &Piece, i: i32, j: i32, k: i32) -> bool {
        let own = if self.mesa {
            BlockFlags::DARK_OAK_PLANKS | BlockFlags::DARK_OAK_LOG | BlockFlags::DARK_OAK_FENCE
        } else {
            BlockFlags::OAK_PLANKS | BlockFlags::OAK_LOG | BlockFlags::OAK_FENCE
        };
        self.get_block(piece, i, j, k).0 & (own.0 | BlockFlags::IRON_CHAIN.0) == 0
    }

    /// `StructurePiece.placeBlock`.
    fn place_block(&mut self, piece: &Piece, placed: Placed, i: i32, j: i32, k: i32) {
        let [x, y, z] = world_pos(piece, i, j, k);
        if self.area.contains(x, y, z) && self.can_be_replaced(piece, i, j, k) {
            self.world.set(x, y, z, placed);
        }
    }

    fn maybe_generate_block(
        &mut self,
        piece: &Piece,
        f: f32,
        i: i32,
        j: i32,
        k: i32,
        placed: Placed,
    ) {
        if self.rng.next_float() < f {
            self.place_block(piece, placed, i, j, k);
        }
    }

    /// `StructurePiece.generateBox` for a box filled with one block, `skipAir` false.
    fn generate_box(&mut self, piece: &Piece, b: [i32; 6], fill: Placed) {
        let [x0, y0, z0, x1, y1, z1] = b;
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    self.place_block(piece, fill, x, y, z);
                }
            }
        }
    }

    /// `StructurePiece.generateMaybeBox` with `skipAir` false; `blocks` is `[edge, inner]`.
    fn generate_maybe_box(
        &mut self,
        piece: &Piece,
        f: f32,
        b: [i32; 6],
        blocks: [Placed; 2],
        needs_interior: bool,
    ) {
        let [x0, y0, z0, x1, y1, z1] = b;
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if self.rng.next_float() <= f
                        && (!needs_interior || self.is_interior(piece, x, y, z))
                    {
                        let inner = y != y0 && y != y1 && x != x0 && x != x1 && z != z0 && z != z1;
                        self.place_block(piece, blocks[usize::from(inner)], x, y, z);
                    }
                }
            }
        }
    }

    /// `StructurePiece.generateUpperHalfSphere` with cave air and `skipAir` false.
    fn upper_half_sphere(&mut self, piece: &Piece, b: [i32; 6]) {
        let [x0, y0, z0, x1, y1, z1] = b;
        let f = (x1 - x0 + 1) as f32;
        let g = (y1 - y0 + 1) as f32;
        let h = (z1 - z0 + 1) as f32;
        let o = x0 as f32 + f / 2.0;
        let p = z0 as f32 + h / 2.0;
        for q in y0..=y1 {
            let r = (q - y0) as f32 / g;
            for s in x0..=x1 {
                let t = (s as f32 - o) / (f * 0.5);
                for u in z0..=z1 {
                    let v = (u as f32 - p) / (h * 0.5);
                    let w = t * t + r * r + v * v;
                    if w <= 1.05 {
                        self.place_block(piece, Placed::CaveAir, s, q, u);
                    }
                }
            }
        }
    }
}

/// `StructurePiece.getWorldPos`.
fn world_pos(piece: &Piece, i: i32, j: i32, k: i32) -> [i32; 3] {
    let b = piece.bounds;
    let Some(direction) = piece.orientation else {
        return [i, j, k];
    };
    let x = match direction {
        Direction::West => b.max_x - k,
        Direction::East => b.min_x + k,
        _ => b.min_x + i,
    };
    let z = match direction {
        Direction::North => b.max_z - k,
        Direction::South => b.min_z + k,
        _ => b.min_z + i,
    };
    [x, j + b.min_y, z]
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert2::{assert, check};

    #[test]
    fn written_blocks_carry_the_flags_the_game_reports() {
        check!(Placed::CaveAir.flags().0 == 1);
        check!(Placed::Planks { mesa: false }.flags().0 == 0x1FF0 | 1 << 14);
        check!(Placed::Log { mesa: false }.flags().0 == 0x1FF0 | 1 << 15);
        check!(Placed::Fence { mesa: false }.flags().0 == 32 | 4096 | 65536);
        check!(Placed::Chain.flags().0 == 32 | 4096 | 1 << 20);
        check!(Placed::Spawner.flags().0 == 0x1FE0 | 1 << 21);
        check!(Placed::Cobweb.flags().0 == 0);
    }

    #[test]
    fn chunk_reference_set_keeps_every_key_through_rehashes() {
        let mut set = LongSet::new();
        let keys: Vec<i64> = (0..60).map(|i| chunk_key(i * 3 - 40, 17 - i)).collect();
        for &key in &keys {
            set.add(key);
            set.add(key);
        }
        set.add(chunk_key(0, 0));
        let mut seen = set.iteration_order();
        check!(seen.len() == keys.len() + 1);
        check!(seen[0] == 0);
        seen.sort_unstable();
        let mut expected = keys;
        expected.push(0);
        expected.sort_unstable();
        assert!(seen == expected);
    }

    #[test]
    fn recorded_starts_are_structure_chunks_and_most_neighbours_are_not() {
        let placement = RandomSpread {
            spacing: 1,
            separation: 0,
            salt: 0,
            frequency: 0.004,
            method: FrequencyMethod::LegacyType3,
            spread: SpreadType::Linear,
        };
        let recorded = [
            (-6_658_595_330_333_916_993, -145, -50),
            (-6_658_595_330_333_916_993, -67, -33),
            (-6_658_595_330_333_916_993, -63, -31),
            (-4_954_506_045_297_993_960, -107, 39),
            (-4_954_506_045_297_993_960, -105, 43),
        ];
        for (seed, x, z) in recorded {
            assert!(is_structure_chunk(&placement, seed, x, z));
            let around = (-5..=5)
                .flat_map(|dx| (-5..=5).map(move |dz| (dx, dz)))
                .filter(|&(dx, dz)| is_structure_chunk(&placement, seed, x + dx, z + dz))
                .count();
            check!(around <= 3);
        }
    }
}
