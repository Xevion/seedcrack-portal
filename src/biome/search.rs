//! The stronghold biome search of `ChunkGeneratorStructureState`.

use std::sync::OnceLock;

use super::climate::{LastResult, SearchTree};
use super::data::{DataError, RingsPlacement, WorldgenData};
use super::overworld::overworld_parameters;
use super::sampler::ClimateSampler;
use crate::rng::LegacyRandom;
use crate::stronghold::{ChunkPos, java_round};

/// `BiomeSource.findBiomeHorizontal`'s radius in blocks.
const SEARCH_RADIUS_BLOCKS: i32 = 112;
/// Quarts along one side of the square the search scans.
const SEARCH_SIDE: i32 = 2 * (SEARCH_RADIUS_BLOCKS >> 2) + 1;
/// Quarts the search scans around one ring position.
pub const SEARCH_QUARTS: u32 = (SEARCH_SIDE * SEARCH_SIDE) as u32;

/// The quart the search visits at `position` of its scan: rows of rising z, each in rising x.
fn search_quart(ring: ChunkPos, position: u32) -> (i32, i32) {
    let radius = SEARCH_RADIUS_BLOCKS >> 2;
    let center_x = ((ring.x << 4) + 8) >> 2;
    let center_z = ((ring.z << 4) + 8) >> 2;
    let position = position as i32;
    (
        center_x - radius + position % SEARCH_SIDE,
        center_z - radius + position / SEARCH_SIDE,
    )
}

/// The start chunk when the search settles on the quart at `position` of its scan.
pub(super) fn search_chunk(ring: ChunkPos, position: u32) -> ChunkPos {
    let (quart_x, quart_z) = search_quart(ring, position);
    ChunkPos::new((quart_x << 2) >> 4, (quart_z << 2) >> 4)
}

/// The overworld parameter list, its search tree and which entries the stronghold set prefers.
#[derive(Debug)]
pub struct OverworldBiomes {
    tree: SearchTree,
    names: Vec<&'static str>,
    preferred: Vec<bool>,
}

impl OverworldBiomes {
    /// The list for the jar's preferred stronghold biomes, built once.
    pub fn global() -> Result<&'static Self, &'static DataError> {
        static BIOMES: OnceLock<OverworldBiomes> = OnceLock::new();
        if let Some(built) = BIOMES.get() {
            return Ok(built);
        }
        let data = WorldgenData::global()?;
        Ok(BIOMES.get_or_init(|| {
            let entries = overworld_parameters();
            let points: Vec<_> = entries.iter().map(|(point, _)| *point).collect();
            Self {
                tree: SearchTree::new(&points),
                names: entries.iter().map(|&(_, name)| name).collect(),
                preferred: entries
                    .iter()
                    .map(|&(_, name)| data.preferred_biomes.contains(name))
                    .collect(),
            }
        }))
    }

    /// `Climate.ParameterList.findValue`: the biome name nearest to a target.
    pub fn find(
        &self,
        target: &super::climate::TargetPoint,
        last: &mut LastResult,
    ) -> &'static str {
        self.names[self.tree.search(target, last)]
    }

    fn is_preferred(&self, target: &super::climate::TargetPoint, last: &mut LastResult) -> bool {
        self.preferred[self.tree.search(target, last)]
    }
}

/// One stronghold's ring position and the stream its biome search draws from.
#[derive(Debug, Clone, Copy)]
struct RingEntry {
    ring: ChunkPos,
    search_seed: i64,
}

/// Replays `generateRingPositions`' random stream for every position.
fn ring_entries(world_seed: i64, rings: RingsPlacement) -> Vec<RingEntry> {
    let RingsPlacement {
        distance,
        mut spread,
        count,
    } = rings;
    let mut random = LegacyRandom::new(world_seed);
    let mut angle = random.next_double() * std::f64::consts::PI * 2.0;
    let (mut on_ring, mut ring_index) = (0, 0);
    let mut entries = Vec::with_capacity(count as usize);
    for n in 0..count {
        let reach = f64::from(4 * distance + distance * ring_index * 6)
            + (random.next_double() - 0.5) * (f64::from(distance) * 2.5);
        let x = java_round(angle.cos() * reach) as i32;
        let z = java_round(angle.sin() * reach) as i32;
        // fork(): the search random is a legacy source seeded by one nextLong
        let search_seed = random.next_long();
        entries.push(RingEntry {
            ring: ChunkPos::new(x, z),
            search_seed,
        });
        angle += (std::f64::consts::PI * 2.0) / f64::from(spread);
        on_ring += 1;
        if on_ring == spread {
            ring_index += 1;
            on_ring = 0;
            spread += 2 * spread / (ring_index + 1);
            spread = spread.min(count - n);
            angle += random.next_double() * std::f64::consts::PI * 2.0;
        }
    }
    entries
}

