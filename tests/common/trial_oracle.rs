//! Reads the draw oracle's jigsaw dump (`MineshaftHooks` with `--jigsaw-survey`) and compares the
//! trial chamber and ancient city ports with it.
//!
//! Shared by `tests/trial_chambers_oracle.rs` (a few recorded starts) and
//! `examples/trial_compare.rs` (a whole dump). Chunks are replayed from the blocks the game held
//! right before the first trial chamber placement in them.

#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "shared test support: fail loudly on bad fixtures"
)]

#[path = "mineshaft_oracle.rs"]
mod base;

use std::collections::{BTreeMap, BTreeSet, HashMap};

pub use base::{Place, Snapshot};
use seedcrack::carver::{Adaptation, TerrainPiece};
use seedcrack::stronghold::ChunkPos;
use seedcrack::structures::jigsaw::{JigsawStart, JigsawStarts, Kind, Projection};
use seedcrack::structures::trial_chambers::TrialChambers;
use seedcrack::structures::{BlockFlags, Terrain};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum Record {
    #[serde(rename = "start")]
    Start(StartRec),
    #[serde(rename = "place")]
    Place(Box<Place>),
    #[serde(rename = "jigsaw_candidate")]
    Candidate(Candidate),
    #[serde(rename = "beard")]
    Beard(Beard),
}

#[derive(Debug, Deserialize)]
pub struct Candidate {
    pub seed: i64,
    pub structure: String,
    pub cx: i32,
    pub cz: i32,
    pub valid: bool,
}

#[derive(Debug, Deserialize)]
pub struct JunctionRec(pub i32, pub i32, pub i32, pub i32, pub String);

#[derive(Debug, Deserialize)]
pub struct PieceRec {
    pub bb: [i32; 6],
    pub pos: [i32; 3],
    pub rot: String,
    pub gld: i32,
    pub element: String,
    pub projection: String,
    pub junctions: Vec<JunctionRec>,
}

#[derive(Debug, Deserialize)]
pub struct StartRec {
    pub seed: i64,
    pub sx: i32,
    pub sz: i32,
    pub structure: String,
    pub adaptation: Option<String>,
    pub pieces: Vec<PieceRec>,
}

/// A rigid piece the beardifier of a chunk took: adjustment, box, ground level delta, owner.
#[derive(Debug, Deserialize)]
pub struct BeardPiece(
    pub String,
    pub i32,
    pub i32,
    pub i32,
    pub i32,
    pub i32,
    pub i32,
    pub i32,
    pub String,
);

/// A junction the beardifier of a chunk took: x, ground y, z, owner.
#[derive(Debug, Deserialize)]
pub struct BeardJunction(pub i32, pub i32, pub i32, pub String);

/// The beardifier input of one chunk as the game built it.
#[derive(Debug, Deserialize)]
pub struct Beard {
    pub seed: i64,
    pub cx: i32,
    pub cz: i32,
    pub pieces: Vec<BeardPiece>,
    pub junctions: Vec<BeardJunction>,
}

#[derive(Default)]
pub struct SeedDump {
    pub starts: Vec<StartRec>,
    pub candidates: Vec<Candidate>,
    pub beards: Vec<Beard>,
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
            Record::Beard(beard) => seeds.entry(beard.seed).or_default().beards.push(beard),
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

pub const fn kind_of(structure: &str) -> Option<Kind> {
    match structure.as_bytes() {
        b"minecraft:trial_chambers" => Some(Kind::TrialChambers),
        b"minecraft:ancient_city" => Some(Kind::AncientCity),
        _ => None,
    }
}

fn adaptation(name: &str) -> Adaptation {
    match name {
        "BURY" => Adaptation::Bury,
        "BEARD_THIN" => Adaptation::BeardThin,
        "BEARD_BOX" => Adaptation::BeardBox,
        "ENCAPSULATE" => Adaptation::Encapsulate,
        other => panic!("terrain adjustment {other}"),
    }
}

/// How a layout differs from the game's, empty when equal.
pub fn layout_diff(start: &JigsawStart, record: &StartRec) -> Vec<String> {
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
        let name = piece.element.template_name();
        let projection = match piece.element.projection {
            Projection::Rigid => "rigid",
            Projection::TerrainMatching => "terrain_matching",
        };
        let junctions: Vec<(i32, i32, i32, i32, &str)> = piece
            .junctions
            .iter()
            .map(|j| {
                (
                    j.source_x,
                    j.source_ground_y,
                    j.source_z,
                    j.delta_y,
                    match j.dest_projection {
                        Projection::Rigid => "rigid",
                        Projection::TerrainMatching => "terrain_matching",
                    },
                )
            })
            .collect();
        let game_junctions: Vec<(i32, i32, i32, i32, &str)> = rec
            .junctions
            .iter()
            .map(|j| (j.0, j.1, j.2, j.3, j.4.as_str()))
            .collect();
        let element_ok = rec.element.contains(&format!("[minecraft:{name}]"))
            || (name == "feature" && rec.element.starts_with("Feature["))
            || (name == "empty" && rec.element.starts_with("Empty"))
            || (name.starts_with("list[") && rec.element.starts_with("List["));
        let mut problems = Vec::new();
        if !element_ok {
            problems.push(format!("element {name} vs {}", rec.element));
        }
        if bounds != rec.bb {
            problems.push(format!("bounds {bounds:?} vs {:?}", rec.bb));
        }
        if piece.position != rec.pos {
            problems.push(format!("position {:?} vs {:?}", piece.position, rec.pos));
        }
        if piece.rotation.name() != rec.rot {
            problems.push(format!("rotation {} vs {}", piece.rotation.name(), rec.rot));
        }
        if piece.ground_level_delta != rec.gld {
            problems.push(format!(
                "ground level delta {} vs {}",
                piece.ground_level_delta, rec.gld
            ));
        }
        if projection != rec.projection {
            problems.push(format!("projection {projection} vs {}", rec.projection));
        }
        if junctions != game_junctions {
            problems.push(format!("junctions {junctions:?} vs {game_junctions:?}"));
        }
        if !problems.is_empty() {
            out.push(format!("piece {index}: {}", problems.join("; ")));
            break;
        }
    }
    out
}

