//! The game's shell air at the moment a stronghold places, read from the draw oracle's stronghold
//! records (`run_oracle.sh run --order iso --air-cells`), and the chain's answer to compare with.
//!
//! Shared by `tests/chain_oracle.rs` and `examples/chain_compare.rs`. A record lists, per portal
//! chunk, the cells of every piece's surface that were air when that piece began placing.

#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "shared test support: fail loudly on bad fixtures"
)]

use std::collections::{BTreeMap, HashMap};

use seedcrack::certify::SeedState;
use seedcrack::features::order::Verdict;
use seedcrack::stronghold::ChunkPos;
use seedcrack::stronghold_gen::{Stronghold, generate_stronghold};
use serde_json::Value;

/// The cause label of air that an earlier piece of the stronghold itself cut: not air yet when
/// the stronghold starts placing.
const SELF_CAUSE: &str = "feature:stronghold_self";

pub struct ChunkTruth {
    pub chunk: ChunkPos,
    /// Air cells when the stronghold started, with the cause the oracle recorded.
    pub air: HashMap<[i32; 3], String>,
}

pub struct Truth {
    pub seed: i64,
    pub index: i64,
    pub start: ChunkPos,
    pub portal: usize,
    /// Piece id and bounding box `[min x, y, z, max x, y, z]`, in list order.
    pub pieces: Vec<(String, [i32; 6])>,
    /// The portal chunks in the order the oracle decorated them.
    pub chunks: Vec<ChunkTruth>,
}

fn int(value: &Value) -> i32 {
    i32::try_from(value.as_i64().expect("integer")).expect("fits i32")
}

impl Truth {
    /// `None` for records the oracle failed on.
    pub fn parse(record: &Value) -> Option<Self> {
        if record.get("error").is_some() || record.get("chunks").is_none() {
            return None;
        }
        let portal = usize::try_from(record["portal"].as_i64()?).ok()?;
        let pieces = record["pieces"]
            .as_array()?
            .iter()
            .map(|piece| {
                let bb = piece["bb"].as_array().expect("bb");
                (
                    piece["id"].as_str().expect("id").to_owned(),
                    std::array::from_fn(|i| int(&bb[i])),
                )
            })
            .collect();
        let chunks = record["chunks"]
            .as_array()?
            .iter()
            .map(|chunk| {
                let mut air = HashMap::new();
                for occurrence in chunk["occurrences"].as_array().expect("occurrences") {
                    for piece in occurrence["pieces"].as_array().expect("pieces") {
                        let idx = usize::try_from(piece["idx"].as_i64().expect("idx")).unwrap();
                        if idx >= portal {
                            continue;
                        }
                        for cell in piece["air_cells"].as_array().expect("air_cells") {
                            let cause = cell["cause"].as_str().expect("cause");
                            if cause.starts_with(SELF_CAUSE) {
                                continue;
                            }
                            air.insert(
                                [int(&cell["x"]), int(&cell["y"]), int(&cell["z"])],
                                cause.to_owned(),
                            );
                        }
                    }
                }
                ChunkTruth {
                    chunk: ChunkPos::new(int(&chunk["cx"]), int(&chunk["cz"])),
                    air,
                }
            })
            .collect();
        Some(Self {
            seed: record["seed"].as_i64()?,
            index: record["index"].as_i64()?,
            start: ChunkPos::new(int(&record["start"][0]), int(&record["start"][1])),
            portal,
            pieces,
            chunks,
        })
    }

    /// The stronghold the port generates at the recorded start chunk.
    pub fn generate(&self) -> Stronghold {
        generate_stronghold(self.seed, self.start.x, self.start.z)
    }

    /// Whether a generated stronghold has the recorded pieces.
    pub fn layout_matches(&self, stronghold: &Stronghold) -> bool {
        let generated_portal = stronghold.portal_room;
        generated_portal == self.portal
            && self.pieces.len() <= stronghold.pieces.len()
            && self
                .pieces
                .iter()
                .zip(&stronghold.pieces)
                .all(|((id, bb), piece)| {
                    *id == piece.kind.id()
                        && *bb
                            == [
                                piece.bb.min_x,
                                piece.bb.min_y,
                                piece.bb.min_z,
                                piece.bb.max_x,
                                piece.bb.max_y,
                                piece.bb.max_z,
                            ]
                })
    }
}

/// One cell where the chain and the game disagree.
#[derive(Debug, Clone)]
pub struct CellMismatch {
    pub cell: [i32; 3],
    pub game_air: bool,
    pub chain_air: bool,
    pub carved_air: bool,
    pub cause: String,
}

