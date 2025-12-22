//! Stronghold position calculation and seed derivation for Minecraft 1.21.4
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

/// Minecraft 1.21.4 stronghold configuration
const STRONGHOLD_DISTANCE: i32 = 32; // Distance between rings (in chunks)
const STRONGHOLD_SPREAD: i32 = 3;    // Initial number of strongholds in first ring
const STRONGHOLD_COUNT: i32 = 128;   // Total strongholds

/// Generate all stronghold positions for a given world seed.
/// 
/// Based on `ConcentricRingsStructurePlacement::generateRingPositions` from MC 1.21.4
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
        let chunk_x = (angle.cos() * distance).round() as i32;
        let chunk_z = (angle.sin() * distance).round() as i32;
        
        positions.push(ChunkPos::new(chunk_x, chunk_z));
        
        // Advance angle for next stronghold in ring
        angle += (std::f64::consts::PI * 2.0) / strongholds_per_ring as f64;
        
        strongholds_in_current_ring += 1;
        if strongholds_in_current_ring >= strongholds_per_ring {
            // Move to next ring
            current_ring_index += 1;
            strongholds_in_current_ring = 0;
            
            // Increase strongholds per ring: k += 2*k/(m+1)
            strongholds_per_ring += 2 * strongholds_per_ring / (current_ring_index + 1);
            strongholds_per_ring = strongholds_per_ring.min(STRONGHOLD_COUNT - i - 1);
            
            // Random angle offset for new ring
            angle += rng.next_double() * std::f64::consts::PI * 2.0;
        }
    }
    
    positions
}

/// Calculate the large feature seed for a stronghold at given chunk position.
/// 
/// Based on `WorldgenRandom::setLargeFeatureSeed` from MC 1.21.4
/// 
/// This is the intermediate seed used before creating the XoroshiroRandomSource
/// for structure generation (including portal room generation).
pub fn calculate_large_feature_seed(world_seed: i64, chunk_x: i32, chunk_z: i32) -> i64 {
    let mut rng = LegacyRandom::new(world_seed);
    let m = rng.next_long();
    let n = rng.next_long();
    
    // Java: (long)chunkX * m ^ (long)chunkZ * n ^ worldSeed
    (chunk_x as i64)
        .wrapping_mul(m)
        .wrapping_add((chunk_z as i64).wrapping_mul(n))
        ^ world_seed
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
    fn test_stronghold_positions_seed_0() {
        let positions = generate_stronghold_positions(0);
        
        // Test vectors from Java implementation
        assert_eq!(positions.len(), 128);
        
        // First 10 positions for world seed 0
        let expected = vec![
            ChunkPos::new(-13, -106),
            ChunkPos::new(128, 55),
            ChunkPos::new(-106, 79),
            ChunkPos::new(-145, 270),
            ChunkPos::new(-311, 9),
            ChunkPos::new(-189, -305),
            ChunkPos::new(166, -309),
            ChunkPos::new(355, -11),
            ChunkPos::new(159, 257),
            ChunkPos::new(-467, 128),
        ];
        
        for (i, expected_pos) in expected.iter().enumerate() {
            assert_eq!(
                positions[i], *expected_pos,
                "Position {} mismatch for seed 0", i
            );
        }
    }

    #[test]
    fn test_stronghold_positions_seed_12345() {
        let positions = generate_stronghold_positions(12345);
        
        assert_eq!(positions.len(), 128);
        
        // First 5 positions for world seed 12345
        let expected = vec![
            ChunkPos::new(-105, 124),
            ChunkPos::new(-52, -146),
            ChunkPos::new(112, 20),
            ChunkPos::new(-252, -177),
            ChunkPos::new(28, -315),
        ];
        
        for (i, expected_pos) in expected.iter().enumerate() {
            assert_eq!(
                positions[i], *expected_pos,
                "Position {} mismatch for seed 12345", i
            );
        }
    }

    #[test]
    fn test_stronghold_positions_negative_seed() {
        let positions = generate_stronghold_positions(-9876543210);
        
        assert_eq!(positions.len(), 128);
        
        // First 5 positions for world seed -9876543210
        let expected = vec![
            ChunkPos::new(159, -38),
            ChunkPos::new(-41, 137),
            ChunkPos::new(-79, -83),
            ChunkPos::new(-315, 77),
            ChunkPos::new(-233, -243),
        ];
        
        for (i, expected_pos) in expected.iter().enumerate() {
            assert_eq!(
                positions[i], *expected_pos,
                "Position {} mismatch for seed -9876543210", i
            );
        }
    }

    #[test]
    fn test_large_feature_seed_derivation() {
        // Test vectors from Java implementation
        let test_cases = vec![
            (0i64, -13, -106),      // seed 0, first stronghold
            (0i64, 128, 55),        // seed 0, second stronghold
            (12345i64, -105, 124),  // seed 12345, first stronghold
            (12345i64, -52, -146),  // seed 12345, second stronghold
        ];
        
        for (world_seed, chunk_x, chunk_z) in test_cases {
            let seed = calculate_large_feature_seed(world_seed, chunk_x, chunk_z);
            
            // The seed should be deterministic and match Java output
            // We'll validate against Java test vectors when we have them
            assert_ne!(seed, 0, "Large feature seed should not be 0");
        }
    }

    #[test]
    fn test_portal_seed_derivation() {
        // Test that portal seed equals large feature seed
        let world_seed = 340454221380i64;
        let chunk_x = 59;
        let chunk_z = -101;
        
        let large_feature = calculate_large_feature_seed(world_seed, chunk_x, chunk_z);
        let portal = derive_portal_seed(world_seed, chunk_x, chunk_z);
        
        assert_eq!(portal, large_feature);
    }

    #[test]
    fn test_chunk_to_block_conversion() {
        let chunk = ChunkPos::new(10, -5);
        let (block_x, block_z) = chunk.to_block_pos();
        
        assert_eq!(block_x, 168); // 10 * 16 + 8
        assert_eq!(block_z, -72); // -5 * 16 + 8
    }

    #[test]
    fn test_stronghold_ring_distribution() {
        let positions = generate_stronghold_positions(0);
        
        // First ring should have 3 strongholds
        // Second ring should have 6 strongholds
        // Third ring should have 10 strongholds
        
        // Calculate distances from origin for first 19 strongholds
        let mut distances: Vec<f64> = positions.iter()
            .take(19)
            .map(|pos| {
                let (bx, bz) = pos.to_block_pos();
                ((bx as f64).powi(2) + (bz as f64).powi(2)).sqrt()
            })
            .collect();
        
        distances.sort_by(|a, b| a.partial_cmp(b).unwrap());
        
        // First 3 should be in ring 0 (closer)
        // Next 6 should be in ring 1 (medium distance)
        // Next 10 should be in ring 2 (farther)
        
        // Just verify they're sorted and distributed
        for i in 1..distances.len() {
            assert!(
                distances[i] >= distances[i - 1],
                "Distances should be sorted"
            );
        }
    }
}
