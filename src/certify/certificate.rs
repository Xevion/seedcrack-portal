//! A candidate's certificate: which shell cells of the earlier stronghold pieces are air, the
//! draw offset that leaves, and the portal's eyes re-rolled at that offset.
//!
//! The scan assumes every shell cell of an earlier piece is solid, so its draw offset is an upper
//! bound. `generateBox` with `skipAir` rolls the smooth-stone selector once per edge cell that is
//! not air when the piece places, and nothing else in a stronghold piece rolls conditionally on
//! air (the other boxes roll for every cell, and a chest rolls whenever it is inside the chunk).
//! Every piece but a filler corridor is collision-checked against all earlier pieces, and a
//! filler corridor only overlaps pieces before it and places after them, so no earlier piece's
//! shell is rewritten before it is read: a cell's airness is the chain's answer for the world
//! before the stronghold. Fillers draw nothing and are left out. The exact offset of a chunk is
//! the scanned one minus its air shell cells. Everything here is deterministic for the ported
//! features only: unported features and unmodelled structure writes are reported, not guessed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::SeedState;
use crate::biome::DataError;
use crate::features::order::{Analysis, Verdict as OrderVerdict};
use crate::rng::WorldgenRandom;
use crate::stronghold::ChunkPos;
use crate::stronghold_gen::{
    BoundingBox, ChunkEyeReq, Stronghold, generate_stronghold, portal_eye_requirements,
};

/// An unported feature a chunk plans: chunk x and z, step, index in the step, name.
type PlannedAt = (i32, i32, usize, usize, String);

const FRAMES: u32 = 12;
const STRONGHOLD_SLOT: i32 = 19;
const STRONGHOLD_STEP: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Deterministic for the ported features, exact offsets, every required eye present.
    Certified,
    /// Deterministic for the ported features, exact offsets, a required eye missing.
    Failed,
    /// The decoration order of neighbouring chunks can change the offset.
    OrderDependent,
}

impl Verdict {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Certified => "certified",
            Self::Failed => "failed",
            Self::OrderDependent => "order-dependent",
        }
    }
}

/// A shell cell of an earlier piece in an eye chunk that draws when it is not air.
#[derive(Debug, Clone)]
pub struct ShellCell {
    pub pos: [i32; 3],
    /// Index of its piece in the stronghold's list.
    pub piece: usize,
    pub piece_id: &'static str,
    /// Air as the carvers left it, before any decoration.
    pub carved_air: bool,
    /// The feature or structure that last changed the cell when the chunk is decorated alone.
    pub writer: Option<String>,
}

impl ShellCell {
    fn cause(&self) -> String {
        if self.carved_air {
            "terrain (noise stage, carvers)".to_owned()
        } else {
            self.writer.as_ref().map_or_else(
                || "write of a neighbour decorated first".to_owned(),
                |name| format!("write by {name}"),
            )
        }
    }
}

/// One way the chunk's shell can be air, and what that does to its eye rolls.
#[derive(Debug, Clone)]
pub struct ChunkOutcome {
    /// Whether each of the chunk's cells is air, in [`ChunkCertificate::cells`] order.
    pub air: Vec<bool>,
    /// Air cells, which are the draws the scan assumed and the game does not make.
    pub air_draws: u32,
    pub exact_offset: u32,
    /// Bit `l` is set when eye roll `l` of the chunk's stream is an eye.
    pub eyes: u16,
}

