//! Underground structures that rewrite a chunk's cells ahead of the stronghold's decoration.
//!
//! Each structure answers which cells it rewrites in a chunk. Placement is computed from the
//! world seed alone; what a piece reads from the terrain it decorates (liquids, air, sturdy
//! faces, the ocean-floor heightmap) comes from a caller-supplied [`Terrain`].

pub mod data;
pub mod jigsaw;
pub mod mineshaft;
mod nbt;
pub mod trial_chambers;
pub mod zoom;

use std::ops::BitOr;

/// `net.minecraft.core.Direction`, in the game's declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Direction {
    /// `Direction.values()`.
    pub const ALL: [Self; 6] = [
        Self::Down,
        Self::Up,
        Self::North,
        Self::South,
        Self::West,
        Self::East,
    ];

    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Down => Self::Up,
            Self::Up => Self::Down,
            Self::North => Self::South,
            Self::South => Self::North,
            Self::West => Self::East,
            Self::East => Self::West,
        }
    }

    /// The unit step of the direction as `[x, y, z]`.
    pub const fn step(self) -> [i32; 3] {
        match self {
            Self::Down => [0, -1, 0],
            Self::Up => [0, 1, 0],
            Self::North => [0, 0, -1],
            Self::South => [0, 0, 1],
            Self::West => [-1, 0, 0],
            Self::East => [1, 0, 0],
        }
    }

    pub const fn is_z_axis(self) -> bool {
        matches!(self, Self::North | Self::South)
    }

    /// Name as the game prints it, for fixtures.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::North => "north",
            Self::South => "south",
            Self::West => "west",
            Self::East => "east",
        }
    }
}

/// `net.minecraft.world.level.levelgen.structure.BoundingBox`: inclusive on both ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoundingBox {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl BoundingBox {
    pub const fn new(
        min_x: i32,
        min_y: i32,
        min_z: i32,
        max_x: i32,
        max_y: i32,
        max_z: i32,
    ) -> Self {
        Self {
            min_x,
            min_y,
            min_z,
            max_x,
            max_y,
            max_z,
        }
    }

    #[inline]
    pub const fn intersects(&self, other: &Self) -> bool {
        self.max_x >= other.min_x
            && self.min_x <= other.max_x
            && self.max_z >= other.min_z
            && self.min_z <= other.max_z
            && self.max_y >= other.min_y
            && self.min_y <= other.max_y
    }

    /// `intersects(int, int, int, int)`: the horizontal footprint only.
    #[inline]
    pub const fn intersects_xz(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> bool {
        self.max_x >= min_x && self.min_x <= max_x && self.max_z >= min_z && self.min_z <= max_z
    }

    #[inline]
    pub const fn contains(&self, x: i32, y: i32, z: i32) -> bool {
        x >= self.min_x
            && x <= self.max_x
            && z >= self.min_z
            && z <= self.max_z
            && y >= self.min_y
            && y <= self.max_y
    }

    #[must_use]
    pub const fn moved(&self, dx: i32, dy: i32, dz: i32) -> Self {
        Self::new(
            self.min_x + dx,
            self.min_y + dy,
            self.min_z + dz,
            self.max_x + dx,
            self.max_y + dy,
            self.max_z + dz,
        )
    }

    pub const fn x_span(&self) -> i32 {
        self.max_x - self.min_x + 1
    }

    pub const fn y_span(&self) -> i32 {
        self.max_y - self.min_y + 1
    }

    pub const fn z_span(&self) -> i32 {
        self.max_z - self.min_z + 1
    }

    /// `BoundingBox.getCenter`.
    pub const fn center(&self) -> [i32; 3] {
        [
            self.min_x + (self.max_x - self.min_x + 1) / 2,
            self.min_y + (self.max_y - self.min_y + 1) / 2,
            self.min_z + (self.max_z - self.min_z + 1) / 2,
        ]
    }

    /// The smallest box holding both.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        Self::new(
            self.min_x.min(other.min_x),
            self.min_y.min(other.min_y),
            self.min_z.min(other.min_z),
            self.max_x.max(other.max_x),
            self.max_y.max(other.max_y),
            self.max_z.max(other.max_z),
        )
    }
}