/// What the port says about a chunk the game generated starts for.
pub fn candidate_agrees(starts: &mut JigsawStarts, candidate: &Candidate) -> bool {
    starts
        .start_at(ChunkPos::new(candidate.cx, candidate.cz))
        .is_some()
        == candidate.valid
}

/// The pieces and junctions of one structure the game fed the beardifier of a chunk, and ours.
#[derive(Debug, Default)]
pub struct BeardReport {
    pub cx: i32,
    pub cz: i32,
    pub game_pieces: usize,
    pub game_junctions: usize,
    /// Pieces only the game has, then only the port has.
    pub missing_pieces: Vec<TerrainPiece>,
    pub extra_pieces: Vec<TerrainPiece>,
    pub missing_junctions: Vec<[i32; 3]>,
    pub extra_junctions: Vec<[i32; 3]>,
    /// Whether the pieces and junctions come in the game's order, when the sets agree.
    pub order_ok: bool,
}

impl BeardReport {
    pub fn exact(&self) -> bool {
        self.missing_pieces.is_empty()
            && self.extra_pieces.is_empty()
            && self.missing_junctions.is_empty()
            && self.extra_junctions.is_empty()
    }
}

fn sorted_pieces(mut pieces: Vec<TerrainPiece>) -> Vec<TerrainPiece> {
    pieces.sort_by_key(|p| (p.min, p.max, p.ground_level_delta));
    pieces
}

fn multiset_diff<T: Ord + Clone>(a: &[T], b: &[T]) -> Vec<T> {
    let mut counts: BTreeMap<&T, i32> = BTreeMap::new();
    for item in a {
        *counts.entry(item).or_default() += 1;
    }
    for item in b {
        *counts.entry(item).or_default() -= 1;
    }
    counts
        .into_iter()
        .flat_map(|(item, n)| std::iter::repeat_n(item.clone(), n.max(0) as usize))
        .collect()
}

/// Compares the beardifier input of one chunk, keeping only the structure `owner`.
pub fn compare_beard(starts: &mut JigsawStarts, beard: &Beard, owner: &str) -> BeardReport {
    let chunk = ChunkPos::new(beard.cx, beard.cz);
    let ours = starts.terrain_input(chunk);
    let game_pieces: Vec<TerrainPiece> = beard
        .pieces
        .iter()
        .filter(|p| p.8 == owner)
        .map(|p| TerrainPiece {
            min: [p.1, p.2, p.3],
            max: [p.4, p.5, p.6],
            adaptation: adaptation(&p.0),
            ground_level_delta: p.7,
        })
        .collect();
    let game_junctions: Vec<[i32; 3]> = beard
        .junctions
        .iter()
        .filter(|j| j.3 == owner)
        .map(|j| [j.0, j.1, j.2])
        .collect();
    let order_ok = game_pieces == ours.pieces && game_junctions == ours.junctions;
    let (a, b) = (
        sorted_pieces(game_pieces.clone()),
        sorted_pieces(ours.pieces.clone()),
    );
    let mut gj = game_junctions.clone();
    let mut oj = ours.junctions;
    gj.sort_unstable();
    oj.sort_unstable();
    BeardReport {
        cx: chunk.x,
        cz: chunk.z,
        game_pieces: game_pieces.len(),
        game_junctions: game_junctions.len(),
        missing_pieces: multiset_diff(&a_keyed(&a), &a_keyed(&b))
            .into_iter()
            .map(unkey)
            .collect(),
        extra_pieces: multiset_diff(&a_keyed(&b), &a_keyed(&a))
            .into_iter()
            .map(unkey)
            .collect(),
        missing_junctions: multiset_diff(&gj, &oj),
        extra_junctions: multiset_diff(&oj, &gj),
        order_ok,
    }
}