/// Why a chunk's outcome is not a single answer.
#[derive(Debug, Clone)]
pub struct Dependence {
    /// Neighbours whose decoration can reach the chunk's shell.
    pub neighbours: Vec<ChunkPos>,
    /// False when too many neighbours conflict to enumerate their orders.
    pub enumerated: bool,
    /// Structure writes of unknown value touch the conflict, so listed outcomes are not all.
    pub unmodelled: bool,
    /// For each neighbour, the structures in it whose writes the port cannot give values for.
    pub opaque: Vec<(ChunkPos, Vec<&'static str>)>,
}

#[derive(Debug, Clone)]
pub struct ChunkCertificate {
    pub chunk: ChunkPos,
    /// Bit `l` is set when eye roll `l` belongs to a frame in this chunk.
    pub frames: u16,
    pub scanned_offset: u32,
    pub cells: Vec<ShellCell>,
    /// Distinct outcomes; one when the chunk is deterministic.
    pub outcomes: Vec<ChunkOutcome>,
    pub dependence: Option<Dependence>,
}

impl ChunkCertificate {
    fn needed(&self, required: u32) -> u16 {
        self.frames & required_mask(required)
    }

    /// Outcomes with an eye at every required frame of the chunk.
    pub fn passing(&self, required: u32) -> usize {
        let needed = self.needed(required);
        self.outcomes
            .iter()
            .filter(|outcome| outcome.eyes & needed == needed)
            .count()
    }

    fn eye_range(&self) -> (u32, u32) {
        let counts = self
            .outcomes
            .iter()
            .map(|outcome| (outcome.eyes & self.frames).count_ones());
        (counts.clone().min().unwrap_or(0), counts.max().unwrap_or(0))
    }
}

fn required_mask(required: u32) -> u16 {
    ((1u32 << required.min(FRAMES)) - 1) as u16
}

#[derive(Debug, Clone)]
pub struct Certificate {
    pub world_seed: i64,
    /// The first this many frames, in eye roll order, must have eyes.
    pub required: u32,
    pub verdict: Verdict,
    pub chunks: Vec<ChunkCertificate>,
    /// Features the 3x3 around each eye chunk attempts that the port does not run, by name.
    pub unported: BTreeMap<String, usize>,
}

impl Certificate {
    /// Combinations of the chunks' outcomes.
    pub fn outcomes(&self) -> usize {
        self.chunks.iter().map(|c| c.outcomes.len()).product()
    }

    /// Combinations in which every required frame has an eye.
    pub fn passing(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| c.passing(self.required))
            .product()
    }

    /// The fewest and most eyes any combination of outcomes gives, of all twelve frames.
    pub fn eye_range(&self) -> (u32, u32) {
        self.chunks.iter().fold((0, 0), |(lo, hi), chunk| {
            let (clo, chi) = chunk.eye_range();
            (lo + clo, hi + chi)
        })
    }

    pub fn unmodelled(&self) -> bool {
        self.chunks
            .iter()
            .any(|c| c.dependence.as_ref().is_some_and(|d| d.unmodelled))
    }

    /// The structures whose unknown writes make the outcomes not all enumerable.
    fn unmodelled_by(&self) -> String {
        let kinds: BTreeSet<&str> = self
            .chunks
            .iter()
            .filter_map(|c| c.dependence.as_ref())
            .flat_map(|d| d.opaque.iter().flat_map(|(_, kinds)| kinds.iter().copied()))
            .collect();
        if kinds.is_empty() {
            "none".to_owned()
        } else {
            kinds.into_iter().collect::<Vec<_>>().join("+")
        }
    }

    pub fn enumerated(&self) -> bool {
        self.chunks
            .iter()
            .all(|c| c.dependence.as_ref().is_none_or(|d| d.enumerated))
    }

    fn eyes_text(&self) -> String {
        match self.eye_range() {
            (lo, hi) if lo == hi => format!("{lo}/{FRAMES}"),
            (lo, hi) => format!("{lo}-{hi}/{FRAMES}"),
        }
    }

    fn unported_text(&self) -> String {
        if self.unported.is_empty() {
            return "none".to_owned();
        }
        let names: Vec<&str> = self.unported.keys().map(String::as_str).collect();
        format!("{}[{}]", names.len(), names.join(","))
    }

