//! Which cells of a stronghold's earlier pieces are air when it places, from the ports alone.
//!
//! The chain is the carver (noise stage, aquifer, beardifier, carvers) for the terrain, the
//! mineshaft and trial chamber ports for the structures that decorate the chunk first, and the
//! feature ports for the chunk's own decoration. Nothing here reads a recorded game snapshot.

mod certificate;
mod hook;
mod terrain;

use std::collections::HashSet;

use crate::biome::DataError;
use crate::carver::{Adaptation, Carvers, TerrainPiece, shell_cells};
use crate::features::order::{self, Analysis};
use crate::features::{Decorator, FeatureTerrain, Planned};
use crate::stronghold::ChunkPos;
use crate::stronghold_gen::{PieceKind, Stronghold, portal_eye_requirements};
use crate::structures::jigsaw::JigsawStarts;
use crate::structures::mineshaft::Mineshafts;
use crate::structures::trial_chambers::TrialChambers;

pub use certificate::{
    Certificate, ChunkCertificate, ChunkOutcome, Dependence, ShellCell, Verdict, certify_portal,
};
pub use hook::{ChainStructures, HookReport};
pub use terrain::ChainTerrain;

/// What the chain says about one chunk of a stronghold.
#[derive(Debug)]
pub struct Certified {
    pub chunk: ChunkPos,
    /// The surface cells of the pieces before the portal room that lie in the chunk.
    pub watch: Vec<[i32; 3]>,
    /// Whether each watched cell is air when the stronghold places, with the chunk decorated
    /// alone (no neighbour decorated first).
    pub air: Vec<bool>,
    /// The same cells as the carvers left them, before any decoration.
    pub carved_air: Vec<bool>,
    pub report: HookReport,
    /// Planned features of the chunk that the port does not run.
    pub unported: Vec<Planned>,
    /// For each watched cell, the feature or structure that last changed it before the stronghold.
    pub writers: Vec<Option<String>>,
}

/// Everything the chain keeps for one world seed, reusable across its strongholds.
pub struct SeedState {
    world_seed: i64,
    carvers: Carvers,
    decorator: Decorator,
    mineshafts: Mineshafts,
    trial: TrialChambers,
    city: JigsawStarts,
    terrain_trial: JigsawStarts,
    terrain_city: JigsawStarts,
}

fn boxes_of(stronghold: &Stronghold) -> Vec<([i32; 3], [i32; 3])> {
    stronghold
        .pieces
        .iter()
        .map(|piece| {
            let b = piece.bb;
            ([b.min_x, b.min_y, b.min_z], [b.max_x, b.max_y, b.max_z])
        })
        .collect()
}

/// The portal chunks, in the order the stronghold lists them: those that hold a frame.
pub fn eye_chunks(stronghold: &Stronghold) -> Vec<ChunkPos> {
    portal_eye_requirements(stronghold)
        .into_iter()
        .filter(|req| req.eye_mask != 0)
        .map(|req| ChunkPos::new(req.chunk_x, req.chunk_z))
        .collect()
}

fn build_terrain<'a>(
    carvers: &'a mut Carvers,
    trial: &'a mut JigsawStarts,
    city: &'a mut JigsawStarts,
    stronghold: &Stronghold,
) -> ChainTerrain<'a> {
    let pieces = stronghold
        .pieces
        .iter()
        .map(|piece| TerrainPiece {
            min: [piece.bb.min_x, piece.bb.min_y, piece.bb.min_z],
            max: [piece.bb.max_x, piece.bb.max_y, piece.bb.max_z],
            adaptation: Adaptation::Bury,
            ground_level_delta: 0,
        })
        .collect();
    ChainTerrain::new(carvers, pieces, vec![trial, city])
}