/// What a decorating structure needs to know about one block state, as a bit set.
///
/// The bits are shared with the draw oracle's fixtures (`MineshaftHooks.flags`), which computes
/// them from the game's own block state methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BlockFlags(pub u32);

impl BlockFlags {
    /// `isAir()`: air, cave air and void air.
    pub const AIR: Self = Self(1);
    /// `liquid()`: water and lava.
    pub const LIQUID: Self = Self(1 << 1);
    pub const LAVA: Self = Self(1 << 2);
    /// An instance of `FallingBlock`.
    pub const FALLING: Self = Self(1 << 3);
    /// `isSolidRender()`.
    pub const SOLID_RENDER: Self = Self(1 << 4);
    /// `blocksMotion()`, the ocean-floor heightmap's test.
    pub const BLOCKS_MOTION: Self = Self(1 << 5);
    /// `isFaceSturdy` for up, down, north, south, east, west.
    const STURDY_FIRST: u32 = 1 << 6;
    /// `Block.canSupportCenter(DOWN)`.
    pub const SUPPORT_CENTER_DOWN: Self = Self(1 << 12);
    /// Glow lichen, seagrass and tall seagrass.
    pub const REPLACEABLE_PLANT: Self = Self(1 << 13);
    pub const OAK_PLANKS: Self = Self(1 << 14);
    pub const OAK_LOG: Self = Self(1 << 15);
    pub const OAK_FENCE: Self = Self(1 << 16);
    pub const DARK_OAK_PLANKS: Self = Self(1 << 17);
    pub const DARK_OAK_LOG: Self = Self(1 << 18);
    pub const DARK_OAK_FENCE: Self = Self(1 << 19);
    pub const IRON_CHAIN: Self = Self(1 << 20);
    /// In the block tag `features_cannot_replace` (bedrock, spawners, chests, vaults, ...).
    pub const FEATURES_CANNOT_REPLACE: Self = Self(1 << 21);

    pub const NONE: Self = Self(0);

    /// All six faces sturdy.
    pub const FULL_FACES: Self = Self(0b11_1111 << 6);

    #[inline]
    pub const fn has(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    #[inline]
    pub const fn is_air(self) -> bool {
        self.has(Self::AIR)
    }

    #[inline]
    pub const fn is_liquid(self) -> bool {
        self.has(Self::LIQUID)
    }

    /// `isFaceSturdy(.., direction)`; the game orders the bits up, down, north, south, east, west.
    #[inline]
    pub const fn face_sturdy(self, direction: Direction) -> bool {
        let bit = match direction {
            Direction::Up => 0,
            Direction::Down => 1,
            Direction::North => 2,
            Direction::South => 3,
            Direction::East => 4,
            Direction::West => 5,
        };
        self.0 & (Self::STURDY_FIRST << bit) != 0
    }

    /// `StructurePiece.isReplaceableByStructures`.
    #[inline]
    pub const fn replaceable_by_structures(self) -> bool {
        self.0 & (Self::AIR.0 | Self::LIQUID.0 | Self::REPLACEABLE_PLANT.0) != 0
    }
}

impl BitOr for BlockFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// The terrain a structure decorates: the chunk's blocks right before the structure places.
///
/// That is the carver output plus everything decoration wrote into the chunk earlier: features
/// of steps 0 to 2 (lakes, local modifications), structures of the same step that run first, and
/// features of neighbouring chunks that were decorated before this one and reached over the
/// border. Only cells inside the chunk's columns are asked for, at heights -64 to 319.
pub trait Terrain {
    /// The block at a position of the chunk.
    fn block(&self, x: i32, y: i32, z: i32) -> BlockFlags;

    /// `OCEAN_FLOOR_WG` as `WorldGenRegion.getHeight` reports it: one above the highest block
    /// that blocks motion in the chunk as the carvers left it (later writes, trees included, do
    /// not move it), so a trusted carver-end cell state is enough to derive it.
    fn ocean_floor(&self, x: i32, z: i32) -> i32;
}