    /// One greppable line of `key=value` words with no spaces inside a value.
    pub fn summary(&self) -> String {
        let mut line = format!(
            "verdict={} cert_eyes={}",
            self.verdict.name(),
            self.eyes_text()
        );
        if self.verdict == Verdict::OrderDependent {
            let _ = write!(
                line,
                " outcomes={} passing={} enumerated={} unmodelled={} unmodelled_by={}",
                self.outcomes(),
                self.passing(),
                self.enumerated(),
                self.unmodelled(),
                self.unmodelled_by()
            );
        }
        let chunks: Vec<String> = self
            .chunks
            .iter()
            .map(|chunk| {
                let distinct = |value: fn(&ChunkOutcome) -> u32| {
                    chunk
                        .outcomes
                        .iter()
                        .map(value)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .map(|v| v.to_string())
                        .collect::<Vec<_>>()
                        .join("|")
                };
                format!(
                    "{},{}(scanned={},exact={},air={})",
                    chunk.chunk.x,
                    chunk.chunk.z,
                    chunk.scanned_offset,
                    distinct(|o| o.exact_offset),
                    distinct(|o| o.air_draws),
                )
            })
            .collect();
        let _ = write!(
            line,
            " chunks={} unported={} scope=ported-features-only",
            chunks.join(";"),
            self.unported_text()
        );
        line
    }

