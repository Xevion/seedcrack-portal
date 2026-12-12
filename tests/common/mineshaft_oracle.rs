//! Reads the draw oracle's mineshaft dump (`MineshaftHooks`) and compares the port with it.
//!
//! Shared by `tests/mineshaft_oracle.rs` (a few recorded chunks) and
//! `examples/mineshaft_compare.rs` (a whole dump). Every chunk is replayed from the blocks and
//! heightmap the game held right before its first mineshaft placement.

#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "shared test support: fail loudly on bad fixtures"
)]

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};

use seedcrack::rng::Xoroshiro128PlusPlus;
use seedcrack::stronghold::ChunkPos;
use seedcrack::structures::mineshaft::{MineshaftStart, Mineshafts, PieceKind};
use seedcrack::structures::{BlockFlags, BoundingBox, Terrain};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum Record {
    #[serde(rename = "start")]
    Start(StartRec),
    #[serde(rename = "place")]
    Place(Box<Place>),
    #[serde(rename = "candidate")]
    Candidate(Candidate),
}

/// A chunk the game generated starts for, and which structure came out valid.
#[derive(Debug, Deserialize)]
pub struct Candidate {
    pub seed: i64,
    pub cx: i32,
    pub cz: i32,
    pub normal: bool,
    pub mesa: bool,
}

#[derive(Debug, Deserialize)]
pub struct PaletteEntry {
    pub n: String,
    pub f: u32,
}

/// One start's placement in one chunk: the chunk before it, and what changed.
#[derive(Debug, Deserialize)]
pub struct Place {
    pub seed: i64,
    pub cx: i32,
    pub cz: i32,
    pub sx: i32,
    pub sz: i32,
    pub index: i32,
    pub step: i32,
    pub order: i32,
    pub rng: [i64; 2],
    pub rng_end: [i64; 2],
    pub spiders_placed: Vec<usize>,
    pub y_lo: i32,
    pub y_hi: i32,
    pub palette: Vec<PaletteEntry>,
    /// Alternating palette index and run length, column by column (z, then x), bottom up.
    pub pre: Vec<u32>,
    /// x, y, z and palette index of every cell the placement changed.
    pub diff: Vec<i32>,
    pub hm_pre: Vec<i32>,
    pub hm_post: Vec<i32>,
    /// Per piece the game's invalid-location check ran for: index, 1 if skipped, biome looked up.
    #[serde(default)]
    pub checked: Vec<(usize, i32, String, String, i32, i32, i32)>,
    /// Cells whose state when the carvers finished differs from the state right before the
    /// placement (only recorded for a chunk's first placement), with the carver-time palette id.
    #[serde(default)]
    pub carved_diff: Option<Vec<i32>>,
    #[serde(default)]
    pub watched_changed: Vec<i32>,
    #[serde(default)]
    pub watched_cells: usize,
}

#[derive(Debug, Deserialize)]
pub struct PieceRec {
    pub id: String,
    pub bb: [i32; 6],
    pub o: String,
    pub gd: i32,
    #[serde(rename = "hasRails")]
    pub has_rails: Option<bool>,
    #[serde(rename = "spiderCorridor")]
    pub spider: Option<bool>,
    #[serde(rename = "numSections")]
    pub sections: Option<i32>,
    #[serde(rename = "isTwoFloored")]
    pub two_floored: Option<bool>,
    pub entrances: Option<Vec<i32>>,
}

#[derive(Debug, Deserialize)]
pub struct StartRec {
    pub seed: i64,
    pub sx: i32,
    pub sz: i32,
    pub structure: String,
    pub pieces: Vec<PieceRec>,
    pub surface_height: Option<i32>,
}

impl StartRec {
    pub fn bounds(&self) -> BoundingBox {
        self.pieces
            .iter()
            .map(|piece| {
                let b = piece.bb;
                BoundingBox::new(b[0], b[1], b[2], b[3], b[4], b[5])
            })
            .reduce(|a, b| a.union(&b))
            .expect("start with pieces")
    }
}

const STONE: BlockFlags = BlockFlags(8176);

/// A section that holds only air reads back as plain air, so cave air written there is
/// indistinguishable from air once stored; the two are the same cell state for every reader.
fn canonical(name: &str) -> &str {
    if name == "minecraft:cave_air" {
        "minecraft:air"
    } else {
        name
    }
}