/// The chain's answer for one portal chunk against the game's.
#[derive(Debug)]
pub struct ChunkVerdict {
    pub chunk: ChunkPos,
    /// Position among the portal chunks, in decoration order.
    pub position: usize,
    pub cells: usize,
    /// Game air cells that are not in the chain's watched set (a geometry disagreement).
    pub unwatched_air: usize,
    pub mismatches: Vec<CellMismatch>,
    pub unported: BTreeMap<String, usize>,
    pub assumed_flags: Vec<String>,
    pub trial_unsupported: bool,
    pub city: bool,
    /// The order analysis' verdict for the chunk, when it was asked for.
    pub order: Option<OrderSummary>,
    /// Per source of the game's air cells: how many there were and how many the chain has as air.
    pub by_source: BTreeMap<&'static str, (usize, usize)>,
    /// Cells the chain has as air that the game does not, by whether the carvers alone made them
    /// air (terrain) or decoration did.
    pub chain_only_air: (usize, usize),
    /// Cells whose answer changes when the portal chunks before this one are not decorated first.
    pub order_sensitive_cells: usize,
}

/// What made a cell air in the game, from the oracle's cause label.
pub fn source_of(cause: &str) -> &'static str {
    if cause.starts_with("carver:") || cause.starts_with("noise:") {
        "terrain (noise stage and carvers)"
    } else if cause.contains("worldgen/structure") {
        "structure (mineshaft, trial chamber)"
    } else {
        "feature (geode, monster room, lava lake)"
    }
}

/// What `SeedState::analyze` says about a chunk.
#[derive(Debug)]
pub struct OrderSummary {
    pub deterministic: bool,
    /// Some conflict involves structure writes with values the chain does not know.
    pub unmodelled: bool,
    pub conflicting: Vec<ChunkPos>,
}

/// Runs the chain on every portal chunk of the stronghold, each decorated after the portal chunks
/// before it as the oracle did. Chunks with no shell cells are skipped.
pub fn compare(
    truth: &Truth,
    stronghold: &Stronghold,
    state: &mut SeedState,
    explain_mismatches: bool,
) -> Vec<ChunkVerdict> {
    let order: Vec<ChunkPos> = truth.chunks.iter().map(|c| c.chunk).collect();
    let mut verdicts = Vec::new();
    for (position, chunk_truth) in truth.chunks.iter().enumerate() {
        let certified = state.certify_after(stronghold, chunk_truth.chunk, &order[..position]);
        if certified.watch.is_empty() {
            continue;
        }
        let mismatches: Vec<CellMismatch> = certified
            .watch
            .iter()
            .enumerate()
            .filter_map(|(i, &cell)| {
                let game = chunk_truth.air.get(&cell);
                (game.is_some() != certified.air[i]).then(|| CellMismatch {
                    cell,
                    game_air: game.is_some(),
                    chain_air: certified.air[i],
                    carved_air: certified.carved_air[i],
                    cause: game.cloned().unwrap_or_default(),
                })
            })
            .collect();
        let order_sensitive_cells = if explain_mismatches && position > 0 {
            let alone = state.certify(stronghold, chunk_truth.chunk);
            alone
                .air
                .iter()
                .zip(&certified.air)
                .filter(|(a, b)| a != b)
                .count()
        } else {
            0
        };
        let mut by_source: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
        let mut chain_only_air = (0, 0);
        for (i, cell) in certified.watch.iter().enumerate() {
            match chunk_truth.air.get(cell) {
                Some(cause) => {
                    let entry = by_source.entry(source_of(cause)).or_default();
                    entry.0 += 1;
                    entry.1 += usize::from(certified.air[i]);
                }
                None if certified.air[i] => {
                    if certified.carved_air[i] {
                        chain_only_air.0 += 1;
                    } else {
                        chain_only_air.1 += 1;
                    }
                }
                None => {}
            }
        }
        let watched: std::collections::HashSet<[i32; 3]> =
            certified.watch.iter().copied().collect();
        let unwatched_air = chunk_truth
            .air
            .keys()
            .filter(|cell| !watched.contains(*cell))
            .count();
        let mut unported = BTreeMap::new();
        for planned in &certified.unported {
            *unported.entry(planned.name.clone()).or_default() += 1;
        }
        let order_summary = (explain_mismatches && !mismatches.is_empty()).then(|| {
            let (analysis, ..) = state.analyze(stronghold, chunk_truth.chunk);
            OrderSummary {
                deterministic: analysis.verdict.is_deterministic(),
                unmodelled: matches!(
                    analysis.verdict,
                    Verdict::OrderDependent {
                        unmodelled: true,
                        ..
                    }
                ),
                conflicting: analysis.conflicting,
            }
        });
        verdicts.push(ChunkVerdict {
            chunk: chunk_truth.chunk,
            position,
            cells: certified.watch.len(),
            unwatched_air,
            mismatches,
            unported,
            assumed_flags: certified.report.assumed_flags.iter().cloned().collect(),
            trial_unsupported: !certified.report.trial_unsupported.is_empty(),
            city: !certified.report.city_chunks.is_empty(),
            order: order_summary,
            by_source,
            chain_only_air,
            order_sensitive_cells,
        });
    }
    verdicts
}
