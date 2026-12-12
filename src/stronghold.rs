//! Stronghold ring positions and `setLargeFeatureSeed` for Minecraft 1.21.11.

use crate::rng::LegacyRandom;

/// Chunk position (X, Z coordinates in chunk space)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    /// Convert chunk coordinates to block coordinates (center of chunk)
    pub fn to_block_pos(&self) -> (i32, i32) {
        (self.x * 16 + 8, self.z * 16 + 8)
    }
}

/// Minecraft 1.21.11 stronghold configuration
const STRONGHOLD_DISTANCE: i32 = 32; // Distance between rings (in chunks)
const STRONGHOLD_SPREAD: i32 = 3; // Initial number of strongholds in first ring
const STRONGHOLD_COUNT: i32 = 128; // Total strongholds

/// A stronghold's ring position and the seed of the random its biome search draws from.
///
/// Both depend only on the low 48 bits of the world seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingStronghold {
    pub ring: ChunkPos,
    pub search_seed: i64,
}

/// Generate all stronghold positions for a given world seed.
pub fn generate_stronghold_positions(world_seed: i64) -> Vec<ChunkPos> {
    generate_ring_strongholds(world_seed)
        .into_iter()
        .map(|stronghold| stronghold.ring)
        .collect()
}

/// Generate every stronghold's ring position and biome search seed for a given world seed.
///
/// Based on `ConcentricRingsStructurePlacement::generateRingPositions` from MC 1.21.11
///
/// The algorithm places strongholds in concentric rings:
/// - Ring 0: 3 strongholds at ~1,408-2,688 blocks from origin
/// - Ring 1: 6 strongholds at ~4,480-5,760 blocks
/// - Ring 2: 10 strongholds at ~7,552-8,832 blocks
/// - Continues up to 128 strongholds total
#[inline]
pub fn generate_ring_strongholds(world_seed: i64) -> Vec<RingStronghold> {
    let mut positions = Vec::with_capacity(STRONGHOLD_COUNT as usize);

    // For strongholds, the concentricRingsSeed equals the world seed
    // (no structure-specific salt applied)
    let concentric_rings_seed = world_seed;

    let mut rng = LegacyRandom::new(concentric_rings_seed);
    let mut angle = rng.next_double() * std::f64::consts::PI * 2.0;

    let mut current_ring_index = 0;
    let mut strongholds_in_current_ring = 0;
    let mut strongholds_per_ring = STRONGHOLD_SPREAD;

    for i in 0..STRONGHOLD_COUNT {
        // Calculate distance from origin
        // Formula: 4 * distance + distance * ringIndex * 6 + randomOffset
        let distance = 4.0 * f64::from(STRONGHOLD_DISTANCE)
            + f64::from(STRONGHOLD_DISTANCE) * f64::from(current_ring_index) * 6.0
            + (rng.next_double() - 0.5) * (f64::from(STRONGHOLD_DISTANCE) * 2.5);

        let chunk_x = java_round(angle.cos() * distance) as i32;
        let chunk_z = java_round(angle.sin() * distance) as i32;

        // ChunkGeneratorStructureState: randomSource.fork() seeds the search with one nextLong
        positions.push(RingStronghold {
            ring: ChunkPos::new(chunk_x, chunk_z),
            search_seed: rng.next_long(),
        });

        // Advance angle for next stronghold in ring
        angle += (std::f64::consts::PI * 2.0) / f64::from(strongholds_per_ring);

        strongholds_in_current_ring += 1;
        if strongholds_in_current_ring >= strongholds_per_ring {
            // Move to next ring
            current_ring_index += 1;
            strongholds_in_current_ring = 0;

            // Increase strongholds per ring: k += 2*k/(m+1)
            strongholds_per_ring += 2 * strongholds_per_ring / (current_ring_index + 1);
            strongholds_per_ring = strongholds_per_ring.min(STRONGHOLD_COUNT - i);

            // Random angle offset for new ring
            angle += rng.next_double() * std::f64::consts::PI * 2.0;
        }
    }

    positions
}

/// `Math.round`: half up, exact where `floor(x + 0.5)` is not.
pub(crate) fn java_round(value: f64) -> i64 {
    let floor = value.floor();
    (if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }) as i64
}

/// Calculate the large feature seed for a stronghold at given chunk position.
///
/// Based on `WorldgenRandom::setLargeFeatureSeed` from MC 1.21.11
///
/// This seeds the Legacy random that lays out the stronghold's pieces.
pub fn calculate_large_feature_seed(world_seed: i64, chunk_x: i32, chunk_z: i32) -> i64 {
    let mut rng = LegacyRandom::new(world_seed);
    let m = rng.next_long();
    let n = rng.next_long();

    // Java: (long)chunkX * m ^ (long)chunkZ * n ^ worldSeed
    // XOR operator has lower precedence than multiplication in Java
    (i64::from(chunk_x).wrapping_mul(m) ^ i64::from(chunk_z).wrapping_mul(n)) ^ world_seed
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert2::assert;

    #[test]
    fn test_large_feature_seed_derivation() {
        // (world_seed, chunk_x, chunk_z, expected seed) from WorldgenRandom.setLargeFeatureSeed
        let test_cases = [
            (0i64, -13, -106, -28314041289952900i64),
            (0i64, 128, 55, -6153437946591599406i64),
            (0i64, -106, 79, -8867980367085333390i64),
            (0i64, -145, 270, -893595116860860628i64),
        ];

        for (world_seed, chunk_x, chunk_z, expected) in test_cases {
            assert!(calculate_large_feature_seed(world_seed, chunk_x, chunk_z) == expected);
        }
    }

    #[test]
    fn test_chunk_to_block_conversion() {
        let (block_x, block_z) = ChunkPos::new(10, -5).to_block_pos();
        assert!((block_x, block_z) == (168, -72));
    }
}
