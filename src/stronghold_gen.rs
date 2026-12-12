//! Stronghold layout generation (Minecraft 1.21.11) and portal room eye requirements.
//!
//! Ports `StrongholdStructure.generatePieces` and the piece selection, collision and child logic of
//! `StrongholdPieces`, plus the number of Xoroshiro draws each piece's `postProcess` consumes in a
//! chunk so the portal room's eye rolls can be located in that chunk's decoration stream.

use crate::rng::LegacyRandom;
use crate::stronghold::calculate_large_feature_seed;

const SEA_LEVEL: i32 = 63;
const MIN_Y: i32 = -64;
const START_Y: i32 = 64;
const MAX_DEPTH: i32 = 50;
const MAX_DISTANCE: i32 = 112;
const LOWEST_Y_POSITION: i32 = 10;

/// Draws consumed by `PortalRoom.postProcess` before its eye loop.
const PORTAL_ROOM_PRE_EYE_DRAWS: u32 = 760;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    North,
    East,
    South,
    West,
}

impl Direction {
    // Direction.Plane.HORIZONTAL order
    const HORIZONTAL: [Self; 4] = [Self::North, Self::East, Self::South, Self::West];

    /// `Direction.get2DDataValue`, the `O` field in saved piece data.
    pub fn data_2d(self) -> u8 {
        match self {
            Self::South => 0,
            Self::West => 1,
            Self::North => 2,
            Self::East => 3,
        }
    }

