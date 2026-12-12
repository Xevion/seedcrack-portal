//! Stronghold position calculation and seed derivation for Minecraft 1.21.11
//!
//! This module implements the exact logic from Minecraft's Java code for:
//! - Concentric rings stronghold placement
//! - Seed derivation: world_seed + chunk_pos -> portal_seed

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

/// Generate all stronghold positions for a given world seed.
///
/// Based on `ConcentricRingsStructurePlacement::generateRingPositions` from MC 1.21.11
///
/// The algorithm places strongholds in concentric rings:
/// - Ring 0: 3 strongholds at ~1,408-2,688 blocks from origin
/// - Ring 1: 6 strongholds at ~4,480-5,760 blocks
/// - Ring 2: 10 strongholds at ~7,552-8,832 blocks
/// - Continues up to 128 strongholds total
#[inline]
pub fn generate_stronghold_positions(world_seed: i64) -> Vec<ChunkPos> {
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
        let distance = 4.0 * STRONGHOLD_DISTANCE as f64
            + STRONGHOLD_DISTANCE as f64 * current_ring_index as f64 * 6.0
            + (rng.next_double() - 0.5) * (STRONGHOLD_DISTANCE as f64 * 2.5);

        // Convert polar to cartesian (in chunk coordinates)
        // Math.round rounds half up, unlike f64::round
        let chunk_x = (angle.cos() * distance + 0.5).floor() as i32;
        let chunk_z = (angle.sin() * distance + 0.5).floor() as i32;

        positions.push(ChunkPos::new(chunk_x, chunk_z));

        // ChunkGeneratorStructureState: randomSource.fork() draws a nextLong per stronghold
        rng.next_long();

        // Advance angle for next stronghold in ring
        angle += (std::f64::consts::PI * 2.0) / strongholds_per_ring as f64;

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
    ((chunk_x as i64).wrapping_mul(m) ^ (chunk_z as i64).wrapping_mul(n)) ^ world_seed
}

/// Derive the portal seed from world seed and stronghold chunk position.
/// 
/// This is the 48-bit seed used to initialize the XoroshiroRandomSource
/// which performs the 12 portal eye checks.
/// 
/// Derivation: world_seed + chunk_pos -> portal_seed (via large_feature_seed)
#[inline]
pub fn derive_portal_seed(world_seed: i64, chunk_x: i32, chunk_z: i32) -> i64 {
    calculate_large_feature_seed(world_seed, chunk_x, chunk_z)
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(
                calculate_large_feature_seed(world_seed, chunk_x, chunk_z),
                expected
            );
        }
    }

    #[test]
    fn test_chunk_to_block_conversion() {
        let (block_x, block_z) = ChunkPos::new(10, -5).to_block_pos();
        assert_eq!((block_x, block_z), (168, -72));
    }
}