type Key = ([i32; 3], [i32; 3], i32, u8);

fn a_keyed(pieces: &[TerrainPiece]) -> Vec<Key> {
    pieces
        .iter()
        .map(|p| {
            (
                p.min,
                p.max,
                p.ground_level_delta,
                match p.adaptation {
                    Adaptation::Bury => 0,
                    Adaptation::BeardThin => 1,
                    Adaptation::BeardBox => 2,
                    Adaptation::Encapsulate => 3,
                },
            )
        })
        .collect()
}

fn unkey((min, max, ground_level_delta, adaptation): Key) -> TerrainPiece {
    TerrainPiece {
        min,
        max,
        ground_level_delta,
        adaptation: match adaptation {
            0 => Adaptation::Bury,
            1 => Adaptation::BeardThin,
            2 => Adaptation::BeardBox,
            _ => Adaptation::Encapsulate,
        },
    }
}

#[derive(Debug, Default)]
pub struct ChunkReport {
    pub cx: i32,
    pub cz: i32,
    pub starts: usize,
    pub game_changes: usize,
    pub rust_changes: usize,
    /// Changed by the game, not by the port: (x, y, z, game name).
    pub missing: Vec<([i32; 3], String)>,
    /// Changed by the port, not by the game.
    pub extra: Vec<([i32; 3], String)>,
    /// Changed by both, to different blocks: (pos, game, port).
    pub wrong: Vec<([i32; 3], String, String)>,
    /// Cells where the game ends with air and the port does not, or the reverse.
    pub air_wrong: usize,
    pub start_order_ok: bool,
    pub outside_reads: u32,
}

impl ChunkReport {
    pub fn exact(&self) -> bool {
        self.missing.is_empty()
            && self.extra.is_empty()
            && self.wrong.is_empty()
            && self.air_wrong == 0
            && self.start_order_ok
    }
}

fn canonical(name: &str) -> &str {
    if name == "minecraft:cave_air" {
        "minecraft:air"
    } else {
        name
    }
}

/// A snapshot that hides the `features_cannot_replace` tag, to see what the protection decides.
struct Unprotected<'a>(&'a Snapshot);

impl Terrain for Unprotected<'_> {
    fn block(&self, x: i32, y: i32, z: i32) -> BlockFlags {
        BlockFlags(self.0.block(x, y, z).0 & !BlockFlags::FEATURES_CANNOT_REPLACE.0)
    }

    fn ocean_floor(&self, x: i32, z: i32) -> i32 {
        self.0.ocean_floor(x, z)
    }
}

/// Replays one chunk's trial chamber placements from its first recorded state.
pub fn compare_chunk(trial: &mut TrialChambers, places: &[Place]) -> ChunkReport {
    compare_chunk_with(trial, places, true)
}

/// `compare_chunk`, optionally with the protected-block check switched off in the port.
pub fn compare_chunk_with(
    trial: &mut TrialChambers,
    places: &[Place],
    protect: bool,
) -> ChunkReport {
    let first = &places[0];
    let chunk = ChunkPos::new(first.cx, first.cz);
    let terrain = Snapshot::from_place(first);
    let writes = if protect {
        trial.decorate(chunk, &terrain)
    } else {
        trial.decorate(chunk, &Unprotected(&terrain))
    }
    .expect("supported pieces");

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
        let name = canonical(placed);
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
            Some(other) if other != name => report.wrong.push((*pos, name.clone(), other.clone())),
            Some(_) => {}
        }
    }
    for (pos, name) in &rust {
        if !game.contains_key(pos) {
            report.extra.push((*pos, name.clone()));
        }
    }
    let cells: BTreeSet<[i32; 3]> = game.keys().chain(rust.keys()).copied().collect();
    report.air_wrong = cells
        .iter()
        .filter(|pos| {
            let game_air = game.get(*pos).map_or_else(
                || terrain.name(pos[0], pos[1], pos[2]).ends_with("air"),
                |name| name.ends_with("air"),
            );
            let rust_air = rust.get(*pos).map_or_else(
                || terrain.name(pos[0], pos[1], pos[2]).ends_with("air"),
                |name| name.ends_with("air"),
            );
            game_air != rust_air
        })
        .count();
    report.missing.sort();
    report.extra.sort();
    report.wrong.sort();
    report.start_order_ok = places
        .iter()
        .map(|p| ChunkPos::new(p.sx, p.sz))
        .eq(writes.starts.iter().copied());
    report.outside_reads = terrain.outside.get();
    report
}