    /// The whole certificate, with every air cell and what made it air.
    pub fn report(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "world seed {}", self.world_seed);
        let _ = writeln!(out, "verdict: {}", self.verdict.name());
        let _ = writeln!(
            out,
            "  {}",
            match self.verdict {
                Verdict::Certified =>
                    "deterministic for the ported features: exact offsets, every required eye present",
                Verdict::Failed =>
                    "deterministic for the ported features: exact offsets, a required eye is missing",
                Verdict::OrderDependent =>
                    "the decoration order of neighbouring chunks changes the offset in the ported model",
            }
        );
        let _ = writeln!(
            out,
            "required: first {} frames; eyes rolled: {}",
            self.required,
            self.eyes_text()
        );
        if self.verdict == Verdict::OrderDependent {
            let _ = writeln!(
                out,
                "outcomes enumerated: {} ({} give every required eye); all enumerated: {}; unmodelled structure writes: {}",
                self.outcomes(),
                self.passing(),
                if self.enumerated() {
                    "yes"
                } else {
                    "no, too many neighbours conflict"
                },
                if self.unmodelled() {
                    "yes, listed outcomes are not all"
                } else {
                    "no"
                },
            );
        }
        let _ = writeln!(
            out,
            "unported features planned in the 3x3 of the eye chunks: {}",
            if self.unported.is_empty() {
                "none".to_owned()
            } else {
                self.unported
                    .iter()
                    .map(|(name, plans)| format!("{name} x{plans}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        for chunk in &self.chunks {
            chunk.write_report(&mut out, self.required);
        }
        out
    }
}

impl ChunkCertificate {
    fn write_report(&self, out: &mut String, required: u32) {
        let _ = writeln!(out, "chunk {},{}", self.chunk.x, self.chunk.z);
        let _ = writeln!(
            out,
            "  frames: eye rolls {}",
            (0..FRAMES)
                .filter(|l| self.frames >> l & 1 == 1)
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let _ = writeln!(
            out,
            "  scanned offset {} (every shell cell of the earlier pieces solid)",
            self.scanned_offset
        );
        match &self.dependence {
            None => {
                let _ = writeln!(out, "  order: deterministic for the ported features");
            }
            Some(dependence) => {
                let neighbours: Vec<String> = dependence
                    .neighbours
                    .iter()
                    .map(|n| format!("{},{}", n.x, n.z))
                    .collect();
                let _ = writeln!(
                    out,
                    "  order: depends on neighbours [{}]{}{}",
                    neighbours.join(" "),
                    if dependence.enumerated {
                        ""
                    } else {
                        ", orders not enumerated"
                    },
                    if dependence.unmodelled {
                        ", unmodelled structure writes"
                    } else {
                        ""
                    },
                );
                for (neighbour, kinds) in &dependence.opaque {
                    let _ = writeln!(
                        out,
                        "    {},{}: {} (writes of unknown value)",
                        neighbour.x,
                        neighbour.z,
                        kinds.join(", ")
                    );
                }
            }
        }
        for (k, outcome) in self.outcomes.iter().enumerate() {
            let rolls: String = (0..FRAMES)
                .map(|l| match (self.frames >> l & 1, outcome.eyes >> l & 1) {
                    (0, _) => '.',
                    (_, 1) => 'E',
                    _ => '-',
                })
                .collect();
            let needed = self.needed(required);
            let _ = writeln!(
                out,
                "  outcome {}/{}: {} air cells draw nothing, exact offset {}, rolls at draws {}.. [{rolls}] {}",
                k + 1,
                self.outcomes.len(),
                outcome.air_draws,
                outcome.exact_offset,
                outcome.exact_offset,
                if outcome.eyes & needed == needed {
                    "all required eyes"
                } else {
                    "missing eyes"
                },
            );
        }
        let varying: Vec<usize> = (0..self.cells.len())
            .filter(|&i| self.outcomes.iter().any(|o| o.air[i]))
            .collect();
        let _ = writeln!(out, "  air shell cells ({}):", varying.len());
        for i in varying {
            let cell = &self.cells[i];
            let air: String = self
                .outcomes
                .iter()
                .map(|o| if o.air[i] { 'A' } else { '.' })
                .collect();
            let _ = writeln!(
                out,
                "    {} {} {}  piece {} {}  {}  in outcomes [{air}]",
                cell.pos[0],
                cell.pos[1],
                cell.pos[2],
                cell.piece,
                cell.piece_id,
                cell.cause(),
            );
        }
    }
}

fn reaches_chunk(bb: &BoundingBox, chunk: ChunkPos) -> bool {
    bb.max_x >= chunk.x * 16
        && bb.min_x <= chunk.x * 16 + 15
        && bb.max_z >= chunk.z * 16
        && bb.min_z <= chunk.z * 16 + 15
}

/// The eye rolls of `chunk`'s stream when `offset` draws precede the portal room's: bit `l` set
/// when roll `l` is an eye.
fn roll_eyes(world_seed: i64, chunk: ChunkPos, offset: u32) -> u16 {
    let mut random = WorldgenRandom::new(0);
    let decoration = random.set_decoration_seed(world_seed, chunk.x * 16, chunk.z * 16);
    random.set_feature_seed(decoration, STRONGHOLD_SLOT, STRONGHOLD_STEP);
    for _ in 0..offset {
        random.next_float();
    }
    (0..FRAMES).fold(0u16, |eyes, l| {
        eyes | u16::from(random.next_float() > 0.9) << l
    })
}

impl SeedState {
    /// Certifies the portal of `stronghold`, which must be generated at the game's start chunk.
    pub fn certificate(&mut self, stronghold: &Stronghold, required: u32) -> Certificate {
        let mut chunks = Vec::new();
        let mut planned = BTreeSet::new();
        for req in portal_eye_requirements(stronghold)
            .into_iter()
            .filter(|req| req.eye_mask != 0)
        {
            let (chunk, unported) = self.chunk_certificate(stronghold, &req);
            planned.extend(unported);
            chunks.push(chunk);
        }
        let mut unported = BTreeMap::new();
        for (.., name) in planned {
            *unported.entry(name).or_default() += 1;
        }
        let deterministic = chunks.iter().all(|c| c.dependence.is_none());
        let mut certificate = Certificate {
            world_seed: self.world_seed(),
            required,
            verdict: Verdict::OrderDependent,
            chunks,
            unported,
        };
        if deterministic {
            certificate.verdict = if certificate.passing() == 1 {
                Verdict::Certified
            } else {
                Verdict::Failed
            };
        }
        certificate
    }

    /// The chunk's outcomes, and the unported features planned in its 3x3.
    fn chunk_certificate(
        &mut self,
        stronghold: &Stronghold,
        req: &ChunkEyeReq,
    ) -> (ChunkCertificate, Vec<PlannedAt>) {
        let chunk = ChunkPos::new(req.chunk_x, req.chunk_z);
        let drawing = self.drawing_cells(stronghold, chunk);
        let watch: Vec<[i32; 3]> = drawing.iter().map(|&(cell, _)| cell).collect();
        let mut unported = Vec::new();
        let mut cells = Vec::new();
        let mut dependence = None;
        let mut airs = vec![Vec::new()];
        if !watch.is_empty() {
            let certified = self.certify_cells(stronghold, chunk, &[], watch.clone());
            cells = drawing
                .iter()
                .enumerate()
                .map(|(i, &(pos, piece))| ShellCell {
                    pos,
                    piece,
                    piece_id: stronghold.pieces[piece].kind.id(),
                    carved_air: certified.carved_air[i],
                    writer: certified.writers[i].clone(),
                })
                .collect();
            let (analysis, hooked) = self.analyze_cells(stronghold, chunk, &watch);
            let Analysis {
                verdict,
                alone,
                unported: attempted,
                ..
            } = analysis;
            unported = attempted
                .into_iter()
                .map(|(at, planned)| (at.x, at.z, planned.step, planned.index, planned.name))
                .collect();
            match verdict {
                OrderVerdict::Deterministic { outcome } => airs = vec![outcome.air],
                OrderVerdict::OrderDependent {
                    chunks,
                    outcomes,
                    unmodelled,
                } => {
                    let enumerated = !outcomes.is_empty();
                    airs = if enumerated {
                        outcomes.into_iter().map(|outcome| outcome.air).collect()
                    } else {
                        vec![alone.air]
                    };
                    let opaque = chunks
                        .iter()
                        .map(|&neighbour| {
                            let mut kinds = Vec::new();
                            if stronghold
                                .pieces
                                .iter()
                                .any(|piece| reaches_chunk(&piece.bb, neighbour))
                            {
                                kinds.push("stronghold-pieces");
                            }
                            if hooked.city_chunks.contains(&neighbour) {
                                kinds.push("ancient-city");
                            }
                            if hooked.trial_unsupported.contains(&neighbour) {
                                kinds.push("trial-chamber-piece-not-ported");
                            }
                            (neighbour, kinds)
                        })
                        .filter(|(_, kinds)| !kinds.is_empty())
                        .collect();
                    dependence = Some(Dependence {
                        neighbours: chunks,
                        enumerated,
                        unmodelled,
                        opaque,
                    });
                }
            }
        }
        let world_seed = self.world_seed();
        let outcomes = airs
            .into_iter()
            .map(|air| {
                let air_draws = air.iter().filter(|&&a| a).count() as u32;
                let exact_offset = req.draw_offset.saturating_sub(air_draws);
                ChunkOutcome {
                    eyes: roll_eyes(world_seed, chunk, exact_offset),
                    air,
                    air_draws,
                    exact_offset,
                }
            })
            .collect();
        let certificate = ChunkCertificate {
            chunk,
            frames: req.eye_mask,
            scanned_offset: req.draw_offset,
            cells,
            outcomes,
            dependence,
        };
        (certificate, unported)
    }
}

/// Certifies the stronghold of `world_seed` that the game starts at `start`.
///
/// # Errors
///
/// If the Minecraft jar the worldgen data is read from cannot be found or read.
pub fn certify_portal(
    world_seed: i64,
    start: ChunkPos,
    required: u32,
) -> Result<Certificate, &'static DataError> {
    let mut state = SeedState::try_new(world_seed)?;
    let stronghold = generate_stronghold(world_seed, start.x, start.z);
    Ok(state.certificate(&stronghold, required))
}