/// A stronghold's real start chunk and how it was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The ring position before the biome search.
    pub ring: ChunkPos,
    /// The start chunk after it; equal to `ring` when no preferred biome was in range.
    pub start: ChunkPos,
    /// Quarts of the searched square whose biome is preferred.
    pub preferred_quarts: u32,
}

/// Computes stronghold placements for one world seed, reusing its climate sampler.
#[derive(Debug, Clone)]
pub struct StrongholdFinder {
    sampler: ClimateSampler,
    biomes: &'static OverworldBiomes,
    entries: Vec<RingEntry>,
}

impl StrongholdFinder {
    /// # Panics
    ///
    /// If the Minecraft jar the worldgen data is read from cannot be found or read.
    pub fn new(world_seed: i64) -> Self {
        Self::try_new(world_seed).unwrap_or_else(|why| panic!("{why}"))
    }

    pub fn try_new(world_seed: i64) -> Result<Self, &'static DataError> {
        let data = WorldgenData::global()?;
        Ok(Self {
            sampler: ClimateSampler::try_new(world_seed)?,
            biomes: OverworldBiomes::global()?,
            entries: ring_entries(world_seed, data.rings),
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn climate(&mut self) -> &mut ClimateSampler {
        &mut self.sampler
    }

    /// The ring position of stronghold `index`, with no biome search.
    pub fn ring_position(&self, index: usize) -> ChunkPos {
        self.entries[index].ring
    }

    /// `findBiomeHorizontal` over the whole quart square around stronghold `index`.
    pub fn placement(&mut self, index: usize) -> Placement {
        let RingEntry { ring, search_seed } = self.entries[index];
        let mut random = LegacyRandom::new(search_seed);
        let mut last = LastResult::default();
        let mut found = None;
        let mut matches = 0_u32;
        for position in 0..SEARCH_QUARTS {
            let (quart_x, quart_z) = search_quart(ring, position);
            let target = self.sampler.sample(quart_x, 0, quart_z);
            if !self.biomes.is_preferred(&target, &mut last) {
                continue;
            }
            if found.is_none() || random.next_int_bounded(matches as i32 + 1) == 0 {
                found = Some(position);
            }
            matches += 1;
        }
        Placement {
            ring,
            start: found.map_or(ring, |position| search_chunk(ring, position)),
            preferred_quarts: matches,
        }
    }

    /// Whether the first `count` quarts the search visits around stronghold `index` are all
    /// in a preferred biome.
    pub fn leads_with_preferred(&mut self, index: usize, count: u32) -> bool {
        let ring = self.entries[index].ring;
        let mut last = LastResult::default();
        (0..count).all(|position| {
            let (quart_x, quart_z) = search_quart(ring, position);
            let target = self.sampler.sample(quart_x, 0, quart_z);
            self.biomes.is_preferred(&target, &mut last)
        })
    }

    pub fn placements(&mut self) -> Vec<Placement> {
        (0..self.len()).map(|index| self.placement(index)).collect()
    }
}

/// The real start chunk of stronghold `index` (0..128) in a world.
///
/// # Panics
///
/// If `index` is out of range, or the Minecraft jar the worldgen data is read from cannot be
/// found or read (set `MC_JAR` to point at one).
pub fn stronghold_start_chunk(world_seed: i64, index: usize) -> ChunkPos {
    StrongholdFinder::new(world_seed).placement(index).start
}

/// The real start chunks of all strongholds in a world, in ring order.
pub fn stronghold_start_chunks(world_seed: i64) -> Vec<ChunkPos> {
    StrongholdFinder::new(world_seed)
        .placements()
        .into_iter()
        .map(|placement| placement.start)
        .collect()
}

#[cfg(test)]
mod tests {
    use assert2::check;

    use super::*;
    use crate::stronghold::{RingStronghold, generate_ring_strongholds};

    const COUNTS: RingsPlacement = RingsPlacement {
        distance: 32,
        spread: 3,
        count: 128,
    };

    /// The replayed ring stream gives the positions and search seeds the scan computes on its own.
    #[test]
    fn ring_replay_matches_the_scan_strongholds() {
        for seed in [
            0,
            1,
            -1,
            42,
            12345,
            -4_009_611_042_014_201_934,
            i64::MAX,
            i64::MIN,
        ] {
            let replayed: Vec<RingStronghold> = ring_entries(seed, COUNTS)
                .iter()
                .map(|entry| RingStronghold {
                    ring: entry.ring,
                    search_seed: entry.search_seed,
                })
                .collect();
            check!(replayed == generate_ring_strongholds(seed), "seed {seed}");
        }
    }
}