/// The chunk as recorded: palette-indexed cells in a y window, and the heightmap.
pub struct Snapshot {
    y_lo: i32,
    y_hi: i32,
    chunk: ChunkPos,
    cells: Vec<u16>,
    flags: Vec<BlockFlags>,
    pub names: Vec<String>,
    floor: Vec<i32>,
    /// Reads outside the recorded window, answered as stone.
    pub outside: Cell<u32>,
}

impl Snapshot {
    pub fn from_place(place: &Place) -> Self {
        let height = (place.y_hi - place.y_lo + 1) as usize;
        let mut cells = Vec::with_capacity(256 * height);
        for run in place.pre.as_chunks::<2>().0 {
            cells.extend(std::iter::repeat_n(run[0] as u16, run[1] as usize));
        }
        assert!(cells.len() == 256 * height, "run lengths cover the window");
        Self {
            y_lo: place.y_lo,
            y_hi: place.y_hi,
            chunk: ChunkPos::new(place.cx, place.cz),
            cells,
            flags: place.palette.iter().map(|e| BlockFlags(e.f)).collect(),
            names: place.palette.iter().map(|e| e.n.clone()).collect(),
            floor: place.hm_pre.clone(),
            outside: Cell::new(0),
        }
    }

    /// The chunk as the carvers left it: the recorded state with the later writes reverted.
    pub fn carved_from_place(place: &Place) -> Option<Self> {
        let diff = place.carved_diff.as_ref()?;
        let mut snapshot = Self::from_place(place);
        for cell in diff.as_chunks::<4>().0 {
            let index = snapshot.index(cell[0], cell[1], cell[2])?;
            snapshot.cells[index] = cell[3] as u16;
        }
        Some(snapshot)
    }

    fn index(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        assert!(
            x >> 4 == self.chunk.x && z >> 4 == self.chunk.z,
            "read outside the chunk"
        );
        (y >= self.y_lo && y <= self.y_hi).then(|| {
            (((z & 15) * 16 + (x & 15)) * (self.y_hi - self.y_lo + 1) + (y - self.y_lo)) as usize
        })
    }

    pub fn name(&self, x: i32, y: i32, z: i32) -> &str {
        self.index(x, y, z)
            .map_or("outside", |i| &self.names[usize::from(self.cells[i])])
    }
}

impl Terrain for Snapshot {
    fn block(&self, x: i32, y: i32, z: i32) -> BlockFlags {
        self.index(x, y, z).map_or_else(
            || {
                self.outside.set(self.outside.get() + 1);
                STONE
            },
            |i| self.flags[usize::from(self.cells[i])],
        )
    }

    fn ocean_floor(&self, x: i32, z: i32) -> i32 {
        self.floor[((z & 15) * 16 + (x & 15)) as usize]
    }
}

/// Everything a dump says about one world seed.
#[derive(Default)]
pub struct SeedDump {
    pub starts: Vec<StartRec>,
    pub candidates: Vec<Candidate>,
    pub chunks: BTreeMap<(i32, i32), Vec<Place>>,
}

pub fn parse_dump(lines: impl Iterator<Item = String>) -> BTreeMap<i64, SeedDump> {
    let mut seeds: BTreeMap<i64, SeedDump> = BTreeMap::new();
    for line in lines {
        match serde_json::from_str::<Record>(&line).expect("dump line") {
            Record::Start(start) => seeds.entry(start.seed).or_default().starts.push(start),
            Record::Candidate(candidate) => seeds
                .entry(candidate.seed)
                .or_default()
                .candidates
                .push(candidate),
            Record::Place(place) => seeds
                .entry(place.seed)
                .or_default()
                .chunks
                .entry((place.cx, place.cz))
                .or_default()
                .push(*place),
        }
    }
    for dump in seeds.values_mut() {
        for places in dump.chunks.values_mut() {
            places.sort_by_key(|place| place.order);
        }
    }
    seeds
}