    fn is_z_axis(self) -> bool {
        matches!(self, Self::North | Self::South)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundingBox {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl BoundingBox {
    /// `BoundingBox.orientBox`.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors BoundingBox.orientBox's signature"
    )]
    fn orient(
        x: i32,
        y: i32,
        z: i32,
        xo: i32,
        yo: i32,
        zo: i32,
        w: i32,
        h: i32,
        d: i32,
        dir: Direction,
    ) -> Self {
        let (min_x, min_z, max_x, max_z) = match dir {
            Direction::South => (x + xo, z + zo, x + w - 1 + xo, z + d - 1 + zo),
            Direction::North => (x + xo, z - d + 1 + zo, x + w - 1 + xo, z + zo),
            Direction::West => (x - d + 1 + zo, z + xo, x + zo, z + w - 1 + xo),
            Direction::East => (x + zo, z + xo, x + d - 1 + zo, z + w - 1 + xo),
        };
        Self {
            min_x,
            min_y: y + yo,
            min_z,
            max_x,
            max_y: y + h - 1 + yo,
            max_z,
        }
    }

    #[inline]
    pub fn intersects(&self, o: &Self) -> bool {
        self.max_x >= o.min_x
            && self.min_x <= o.max_x
            && self.max_z >= o.min_z
            && self.min_z <= o.max_z
            && self.max_y >= o.min_y
            && self.min_y <= o.max_y
    }

    pub fn x_span(&self) -> i32 {
        self.max_x - self.min_x + 1
    }

    pub fn y_span(&self) -> i32 {
        self.max_y - self.min_y + 1
    }

    pub fn z_span(&self) -> i32 {
        self.max_z - self.min_z + 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmallDoor {
    Opening,
    WoodDoor,
    Grates,
    IronDoor,
}

impl SmallDoor {
    pub fn name(self) -> &'static str {
        match self {
            Self::Opening => "OPENING",
            Self::WoodDoor => "WOOD_DOOR",
            Self::Grates => "GRATES",
            Self::IronDoor => "IRON_DOOR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceKind {
    Start,
    Straight {
        left: bool,
        right: bool,
    },
    PrisonHall,
    LeftTurn,
    RightTurn,
    RoomCrossing {
        room_type: u8,
    },
    StraightStairsDown,
    StairsDown,
    FiveCrossing {
        left_low: bool,
        left_high: bool,
        right_low: bool,
        right_high: bool,
    },
    ChestCorridor,
    FillerCorridor {
        steps: i32,
    },
    Library {
        tall: bool,
    },
    PortalRoom,
}

impl PieceKind {
    /// Structure piece id as written to saved data.
    pub fn id(self) -> &'static str {
        match self {
            Self::Start => "minecraft:shstart",
            Self::Straight { .. } => "minecraft:shs",
            Self::PrisonHall => "minecraft:shph",
            Self::LeftTurn => "minecraft:shlt",
            Self::RightTurn => "minecraft:shrt",
            Self::RoomCrossing { .. } => "minecraft:shrc",
            Self::StraightStairsDown => "minecraft:shssd",
            Self::StairsDown => "minecraft:shsd",
            Self::FiveCrossing { .. } => "minecraft:sh5c",
            Self::ChestCorridor => "minecraft:shcc",
            Self::FillerCorridor { .. } => "minecraft:shfc",
            Self::Library { .. } => "minecraft:shli",
            Self::PortalRoom => "minecraft:shpr",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub kind: PieceKind,
    pub bb: BoundingBox,
    pub orientation: Direction,
    pub gen_depth: i32,
    pub entry_door: SmallDoor,
}

impl Piece {
    /// `StructurePiece.getWorldX/getWorldZ` for a piece-local (x, z).
    #[inline]
    pub fn world_xz(&self, x: i32, z: i32) -> (i32, i32) {
        let b = &self.bb;
        match self.orientation {
            Direction::North => (b.min_x + x, b.max_z - z),
            Direction::South => (b.min_x + x, b.min_z + z),
            Direction::West => (b.max_x - z, b.min_z + x),
            Direction::East => (b.min_x + z, b.min_z + x),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Stronghold {
    pub pieces: Vec<Piece>,
    pub portal_room: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Straight,
    PrisonHall,
    LeftTurn,
    RightTurn,
    RoomCrossing,
    StraightStairsDown,
    StairsDown,
    FiveCrossing,
    ChestCorridor,
    Library,
    PortalRoom,
}

// StrongholdPieces.java: STRONGHOLD_PIECE_WEIGHTS (class, weight, maxPlaceCount)
const WEIGHTS: [(Class, i32, i32); 11] = [
    (Class::Straight, 40, 0),
    (Class::PrisonHall, 5, 5),
    (Class::LeftTurn, 20, 0),
    (Class::RightTurn, 20, 0),
    (Class::RoomCrossing, 10, 6),
    (Class::StraightStairsDown, 5, 5),
    (Class::StairsDown, 5, 5),
    (Class::FiveCrossing, 5, 4),
    (Class::ChestCorridor, 5, 4),
    (Class::Library, 10, 2),
    (Class::PortalRoom, 20, 1),
];

/// Lanes per block of [`BoxIndex`]; a multiple of the widest vector the compiler targets.
const BLOCK_LANES: usize = 16;

/// A query box in [`BoxIndex`] coordinates.
#[derive(Clone, Copy)]
struct IndexBox {
    min_x: i16,
    max_x: i16,
    min_y: i16,
    max_y: i16,
    min_z: i16,
    max_z: i16,
}

/// `BLOCK_LANES` piece boxes in struct-of-arrays form, so one overlap test covers all of them.
#[derive(Clone, Copy)]
struct BoxBlock {
    min_x: [i16; BLOCK_LANES],
    max_x: [i16; BLOCK_LANES],
    min_y: [i16; BLOCK_LANES],
    max_y: [i16; BLOCK_LANES],
    min_z: [i16; BLOCK_LANES],
    max_z: [i16; BLOCK_LANES],
}

/// Unused lanes hold an inverted box that overlaps nothing.
const EMPTY_BLOCK: BoxBlock = BoxBlock {
    min_x: [i16::MAX; BLOCK_LANES],
    max_x: [i16::MIN; BLOCK_LANES],
    min_y: [i16::MAX; BLOCK_LANES],
    max_y: [i16::MIN; BLOCK_LANES],
    min_z: [i16::MAX; BLOCK_LANES],
    max_z: [i16::MIN; BLOCK_LANES],
};

impl BoxBlock {
    #[inline]
    fn lane_hit(&self, lane: usize, q: &IndexBox) -> bool {
        self.max_x[lane] >= q.min_x
            && self.min_x[lane] <= q.max_x
            && self.max_z[lane] >= q.min_z
            && self.min_z[lane] <= q.max_z
            && self.max_y[lane] >= q.min_y
            && self.min_y[lane] <= q.max_y
    }

    /// Branch-free over the lanes so the compiler vectorizes it.
    #[inline]
    fn any_hit(&self, q: &IndexBox) -> bool {
        let mut hit = 0u8;
        for lane in 0..BLOCK_LANES {
            hit |= u8::from(self.max_x[lane] >= q.min_x)
                & u8::from(self.min_x[lane] <= q.max_x)
                & u8::from(self.max_z[lane] >= q.min_z)
                & u8::from(self.min_z[lane] <= q.max_z)
                & u8::from(self.max_y[lane] >= q.min_y)
                & u8::from(self.min_y[lane] <= q.max_y);
        }
        hit != 0
    }
}

/// The generated pieces' boxes, for finding which earlier piece a new box collides with.
///
/// Coordinates are relative to the start piece so they fit 16 bits (doors stay within
/// `MAX_DISTANCE` of it); values are clamped, which cannot change an overlap between boxes that
/// close to the start.
struct BoxIndex {
    blocks: Vec<BoxBlock>,
    len: usize,
    origin_x: i32,
    origin_z: i32,
}

impl BoxIndex {
    fn new() -> Self {
        Self {
            blocks: Vec::with_capacity(16),
            len: 0,
            origin_x: 0,
            origin_z: 0,
        }
    }

    fn reset(&mut self, origin_x: i32, origin_z: i32) {
        self.blocks.clear();
        self.len = 0;
        self.origin_x = origin_x;
        self.origin_z = origin_z;
    }

    #[inline]
    fn narrow(value: i32) -> i16 {
        value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
    }

    #[inline]
    fn query(&self, bb: &BoundingBox) -> IndexBox {
        IndexBox {
            min_x: Self::narrow(bb.min_x - self.origin_x),
            max_x: Self::narrow(bb.max_x - self.origin_x),
            min_y: Self::narrow(bb.min_y),
            max_y: Self::narrow(bb.max_y),
            min_z: Self::narrow(bb.min_z - self.origin_z),
            max_z: Self::narrow(bb.max_z - self.origin_z),
        }
    }

    fn push(&mut self, bb: &BoundingBox) {
        let q = self.query(bb);
        let lane = self.len % BLOCK_LANES;
        if lane == 0 {
            self.blocks.push(EMPTY_BLOCK);
        }
        let Some(block) = self.blocks.last_mut() else {
            return;
        };
        block.min_x[lane] = q.min_x;
        block.max_x[lane] = q.max_x;
        block.min_y[lane] = q.min_y;
        block.max_y[lane] = q.max_y;
        block.min_z[lane] = q.min_z;
        block.max_z[lane] = q.max_z;
        self.len += 1;
    }

    /// Index of the first piece whose box overlaps `bb`.
    #[inline]
    fn first_collision(&self, bb: &BoundingBox) -> Option<usize> {
        let q = self.query(bb);
        let (n, block) = self
            .blocks
            .iter()
            .enumerate()
            .find(|(_, block)| block.any_hit(&q))?;
        (0..BLOCK_LANES)
            .find(|&lane| block.lane_hit(lane, &q))
            .map(|lane| n * BLOCK_LANES + lane)
    }

    #[inline]
    fn collides(&self, bb: &BoundingBox) -> bool {
        let q = self.query(bb);
        self.blocks.iter().any(|block| block.any_hit(&q))
    }
}

/// Distinct box shapes among the pieces, see [`Class::shape`].
const BOX_SHAPES: usize = 9;

/// Whether a piece's box fits at the door being filled; pieces with equal shapes share the answer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BoxFit {
    Unknown,
    Blocked,
    Full,
    /// A library whose box had to be shortened to 6 high.
    Short,
}

impl Class {
    /// Index of the (offset, size) tuple of this class's box in [`Generator::create`].
    fn shape(self) -> usize {
        match self {
            Self::Straight | Self::ChestCorridor => 0,
            Self::PrisonHall => 1,
            Self::LeftTurn | Self::RightTurn => 2,
            Self::RoomCrossing => 3,
            Self::StraightStairsDown => 4,
            Self::StairsDown => 5,
            Self::FiveCrossing => 6,
            Self::Library => 7,
            Self::PortalRoom => 8,
        }
    }
}

struct Generator {
    rng: LegacyRandom,
    pieces: Vec<Piece>,
    boxes: BoxIndex,
    box_fit: [BoxFit; BOX_SHAPES],
    /// Stop once the portal room exists; the pieces are then not moved below sea level.
    stop_at_portal_room: bool,
    pending: Vec<usize>,
    place_count: [i32; 11],
    current: Vec<usize>,
    previous: Option<usize>,
    imposed_five_crossing: bool,
    start_min_x: i32,
    start_min_z: i32,
    portal_room: Option<usize>,
}

impl Generator {
    fn new() -> Self {
        Self {
            rng: LegacyRandom::new(0),
            pieces: Vec::with_capacity(160),
            boxes: BoxIndex::new(),
            box_fit: [BoxFit::Unknown; BOX_SHAPES],
            stop_at_portal_room: false,
            pending: Vec::with_capacity(32),
            place_count: [0; 11],
            current: Vec::with_capacity(11),
            previous: None,
            imposed_five_crossing: false,
            start_min_x: 0,
            start_min_z: 0,
            portal_room: None,
        }
    }

    fn reset(&mut self, seed: i64) {
        self.rng.set_seed(seed);
        self.pieces.clear();
        self.pending.clear();
        self.place_count = [0; 11];
        self.current.clear();
        self.current.extend(0..WEIGHTS.len());
        self.previous = None;
        self.imposed_five_crossing = false;
        self.portal_room = None;
    }

    /// True when generation stops at the portal room and it has been placed.
    fn portal_room_reached(&self) -> bool {
        self.stop_at_portal_room && self.portal_room.is_some()
    }

    fn find_collision(&self, bb: &BoundingBox) -> Option<usize> {
        self.boxes.first_collision(bb)
    }

    fn add_piece(&mut self, piece: Piece) {
        if self.stop_at_portal_room && piece.kind == PieceKind::PortalRoom {
            self.portal_room = Some(self.pieces.len());
        }
        self.boxes.push(&piece.bb);
        self.pieces.push(piece);
    }

    fn random_small_door(&mut self) -> SmallDoor {
        // StrongholdPiece.randomSmallDoor
        match self.rng.next_int_bounded(5) {
            2 => SmallDoor::WoodDoor,
            3 => SmallDoor::Grates,
            4 => SmallDoor::IronDoor,
            _ => SmallDoor::Opening,
        }
    }

    fn do_place(&self, index: usize, depth: i32) -> bool {
        let (class, _, max) = WEIGHTS[index];
        let base = max == 0 || self.place_count[index] < max;
        base && match class {
            Class::Library => depth > 4,
            Class::PortalRoom => depth > 5,
            _ => true,
        }
    }

    fn is_valid(&self, index: usize) -> bool {
        let max = WEIGHTS[index].2;
        max == 0 || self.place_count[index] < max
    }

    // StrongholdPieces.java: findAndCreatePieceFactory and each piece's createPiece
    fn create(
        &mut self,
        class: Class,
        x: i32,
        y: i32,
        z: i32,
        dir: Direction,
        depth: i32,
    ) -> Option<Piece> {
        let (xo, yo, zo, w, h, d) = match class {
            Class::Straight | Class::ChestCorridor => (-1, -1, 0, 5, 5, 7),
            Class::PrisonHall => (-1, -1, 0, 9, 5, 11),
            Class::LeftTurn | Class::RightTurn => (-1, -1, 0, 5, 5, 5),
            Class::RoomCrossing => (-4, -1, 0, 11, 7, 11),
            Class::StraightStairsDown => (-1, -7, 0, 5, 11, 8),
            Class::StairsDown => (-1, -7, 0, 5, 11, 5),
            Class::FiveCrossing => (-4, -3, 0, 10, 9, 11),
            Class::Library => (-4, -1, 0, 14, 11, 15),
            Class::PortalRoom => (-4, -1, 0, 11, 8, 16),
        };

        // The boxes of one door never change until a piece is placed there, so a shape that was
        // blocked or fitted for an earlier class is not tested again.
        let shape = class.shape();
        if self.box_fit[shape] == BoxFit::Unknown {
            let full = BoundingBox::orient(x, y, z, xo, yo, zo, w, h, d, dir);
            self.box_fit[shape] = if self.is_ok_box(&full) {
                BoxFit::Full
            } else if class == Class::Library
                && self.is_ok_box(&BoundingBox::orient(x, y, z, xo, yo, zo, w, 6, d, dir))
            {
                BoxFit::Short
            } else {
                BoxFit::Blocked
            };
        }
        let bb = match self.box_fit[shape] {
            BoxFit::Full => BoundingBox::orient(x, y, z, xo, yo, zo, w, h, d, dir),
            BoxFit::Short => BoundingBox::orient(x, y, z, xo, yo, zo, w, 6, d, dir),
            BoxFit::Blocked | BoxFit::Unknown => return None,
        };

        let (kind, entry_door) = if class == Class::PortalRoom {
            (PieceKind::PortalRoom, SmallDoor::Opening)
        } else {
            let entry_door = self.random_small_door();
            let kind = match class {
                Class::Straight => PieceKind::Straight {
                    left: self.rng.next_int_bounded(2) == 0,
                    right: self.rng.next_int_bounded(2) == 0,
                },
                Class::PrisonHall => PieceKind::PrisonHall,
                Class::LeftTurn => PieceKind::LeftTurn,
                Class::RightTurn => PieceKind::RightTurn,
                Class::RoomCrossing => PieceKind::RoomCrossing {
                    room_type: self.rng.next_int_bounded(5) as u8,
                },
                Class::StraightStairsDown => PieceKind::StraightStairsDown,
                Class::StairsDown => PieceKind::StairsDown,
                Class::FiveCrossing => PieceKind::FiveCrossing {
                    left_low: self.rng.next_boolean(),
                    left_high: self.rng.next_boolean(),
                    right_low: self.rng.next_boolean(),
                    right_high: self.rng.next_int_bounded(3) > 0,
                },
                Class::ChestCorridor => PieceKind::ChestCorridor,
                Class::Library => PieceKind::Library {
                    tall: bb.y_span() > 6,
                },
                Class::PortalRoom => unreachable!(),
            };
            (kind, entry_door)
        };

        Some(Piece {
            kind,
            bb,
            orientation: dir,
            gen_depth: depth,
            entry_door,
        })
    }

    fn is_ok_box(&self, bb: &BoundingBox) -> bool {
        bb.min_y > LOWEST_Y_POSITION && !self.boxes.collides(bb)
    }

    // StrongholdPieces.java: FillerCorridor.findPieceBox
    fn find_filler_box(&self, x: i32, y: i32, z: i32, dir: Direction) -> Option<BoundingBox> {
        let bb = BoundingBox::orient(x, y, z, -1, -1, 0, 5, 5, 4, dir);
        let other = self.pieces[self.find_collision(&bb)?].bb;
        if other.min_y == bb.min_y {
            for m in [2, 1] {
                let probe = BoundingBox::orient(x, y, z, -1, -1, 0, 5, 5, m, dir);
                if !other.intersects(&probe) {
                    return Some(BoundingBox::orient(x, y, z, -1, -1, 0, 5, 5, m + 1, dir));
                }
            }
        }
        None
    }

    // StrongholdPieces.java: generatePieceFromSmallDoor
    fn generate_piece_from_small_door(
        &mut self,
        x: i32,
        y: i32,
        z: i32,
        dir: Direction,
        depth: i32,
    ) -> Option<Piece> {
        self.box_fit = [BoxFit::Unknown; BOX_SHAPES];

        // updatePieceWeight
        let mut any_pending = false;
        let mut total_weight = 0;
        for &i in &self.current {
            let (_, weight, max) = WEIGHTS[i];
            if max > 0 && self.place_count[i] < max {
                any_pending = true;
            }
            total_weight += weight;
        }
        if !any_pending {
            return None;
        }

        if self.imposed_five_crossing {
            self.imposed_five_crossing = false;
            if let Some(piece) = self.create(Class::FiveCrossing, x, y, z, dir, depth) {
                return Some(piece);
            }
        }

        for _ in 0..5 {
            let mut n = self.rng.next_int_bounded(total_weight);
            for pos in 0..self.current.len() {
                let index = self.current[pos];
                n -= WEIGHTS[index].1;
                if n < 0 {
                    if !self.do_place(index, depth) || self.previous == Some(index) {
                        break;
                    }
                    if let Some(piece) = self.create(WEIGHTS[index].0, x, y, z, dir, depth) {
                        self.place_count[index] += 1;
                        self.previous = Some(index);
                        if !self.is_valid(index) {
                            self.current.remove(pos);
                        }
                        return Some(piece);
                    }
                }
            }
        }

        let bb = self.find_filler_box(x, y, z, dir)?;
        (bb.min_y > 1).then(|| Piece {
            kind: PieceKind::FillerCorridor {
                steps: if dir.is_z_axis() {
                    bb.z_span()
                } else {
                    bb.x_span()
                },
            },
            bb,
            orientation: dir,
            gen_depth: depth,
            entry_door: SmallDoor::Opening,
        })
    }

    // StrongholdPieces.java: generateAndAddPiece
    fn generate_and_add_piece(&mut self, x: i32, y: i32, z: i32, dir: Direction, depth: i32) {
        if depth > MAX_DEPTH
            || (x - self.start_min_x).abs() > MAX_DISTANCE
            || (z - self.start_min_z).abs() > MAX_DISTANCE
        {
            return;
        }
        if let Some(piece) = self.generate_piece_from_small_door(x, y, z, dir, depth + 1) {
            self.pending.push(self.pieces.len());
            self.add_piece(piece);
        }
    }

    // StrongholdPiece.generateSmallDoorChildForward
    fn child_forward(&mut self, p: &Piece, i: i32, j: i32) {
        let b = &p.bb;
        let (x, z) = match p.orientation {
            Direction::North => (b.min_x + i, b.min_z - 1),
            Direction::South => (b.min_x + i, b.max_z + 1),
            Direction::West => (b.min_x - 1, b.min_z + i),
            Direction::East => (b.max_x + 1, b.min_z + i),
        };
        self.generate_and_add_piece(x, b.min_y + j, z, p.orientation, p.gen_depth);
    }

    // StrongholdPiece.generateSmallDoorChildLeft
    fn child_left(&mut self, p: &Piece, i: i32, j: i32) {
        let b = &p.bb;
        let (x, z, dir) = match p.orientation {
            Direction::North | Direction::South => (b.min_x - 1, b.min_z + j, Direction::West),
            Direction::West | Direction::East => (b.min_x + j, b.min_z - 1, Direction::North),
        };
        self.generate_and_add_piece(x, b.min_y + i, z, dir, p.gen_depth);
    }

    // StrongholdPiece.generateSmallDoorChildRight
    fn child_right(&mut self, p: &Piece, i: i32, j: i32) {
        let b = &p.bb;
        let (x, z, dir) = match p.orientation {
            Direction::North | Direction::South => (b.max_x + 1, b.min_z + j, Direction::East),
            Direction::West | Direction::East => (b.min_x + j, b.max_z + 1, Direction::South),
        };
        self.generate_and_add_piece(x, b.min_y + i, z, dir, p.gen_depth);
    }

    // StrongholdPieces.java: addChildren of each piece
    fn add_children(&mut self, index: usize) {
        let p = self.pieces[index];
        match p.kind {
            PieceKind::Start => {
                self.imposed_five_crossing = true;
                self.child_forward(&p, 1, 1);
            }
            PieceKind::StairsDown
            | PieceKind::PrisonHall
            | PieceKind::ChestCorridor
            | PieceKind::StraightStairsDown => self.child_forward(&p, 1, 1),
            PieceKind::Straight { left, right } => {
                self.child_forward(&p, 1, 1);
                if left {
                    self.child_left(&p, 1, 2);
                }
                if right {
                    self.child_right(&p, 1, 2);
                }
            }
            PieceKind::LeftTurn => {
                if matches!(p.orientation, Direction::North | Direction::East) {
                    self.child_left(&p, 1, 1);
                } else {
                    self.child_right(&p, 1, 1);
                }
            }
            PieceKind::RightTurn => {
                if matches!(p.orientation, Direction::North | Direction::East) {
                    self.child_right(&p, 1, 1);
                } else {
                    self.child_left(&p, 1, 1);
                }
            }
            PieceKind::RoomCrossing { .. } => {
                self.child_forward(&p, 4, 1);
                self.child_left(&p, 1, 4);
                self.child_right(&p, 1, 4);
            }
            PieceKind::FiveCrossing {
                left_low,
                left_high,
                right_low,
                right_high,
            } => {
                let (mut i, mut j) = (3, 5);
                if matches!(p.orientation, Direction::West | Direction::North) {
                    i = 8 - i;
                    j = 8 - j;
                }
                self.child_forward(&p, 5, 1);
                if left_low {
                    self.child_left(&p, i, 1);
                }
                if left_high {
                    self.child_left(&p, j, 7);
                }
                if right_low {
                    self.child_right(&p, i, 1);
                }
                if right_high {
                    self.child_right(&p, j, 7);
                }
            }
            PieceKind::PortalRoom => self.portal_room = Some(index),
            PieceKind::FillerCorridor { .. } | PieceKind::Library { .. } => {}
        }
    }

    // StrongholdStructure.java: generatePieces loop body
    fn attempt(&mut self, seed: i64, chunk_x: i32, chunk_z: i32) -> bool {
        self.reset(seed);

        // StartPiece: random direction, then StairsDown(source) with fixed y
        let dir = Direction::HORIZONTAL[self.rng.next_int_bounded(4) as usize];
        let x = chunk_x * 16 + 2;
        let z = chunk_z * 16 + 2;
        let start = Piece {
            kind: PieceKind::Start,
            bb: BoundingBox {
                min_x: x,
                min_y: START_Y,
                min_z: z,
                max_x: x + 4,
                max_y: START_Y + 10,
                max_z: z + 4,
            },
            orientation: dir,
            gen_depth: 0,
            entry_door: SmallDoor::Opening,
        };
        self.start_min_x = x;
        self.start_min_z = z;
        self.boxes.reset(x, z);
        self.add_piece(start);
        self.add_children(0);

        while !self.pending.is_empty() && !self.portal_room_reached() {
            let j = self.rng.next_int_bounded(self.pending.len() as i32) as usize;
            let index = self.pending.remove(j);
            self.add_children(index);
        }

        if !self.stop_at_portal_room {
            self.move_below_sea_level();
        }
        self.portal_room.is_some()
    }

    // StructurePiecesBuilder.moveBelowSeaLevel(seaLevel, minY, random, 10)
    fn move_below_sea_level(&mut self) {
        let min_y = self.pieces.iter().map(|p| p.bb.min_y).min().unwrap_or(0);
        let max_y = self.pieces.iter().map(|p| p.bb.max_y).max().unwrap_or(0);
        let limit = SEA_LEVEL - LOWEST_Y_POSITION;
        let mut m = (max_y - min_y + 1) + MIN_Y + 1;
        if m < limit {
            m += self.rng.next_int_bounded(limit - m);
        }
        let shift = m - max_y;
        for p in &mut self.pieces {
            p.bb.min_y += shift;
            p.bb.max_y += shift;
        }
    }
}

/// Generates the stronghold whose start chunk is `(chunk_x, chunk_z)`.
///
/// `chunk_x`/`chunk_z` are the biome-adjusted start chunk. Retries with `world_seed + i` until a
/// portal room is placed, exactly like the game.
pub fn generate_stronghold(world_seed: i64, chunk_x: i32, chunk_z: i32) -> Stronghold {
    let mut generator = Generator::new();
    let mut attempt = 0i64;
    loop {
        let seed = calculate_large_feature_seed(world_seed.wrapping_add(attempt), chunk_x, chunk_z);
        attempt += 1;
        if generator.attempt(seed, chunk_x, chunk_z)
            && let Some(portal_room) = generator.portal_room
        {
            return Stronghold {
                pieces: generator.pieces,
                portal_room,
            };
        }
    }
}

/// The stronghold up to and including its portal room, without the final move below sea level.
///
/// Every piece after the portal room is dropped and the pieces keep their pre-shift y, so only
/// x, z and the box spans are meaningful. That is all [`portal_eye_requirements`] reads, and it
/// is a fraction of the work of [`generate_stronghold`] because the portal room is placed early.
pub fn generate_stronghold_prefix(world_seed: i64, chunk_x: i32, chunk_z: i32) -> Stronghold {
    let mut generator = Generator::new();
    generator.stop_at_portal_room = true;
    let mut attempt = 0i64;
    loop {
        let seed = calculate_large_feature_seed(world_seed.wrapping_add(attempt), chunk_x, chunk_z);
        attempt += 1;
        if generator.attempt(seed, chunk_x, chunk_z)
            && let Some(portal_room) = generator.portal_room
        {
            generator.pieces.truncate(portal_room + 1);
            return Stronghold {
                pieces: generator.pieces,
                portal_room,
            };
        }
    }
}

/// Local (x, y, z) of the 12 portal frames, indexed by eye roll order.
///
/// StrongholdPieces.java: PortalRoom.postProcess placeBlock calls after the eye loop.
const PORTAL_FRAME_LOCAL: [(i32, i32, i32); 12] = [
    (4, 3, 8),
    (5, 3, 8),
    (6, 3, 8),
    (4, 3, 12),
    (5, 3, 12),
    (6, 3, 12),
    (3, 3, 9),
    (3, 3, 10),
    (3, 3, 11),
    (7, 3, 9),
    (7, 3, 10),
    (7, 3, 11),
];

/// World positions of the portal frames, indexed by eye roll order.
pub fn portal_frame_positions(portal_room: &Piece) -> [(i32, i32, i32); 12] {
    PORTAL_FRAME_LOCAL.map(|(x, y, z)| {
        let (wx, wz) = portal_room.world_xz(x, z);
        (wx, portal_room.bb.min_y + y, wz)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkEyeReq {
    pub chunk_x: i32,
    pub chunk_z: i32,
    /// Draws consumed in this chunk's stream before the portal room's first eye roll.
    pub draw_offset: u32,
    /// Bit `l` is set when eye roll `l` belongs to a frame inside this chunk.
    pub eye_mask: u16,
}

/// Blocks of the world box `b` inside the chunk's 16x16 column.
fn blocks_in_chunk(b: &BoundingBox, cx: i32, cz: i32) -> u32 {
    let dx = b.max_x.min(cx * 16 + 15) - b.min_x.max(cx * 16) + 1;
    let dz = b.max_z.min(cz * 16 + 15) - b.min_z.max(cz * 16) + 1;
    if dx <= 0 || dz <= 0 || b.max_y < b.min_y {
        return 0;
    }
    (dx * dz * (b.max_y - b.min_y + 1)) as u32
}

/// Surface blocks of `b` inside the chunk column (blocks drawn by a `skipAir = true` selector box,
/// assuming every surface block in the chunk is solid terrain).
fn shell_in_chunk(b: &BoundingBox, cx: i32, cz: i32) -> u32 {
    let inner = BoundingBox {
        min_x: b.min_x + 1,
        min_y: b.min_y + 1,
        min_z: b.min_z + 1,
        max_x: b.max_x - 1,
        max_y: b.max_y - 1,
        max_z: b.max_z - 1,
    };
    blocks_in_chunk(b, cx, cz) - blocks_in_chunk(&inner, cx, cz)
}

fn in_chunk(piece: &Piece, x: i32, z: i32, cx: i32, cz: i32) -> bool {
    let (wx, wz) = piece.world_xz(x, z);
    wx >> 4 == cx && wz >> 4 == cz
}

/// Xoroshiro draws consumed by `piece.postProcess` while decorating chunk `(cx, cz)`.
///
/// Assumes the piece intersects the chunk. Selector boxes with `skipAir = true` only draw for
/// non-air surface blocks inside the chunk (outside blocks read as air); that is geometry-only
/// when the surface is solid terrain, and is an upper bound when caves cut the shell.
fn post_process_draws(piece: &Piece, cx: i32, cz: i32) -> u32 {
    // StrongholdPieces.java: each postProcess; the outer generateBox always spans the whole piece
    let shell = shell_in_chunk(&piece.bb, cx, cz);
    // createChest draws one nextLong, which is two Xoroshiro draws, only inside the chunk
    let chest = |x, z| -> u32 { if in_chunk(piece, x, z, cx, cz) { 2 } else { 0 } };
    match piece.kind {
        PieceKind::Start
        | PieceKind::StairsDown
        | PieceKind::StraightStairsDown
        | PieceKind::LeftTurn
        | PieceKind::RightTurn => shell,
        PieceKind::FillerCorridor { .. } => 0,
        PieceKind::Straight { .. } => shell + 4,
        PieceKind::PrisonHall => shell + 12,
        PieceKind::FiveCrossing { .. } => shell + 109,
        PieceKind::RoomCrossing { room_type } => {
            shell + if room_type == 2 { chest(3, 8) } else { 0 }
        }
        PieceKind::ChestCorridor => shell + chest(3, 3),
        PieceKind::Library { tall } => {
            // generateMaybeBox over (2,1,1)-(11,4,13) rolls nextFloat for every block
            let mut draws = shell + 10 * 4 * 13 + chest(3, 5);
            if tall {
                draws += chest(12, 1);
            }
            draws
        }
        PieceKind::PortalRoom => PORTAL_ROOM_PRE_EYE_DRAWS,
    }
}

/// Eye roll requirements for every chunk the portal room intersects.
///
/// `eye_mask` is zero for chunks that hold none of the 12 frames.
pub fn portal_eye_requirements(stronghold: &Stronghold) -> Vec<ChunkEyeReq> {
    let room = &stronghold.pieces[stronghold.portal_room];
    let frames = portal_frame_positions(room);
    let earlier = &stronghold.pieces[..stronghold.portal_room];

    let mut reqs = Vec::new();
    for cx in (room.bb.min_x >> 4)..=(room.bb.max_x >> 4) {
        for cz in (room.bb.min_z >> 4)..=(room.bb.max_z >> 4) {
            let column = BoundingBox {
                min_x: cx * 16,
                min_y: i32::MIN,
                min_z: cz * 16,
                max_x: cx * 16 + 15,
                max_y: i32::MAX,
                max_z: cz * 16 + 15,
            };
            let draw_offset = earlier
                .iter()
                .filter(|p| p.bb.intersects(&column))
                .map(|p| post_process_draws(p, cx, cz))
                .sum::<u32>()
                + PORTAL_ROOM_PRE_EYE_DRAWS;
            let eye_mask = frames
                .iter()
                .enumerate()
                .filter(|&(_, &(x, _, z))| x >> 4 == cx && z >> 4 == cz)
                .fold(0u16, |mask, (l, _)| mask | (1 << l));
            reqs.push(ChunkEyeReq {
                chunk_x: cx,
                chunk_z: cz,
                draw_offset,
                eye_mask,
            });
        }
    }
    reqs
}