impl SeedState {
    pub fn try_new(world_seed: i64) -> Result<Self, &'static DataError> {
        Ok(Self {
            world_seed,
            carvers: Carvers::try_new(world_seed)?,
            decorator: Decorator::try_new(world_seed)?,
            mineshafts: Mineshafts::try_new(world_seed)?,
            trial: TrialChambers::try_new(world_seed)?,
            city: JigsawStarts::ancient_cities(world_seed)?,
            terrain_trial: JigsawStarts::trial_chambers(world_seed)?,
            terrain_city: JigsawStarts::ancient_cities(world_seed)?,
        })
    }

    /// The cells of the pieces before the portal room that the stronghold's shell holds in `chunk`.
    pub fn watch_cells(&self, stronghold: &Stronghold, chunk: ChunkPos) -> Vec<[i32; 3]> {
        let config = self.carvers.config();
        let mut seen = HashSet::new();
        stronghold.pieces[..stronghold.portal_room]
            .iter()
            .flat_map(|piece| shell_cells(&piece.bb, chunk, config))
            .filter(|&cell| seen.insert(cell))
            .collect()
    }

    pub const fn world_seed(&self) -> i64 {
        self.world_seed
    }

    /// The shell cells of `chunk` that draw from its stream when they are not air, each with the
    /// index of its piece: every piece before the portal room except filler corridors, which
    /// place their blocks without a selector box.
    pub fn drawing_cells(
        &self,
        stronghold: &Stronghold,
        chunk: ChunkPos,
    ) -> Vec<([i32; 3], usize)> {
        let config = self.carvers.config();
        let mut seen = HashSet::new();
        stronghold.pieces[..stronghold.portal_room]
            .iter()
            .enumerate()
            .filter(|(_, piece)| !matches!(piece.kind, PieceKind::FillerCorridor { .. }))
            .flat_map(|(index, piece)| {
                shell_cells(&piece.bb, chunk, config)
                    .into_iter()
                    .map(move |cell| (cell, index))
            })
            .filter(|&(cell, _)| seen.insert(cell))
            .collect()
    }

    /// Decorates `chunk` alone and reads the stronghold's shell cells in it.
    ///
    /// `stronghold` must come from `generate_stronghold` at the game's start chunk: its pieces
    /// bend the terrain around them. `chunk` is any chunk that holds portal frames
    /// ([`eye_chunks`]), not only the first.
    pub fn certify(&mut self, stronghold: &Stronghold, chunk: ChunkPos) -> Certified {
        self.certify_after(stronghold, chunk, &[])
    }

    /// Like [`SeedState::certify`] with the chunks of `earlier` decorated completely first.
    pub fn certify_after(
        &mut self,
        stronghold: &Stronghold,
        chunk: ChunkPos,
        earlier: &[ChunkPos],
    ) -> Certified {
        let watch = self.watch_cells(stronghold, chunk);
        self.certify_cells(stronghold, chunk, earlier, watch)
    }

    /// [`SeedState::certify_after`] over the given cells instead of the whole shell.
    pub fn certify_cells(
        &mut self,
        stronghold: &Stronghold,
        chunk: ChunkPos,
        earlier: &[ChunkPos],
        watch: Vec<[i32; 3]>,
    ) -> Certified {
        let terrain = build_terrain(
            &mut self.carvers,
            &mut self.terrain_trial,
            &mut self.terrain_city,
            stronghold,
        );
        let mut hook = ChainStructures::new(
            chunk,
            &mut self.mineshafts,
            &mut self.trial,
            &mut self.city,
            boxes_of(stronghold),
        );
        let carved_air = watch
            .iter()
            .map(|&[x, y, z]| terrain.block(x, y, z).is_air())
            .collect();
        let alone = order::decorate_after(
            &mut self.decorator,
            &terrain,
            earlier,
            chunk,
            &watch,
            &mut hook,
        );
        Certified {
            chunk,
            watch,
            air: alone.outcome.air,
            carved_air,
            report: hook.report,
            unported: alone
                .unported
                .into_iter()
                .map(|(_, planned)| planned)
                .collect(),
            writers: alone.writers,
        }
    }

    /// The decoration-order analysis of `chunk` over the chain's terrain and structures.
    pub fn analyze(
        &mut self,
        stronghold: &Stronghold,
        chunk: ChunkPos,
    ) -> (Analysis, Vec<[i32; 3]>, HookReport) {
        let watch = self.watch_cells(stronghold, chunk);
        let (analysis, report) = self.analyze_cells(stronghold, chunk, &watch);
        (analysis, watch, report)
    }

    /// [`SeedState::analyze`] over the given cells instead of the whole shell.
    pub fn analyze_cells(
        &mut self,
        stronghold: &Stronghold,
        chunk: ChunkPos,
        watch: &[[i32; 3]],
    ) -> (Analysis, HookReport) {
        let terrain = build_terrain(
            &mut self.carvers,
            &mut self.terrain_trial,
            &mut self.terrain_city,
            stronghold,
        );
        let mut hook = ChainStructures::new(
            chunk,
            &mut self.mineshafts,
            &mut self.trial,
            &mut self.city,
            boxes_of(stronghold),
        );
        let analysis = order::analyze(&mut self.decorator, &terrain, chunk, watch, &mut hook);
        (analysis, hook.report)
    }
}