/// How a layout differs from the game's, empty when equal.
pub fn layout_diff(start: &MineshaftStart, record: &StartRec) -> Vec<String> {
    let mut out = Vec::new();
    if start.pieces.len() != record.pieces.len() {
        out.push(format!(
            "{} pieces, game has {}",
            start.pieces.len(),
            record.pieces.len()
        ));
    }
    for (index, (piece, rec)) in start.pieces.iter().zip(&record.pieces).enumerate() {
        let b = piece.bounds;
        let bounds = [b.min_x, b.min_y, b.min_z, b.max_x, b.max_y, b.max_z];
        let orientation = piece.orientation.map_or("none", |d| d.name());
        let (id, rails, spider, sections, floors, entrances) = match &piece.kind {
            PieceKind::Room { entrances } => (
                "minecraft:msroom",
                None,
                None,
                None,
                None,
                Some(
                    entrances
                        .iter()
                        .flat_map(|e| [e.min_x, e.min_y, e.min_z, e.max_x, e.max_y, e.max_z])
                        .collect::<Vec<_>>(),
                ),
            ),
            PieceKind::Corridor {
                has_rails,
                spider,
                sections,
            } => (
                "minecraft:mscorridor",
                Some(*has_rails),
                Some(*spider),
                Some(*sections),
                None,
                None,
            ),
            PieceKind::Crossing { two_floored, .. } => (
                "minecraft:mscrossing",
                None,
                None,
                None,
                Some(*two_floored),
                None,
            ),
            PieceKind::Stairs => ("minecraft:msstairs", None, None, None, None, None),
        };
        let same = id == rec.id
            && bounds == rec.bb
            && orientation == rec.o
            && piece.depth == rec.gd
            && rails == rec.has_rails
            && spider == rec.spider
            && sections == rec.sections
            && floors == rec.two_floored
            && entrances == rec.entrances;
        if !same {
            out.push(format!(
                "piece {index}: {id} {bounds:?} {orientation} d{} vs game {} {:?} {} d{}",
                piece.depth, rec.id, rec.bb, rec.o, rec.gd
            ));
            break;
        }
    }
    out
}

#[derive(Debug, Default)]
pub struct ChunkReport {
    pub cx: i32,
    pub cz: i32,
    pub starts: usize,
    /// Cells the game changed (by block name) over the whole chunk's placements.
    pub game_changes: usize,
    pub rust_changes: usize,
    /// Changed by the game, not by the port: (x, y, z, game name).
    pub missing: Vec<([i32; 3], String)>,
    /// Changed by the port, not by the game.
    pub extra: Vec<([i32; 3], String)>,
    /// Changed by both, to different blocks: (pos, game, port).
    pub wrong: Vec<([i32; 3], String, String)>,
    pub heightmap_columns_wrong: usize,
    /// Pieces the game ran its invalid-location check for in this chunk.
    pub verdicts_checked: usize,
    /// Pieces whose skip decision or looked-up biome differs: (start, piece, game, port).
    pub verdicts_wrong: Vec<(ChunkPos, usize, String, String)>,
    /// Of those, the ones where even the unzoomed quart biome differs: (center, game, port).
    pub quart_wrong: Vec<([i32; 3], String, String)>,
    pub start_order_ok: bool,
    pub random_ok: bool,
    pub outside_reads: u32,
}

impl ChunkReport {
    pub fn exact(&self) -> bool {
        self.missing.is_empty()
            && self.extra.is_empty()
            && self.wrong.is_empty()
            && self.heightmap_columns_wrong == 0
            && self.verdicts_wrong.is_empty()
            && self.start_order_ok
            && self.random_ok
    }
}

fn same_stream(a: &Xoroshiro128PlusPlus, b: &Xoroshiro128PlusPlus) -> bool {
    let (mut a, mut b) = (a.clone(), b.clone());
    (0..4).all(|_| a.next_long() == b.next_long())
}

/// Replays one chunk's placements from its first recorded state and compares the outcome.
pub fn compare_chunk(
    mineshafts: &mut Mineshafts,
    dump: &SeedDump,
    places: &[Place],
) -> ChunkReport {
    compare_chunk_with(mineshafts, dump, places, true)
}

