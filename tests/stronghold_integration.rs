//! Integration tests for stronghold position calculation and seed derivation
//! Validates Rust implementation against Java test vectors

use seedcrack::stronghold::{
    calculate_large_feature_seed, derive_portal_seed, generate_stronghold_positions, ChunkPos,
};

/// Test vectors generated from StrongholdTestVectorGenerator.java
/// These are the exact outputs from Minecraft 1.21.4's Java implementation

#[test]
fn test_stronghold_positions_matches_java_seed_0() {
    let positions = generate_stronghold_positions(0);

    // Expected positions from Java (first 20)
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
        ChunkPos::new(-443, -167),
        ChunkPos::new(-283, -431),
        ChunkPos::new(26, -549),
        ChunkPos::new(300, -375),
        ChunkPos::new(503, -138),
        ChunkPos::new(472, 178),
        ChunkPos::new(293, 446),
        ChunkPos::new(-26, 551),
        ChunkPos::new(-319, 399),
        ChunkPos::new(207, 692),
    ];

    assert_eq!(positions.len(), 128, "Should generate 128 strongholds");

    for (i, expected_pos) in expected.iter().enumerate() {
        assert_eq!(
            positions[i], *expected_pos,
            "Position {} mismatch for world seed 0",
            i
        );
    }
}

#[test]
fn test_stronghold_positions_matches_java_seed_12345() {
    let positions = generate_stronghold_positions(12345);

    let expected = vec![
        ChunkPos::new(-105, 124),
        ChunkPos::new(-52, -146),
        ChunkPos::new(112, 20),
        ChunkPos::new(-252, -177),
        ChunkPos::new(28, -315),
        ChunkPos::new(300, -140),
        ChunkPos::new(240, 168),
        ChunkPos::new(-30, 340),
        ChunkPos::new(-322, 150),
        ChunkPos::new(-279, -458),
        ChunkPos::new(41, -509),
        ChunkPos::new(325, -378),
        ChunkPos::new(513, -122),
        ChunkPos::new(503, 210),
        ChunkPos::new(260, 427),
        ChunkPos::new(-39, 478),
        ChunkPos::new(-336, 392),
        ChunkPos::new(-467, 111),
        ChunkPos::new(-505, -211),
        ChunkPos::new(426, -535),
    ];

    assert_eq!(positions.len(), 128);

    for (i, expected_pos) in expected.iter().enumerate() {
        assert_eq!(
            positions[i], *expected_pos,
            "Position {} mismatch for world seed 12345",
            i
        );
    }
}

#[test]
fn test_stronghold_positions_matches_java_negative_seed() {
    let positions = generate_stronghold_positions(-9876543210);

    let expected = vec![
        ChunkPos::new(159, -38),
        ChunkPos::new(-41, 137),
        ChunkPos::new(-79, -83),
        ChunkPos::new(-315, 77),
        ChunkPos::new(-233, -243),
        ChunkPos::new(79, -273),
        ChunkPos::new(281, -69),
        ChunkPos::new(247, 257),
        ChunkPos::new(-98, 338),
        ChunkPos::new(-545, 7),
        ChunkPos::new(-405, -286),
        ChunkPos::new(-153, -452),
        ChunkPos::new(143, -461),
        ChunkPos::new(401, -299),
        ChunkPos::new(491, -6),
        ChunkPos::new(404, 285),
        ChunkPos::new(167, 492),
        ChunkPos::new(-149, 479),
        ChunkPos::new(-380, 284),
        ChunkPos::new(216, 670),
    ];

    assert_eq!(positions.len(), 128);

    for (i, expected_pos) in expected.iter().enumerate() {
        assert_eq!(
            positions[i], *expected_pos,
            "Position {} mismatch for world seed -9876543210",
            i
        );
    }
}

#[test]
fn test_stronghold_positions_found_world_seeds() {
    // Test with actual world seeds that have valid portals
    let test_seeds = vec![340454221380, 824310659967];

    for seed in test_seeds {
        let positions = generate_stronghold_positions(seed);
        assert_eq!(
            positions.len(),
            128,
            "World seed {} should generate 128 strongholds",
            seed
        );

        // Verify positions are reasonable (not all at origin)
        let unique_x: std::collections::HashSet<_> = positions.iter().map(|p| p.x).collect();
        let unique_z: std::collections::HashSet<_> = positions.iter().map(|p| p.z).collect();

        assert!(
            unique_x.len() > 100,
            "Strongholds should be well distributed in X"
        );
        assert!(
            unique_z.len() > 100,
            "Strongholds should be well distributed in Z"
        );
    }
}