/// `compare_chunk`, optionally without telling the port which spider corridors an earlier chunk
/// already gave their spawner.
pub fn compare_chunk_with(
    mineshafts: &mut Mineshafts,
    dump: &SeedDump,
    places: &[Place],
    use_spiders_placed: bool,
) -> ChunkReport {
    let first = &places[0];
    let chunk = ChunkPos::new(first.cx, first.cz);
    let terrain = Snapshot::from_place(first);

    let mut surfaces: HashMap<(i32, i32), i32> = HashMap::new();
    for start in &dump.starts {
        if let Some(height) = start.surface_height {
            let [x, _, z] = start.bounds().center();
            surfaces.insert((x, z), height);
        }
    }
    let mut surface = |x: i32, z: i32| surfaces.get(&(x, z)).copied().unwrap_or(63);
    let spiders: std::collections::HashSet<(ChunkPos, usize)> = places
        .iter()
        .filter(|_| use_spiders_placed)
        .flat_map(|place| {
            place
                .spiders_placed
                .iter()
                .map(|&index| (ChunkPos::new(place.sx, place.sz), index))
        })
        .collect();
    let writes = mineshafts.decorate(chunk, &terrain, &mut surface, &spiders);

    // The game's final name per changed cell, applying each placement's changes in order.
    let mut game: HashMap<[i32; 3], String> = HashMap::new();
    for place in places {
        for cell in place.diff.as_chunks::<4>().0 {
            let name = canonical(&place.palette[cell[3] as usize].n).to_owned();
            game.insert([cell[0], cell[1], cell[2]], name);
        }
    }
    game.retain(|&[x, y, z], name| canonical(terrain.name(x, y, z)) != name);

    let mut rust: HashMap<[i32; 3], String> = HashMap::new();
    for (pos, placed) in writes.cells() {
        let name = canonical(placed.name());
        if canonical(terrain.name(pos[0], pos[1], pos[2])) != name {
            rust.insert(pos, name.to_owned());
        }
    }

    let mut report = ChunkReport {
        cx: chunk.x,
        cz: chunk.z,
        starts: places.len(),
        game_changes: game.len(),
        rust_changes: rust.len(),
        ..ChunkReport::default()
    };
    for (pos, name) in &game {
        match rust.get(pos) {
            None => report.missing.push((*pos, name.clone())),
            Some(other) if other != name => {
                report.wrong.push((*pos, name.clone(), other.clone()));
            }
            Some(_) => {}
        }
    }
    for (pos, name) in &rust {
        if !game.contains_key(pos) {
            report.extra.push((*pos, name.clone()));
        }
    }
    report.missing.sort();
    report.extra.sort();
    report.wrong.sort();

    report.heightmap_columns_wrong = places
        .iter()
        .flat_map(|place| place.hm_pre.iter().zip(&place.hm_post))
        .filter(|(pre, post)| pre != post)
        .count();

    let short = |name: &str| name.trim_start_matches("minecraft:").to_owned();
    let game_verdicts: Vec<(ChunkPos, usize, bool, String)> = places
        .iter()
        .flat_map(|place| {
            place.checked.iter().map(|(piece, skipped, biome, ..)| {
                (
                    ChunkPos::new(place.sx, place.sz),
                    *piece,
                    *skipped == 1,
                    short(biome),
                )
            })
        })
        .collect();
    let game_quarts: Vec<(String, [i32; 3])> = places
        .iter()
        .flat_map(|place| {
            place
                .checked
                .iter()
                .map(|(_, _, _, quart, x, y, z)| (short(quart), [*x, *y, *z]))
        })
        .collect();
    report.verdicts_checked = game_verdicts.len();
    if !game_verdicts.is_empty() {
        let port: Vec<_> = writes
            .verdicts
            .iter()
            .map(|v| {
                (
                    v.start,
                    v.piece,
                    v.skipped,
                    v.biome.trim_start_matches("minecraft:").to_owned(),
                )
            })
            .collect();
        for (game, ours) in game_quarts.iter().zip(&writes.verdicts) {
            if game.0 != ours.quart_biome.trim_start_matches("minecraft:") {
                report
                    .quart_wrong
                    .push((game.1, game.0.clone(), ours.quart_biome.to_owned()));
            }
        }
        for index in 0..game_verdicts.len().max(port.len()) {
            if game_verdicts.get(index) != port.get(index) {
                let describe = |v: Option<&(ChunkPos, usize, bool, String)>| {
                    v.map_or_else(
                        || "none".to_owned(),
                        |v| format!("skipped={} biome={}", v.2, v.3),
                    )
                };
                let at = game_verdicts
                    .get(index)
                    .or_else(|| port.get(index))
                    .unwrap();
                report.verdicts_wrong.push((
                    at.0,
                    at.1,
                    describe(game_verdicts.get(index)),
                    describe(port.get(index)),
                ));
            }
        }
    }

    let game_order: Vec<ChunkPos> = places.iter().map(|p| ChunkPos::new(p.sx, p.sz)).collect();
    report.start_order_ok = game_order == writes.starts;

    let mut random_ok = true;
    for (entry, rust_random) in &writes.randoms {
        let feature_index = mineshafts.data().entries[*entry].feature_index;
        let group: Vec<&Place> = places.iter().filter(|p| p.index == feature_index).collect();
        if let Some(last) = group.last() {
            let java = Xoroshiro128PlusPlus::new(last.rng_end[0], last.rng_end[1]);
            random_ok &= same_stream(&java, rust_random);
        }
    }
    report.random_ok = random_ok;
    report.outside_reads = terrain.outside.get();
    report
}