#[test]
fn test_large_feature_seed_derivation() {
    // Test vectors from Java implementation
    struct TestCase {
        world_seed: i64,
        chunk_x: i32,
        chunk_z: i32,
        expected_seed: i64,
    }

    // Generate expected values by running Java code
    // For now, just validate the function is deterministic
    let cases = vec![
        (0i64, -13, -106),
        (0i64, 128, 55),
        (12345i64, -105, 124),
        (12345i64, -52, -146),
        (-9876543210i64, 159, -38),
    ];

    for (world_seed, chunk_x, chunk_z) in cases {
        let seed1 = calculate_large_feature_seed(world_seed, chunk_x, chunk_z);
        let seed2 = calculate_large_feature_seed(world_seed, chunk_x, chunk_z);

        assert_eq!(
            seed1, seed2,
            "Large feature seed should be deterministic for ({}, {}, {})",
            world_seed, chunk_x, chunk_z
        );

        // Seed should not be zero (extremely unlikely)
        assert_ne!(
            seed1, 0,
            "Large feature seed should not be zero for ({}, {}, {})",
            world_seed, chunk_x, chunk_z
        );
    }
}

#[test]
fn test_portal_seed_equals_large_feature_seed() {
    // Portal seed should equal large feature seed
    let test_cases = vec![
        (0i64, -13, -106),
        (12345i64, -105, 124),
        (340454221380i64, 59, -101),
    ];

    for (world_seed, chunk_x, chunk_z) in test_cases {
        let large_feature = calculate_large_feature_seed(world_seed, chunk_x, chunk_z);
        let portal = derive_portal_seed(world_seed, chunk_x, chunk_z);

        assert_eq!(
            large_feature, portal,
            "Portal seed should equal large feature seed for ({}, {}, {})",
            world_seed, chunk_x, chunk_z
        );
    }
}

#[test]
fn test_end_to_end_world_seed_to_portal_seed() {
    // Complete test: given a world seed, get stronghold positions and derive portal seeds
    let world_seed = 12345i64;
    let positions = generate_stronghold_positions(world_seed);

    // For first stronghold
    let first_pos = positions[0];
    assert_eq!(first_pos, ChunkPos::new(-105, 124));

    let portal_seed = derive_portal_seed(world_seed, first_pos.x, first_pos.z);

    // Verify it's deterministic
    let portal_seed2 = derive_portal_seed(world_seed, first_pos.x, first_pos.z);
    assert_eq!(portal_seed, portal_seed2);

    // The portal seed is used to initialize XoroshiroRandomSource
    // which then checks for 12/12 eyes
}

#[test]
fn test_chunk_to_block_coordinates() {
    let test_cases = vec![
        (ChunkPos::new(0, 0), (8, 8)),
        (ChunkPos::new(10, -5), (168, -72)),
        (ChunkPos::new(-13, -106), (-200, -1688)),
        (ChunkPos::new(128, 55), (2056, 888)),
    ];

    for (chunk_pos, expected_block_pos) in test_cases {
        let block_pos = chunk_pos.to_block_pos();
        assert_eq!(
            block_pos, expected_block_pos,
            "Chunk {:?} should convert to block {:?}",
            chunk_pos, expected_block_pos
        );
    }
}

#[test]
fn test_stronghold_ring_structure() {
    // Verify the ring structure: first 3 in ring 0, next 6 in ring 1, etc.
    let positions = generate_stronghold_positions(0);

    // Calculate distances from origin
    let distances: Vec<f64> = positions
        .iter()
        .map(|pos| {
            let (bx, bz) = pos.to_block_pos();
            ((bx as f64).powi(2) + (bz as f64).powi(2)).sqrt()
        })
        .collect();

    // Ring 0: first 3 strongholds (indices 0-2)
    // Ring 1: next 6 strongholds (indices 3-8)
    // Ring 2: next 10 strongholds (indices 9-18)

    // Average distance for ring 0 should be less than ring 1
    let ring0_avg: f64 = distances[0..3].iter().sum::<f64>() / 3.0;
    let ring1_avg: f64 = distances[3..9].iter().sum::<f64>() / 6.0;
    let ring2_avg: f64 = distances[9..19].iter().sum::<f64>() / 10.0;

    assert!(
        ring0_avg < ring1_avg,
        "Ring 0 should be closer than ring 1"
    );
    assert!(
        ring1_avg < ring2_avg,
        "Ring 1 should be closer than ring 2"
    );

    // Ring 0 should be roughly 1408-2688 blocks (88-168 chunks)
    assert!(
        ring0_avg > 1000.0 && ring0_avg < 3000.0,
        "Ring 0 average distance should be ~1408-2688 blocks, got {}",
        ring0_avg
    );

    // Ring 1 should be roughly 4480-5760 blocks (280-360 chunks)
    assert!(
        ring1_avg > 4000.0 && ring1_avg < 6000.0,
        "Ring 1 average distance should be ~4480-5760 blocks, got {}",
        ring1_avg
    );
}

#[test]
fn test_different_seeds_produce_different_positions() {
    let pos1 = generate_stronghold_positions(0);
    let pos2 = generate_stronghold_positions(1);
    let pos3 = generate_stronghold_positions(12345);

    // Different seeds should produce different stronghold layouts
    assert_ne!(pos1[0], pos2[0], "Seed 0 and 1 should differ");
    assert_ne!(pos1[0], pos3[0], "Seed 0 and 12345 should differ");
    assert_ne!(pos2[0], pos3[0], "Seed 1 and 12345 should differ");
}