/// What the port says about a chunk the game generated starts for.
#[derive(Debug, PartialEq, Eq)]
pub enum CandidateVerdict {
    Agrees,
    /// The port starts a mesa mineshaft where the game has none; the surface height the mesa
    /// placement depends on is not recorded for rejected starts. The port's answer for the chunk
    /// is replaced by the game's, so neighbouring chunks are compared against the real starts.
    UnverifiableMesa,
    Disagrees(String),
}

pub fn check_candidate(
    mineshafts: &mut Mineshafts,
    surface: &mut dyn FnMut(i32, i32) -> i32,
    candidate: &Candidate,
) -> CandidateVerdict {
    let ours = mineshafts.start_at(ChunkPos::new(candidate.cx, candidate.cz), surface);
    let actual = ours.as_ref().map(|start| start.mesa);
    let expected = match (candidate.normal, candidate.mesa) {
        (true, _) => Some(false),
        (_, true) => Some(true),
        _ => None,
    };
    match (expected, actual) {
        (a, b) if a == b => CandidateVerdict::Agrees,
        (None, Some(true)) => {
            mineshafts.set_known_start(ChunkPos::new(candidate.cx, candidate.cz), None);
            CandidateVerdict::UnverifiableMesa
        }
        (a, b) => CandidateVerdict::Disagrees(format!(
            "chunk ({}, {}): game mesa={a:?}, port mesa={b:?}",
            candidate.cx, candidate.cz
        )),
    }
}

/// What changes when the port is given the chunk as the carvers left it instead of right before
/// the mineshaft placement (which the game's own state matched exactly).
#[derive(Debug, Default)]
pub struct CarvedTerrainReport {
    /// Cells that earlier decoration changed (the two terrains differ there).
    pub earlier_writes: usize,
    /// Cells one run writes and the other does not, or writes with another block.
    pub writes_differ: usize,
    /// Cells where the final state is air in one run and solid in the other.
    pub air_differs: usize,
    pub random_differs: bool,
}

pub fn compare_carved_terrain(
    mineshafts: &mut Mineshafts,
    dump: &SeedDump,
    places: &[Place],
) -> Option<CarvedTerrainReport> {
    let first = &places[0];
    let live = Snapshot::from_place(first);
    let carved = Snapshot::carved_from_place(first)?;
    let chunk = ChunkPos::new(first.cx, first.cz);
    let mut surfaces: HashMap<(i32, i32), i32> = HashMap::new();
    for start in &dump.starts {
        if let Some(height) = start.surface_height {
            let [x, _, z] = start.bounds().center();
            surfaces.insert((x, z), height);
        }
    }
    let mut surface = |x: i32, z: i32| surfaces.get(&(x, z)).copied().unwrap_or(63);
    let spiders: std::collections::HashSet<(ChunkPos, usize)> = places
        .iter()
        .flat_map(|place| {
            place
                .spiders_placed
                .iter()
                .map(|&index| (ChunkPos::new(place.sx, place.sz), index))
        })
        .collect();
    let on_live = mineshafts.decorate(chunk, &live, &mut surface, &spiders);
    let on_carved = mineshafts.decorate(chunk, &carved, &mut surface, &spiders);

    let mut cells: std::collections::BTreeSet<[i32; 3]> =
        on_live.cells().map(|(pos, _)| pos).collect();
    cells.extend(on_carved.cells().map(|(pos, _)| pos));
    let mut report = CarvedTerrainReport {
        earlier_writes: first.carved_diff.as_ref()?.len() / 4,
        random_differs: on_live
            .randoms
            .iter()
            .zip(&on_carved.randoms)
            .any(|((_, a), (_, b))| !same_stream(a, b)),
        ..CarvedTerrainReport::default()
    };
    for pos in cells {
        report.writes_differ += usize::from(on_live.get(pos) != on_carved.get(pos));
        report.air_differs +=
            usize::from(on_live.is_air(&live, pos) != on_carved.is_air(&carved, pos));
    }
    Some(report)
}
