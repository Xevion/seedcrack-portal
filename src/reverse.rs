//! Reverse lookup: Find world seeds from portal seeds
//! 
//! Given a set of valid portal seeds, find which world seeds
//! could produce those portal seeds at their stronghold positions.

use std::collections::HashSet;
use rayon::prelude::*;
use crate::stronghold::{derive_portal_seed, generate_stronghold_positions};

/// Result of finding a world seed that produces a matching portal seed
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldSeedMatch {
    pub world_seed: i64,
    pub stronghold_index: usize,
    pub chunk_x: i32,
    pub chunk_z: i32,
    pub block_x: i32,
    pub block_z: i32,
    pub portal_seed: i64,
}

impl WorldSeedMatch {
    pub fn new(
        world_seed: i64,
        stronghold_index: usize,
        chunk_x: i32,
        chunk_z: i32,
        portal_seed: i64,
    ) -> Self {
        let block_x = chunk_x * 16 + 8;
        let block_z = chunk_z * 16 + 8;
        Self {
            world_seed,
            stronghold_index,
            chunk_x,
            chunk_z,
            block_x,
            block_z,
            portal_seed,
        }
    }
}

/// Find world seeds that produce portal seeds matching the valid set.
/// 
/// Search process:
/// - Given ~281 valid portal seeds (12/12 eyes, 1 in 1 trillion)
/// - Search world seeds to find which produce those portal seeds at their strongholds
/// 
/// For each world seed:
/// 1. Calculate all 128 stronghold positions
/// 2. Derive the portal seed for each stronghold
/// 3. Check if that portal seed exists in the valid set
/// 4. If match found, record the world seed + coordinates
/// 
/// # Arguments
/// * `valid_portal_seeds` - HashSet of portal seeds that produce 12/12 eyes
/// * `start_world_seed` - Starting world seed to check (inclusive)
/// * `end_world_seed` - Ending world seed to check (exclusive)
/// 
/// # Returns
/// Vector of all matches found in the range
#[allow(dead_code)] // Legacy implementation, replaced by LookupSearcher trait
pub fn find_world_seeds(
    valid_portal_seeds: &HashSet<i64>,
    start_world_seed: i64,
    end_world_seed: i64,
) -> Vec<WorldSeedMatch> {
    let count = (end_world_seed - start_world_seed) as u64;
    let num_threads = rayon::current_num_threads();
    
    // Batch world seeds into chunks for better cache efficiency
    // Each chunk should be large enough to amortize thread overhead
    // but small enough to allow dynamic load balancing
    let chunk_size = 10_000u64.max(count / (num_threads as u64 * 4));
    let num_chunks = count.div_ceil(chunk_size);

    (0..num_chunks)
        .into_par_iter()
        .flat_map(|chunk_idx| {
            let chunk_offset = chunk_idx * chunk_size;
            let seeds_in_chunk = (count - chunk_offset).min(chunk_size);
            let mut local_results = Vec::new();

            for i in 0..seeds_in_chunk {
                let world_seed = start_world_seed.wrapping_add((chunk_offset + i) as i64);
                
                // Generate all 128 stronghold positions for this world seed
                let strongholds = generate_stronghold_positions(world_seed);

                // Check each stronghold position
                for (index, pos) in strongholds.iter().enumerate() {
                    // Derive the portal seed for this stronghold
                    let portal_seed = derive_portal_seed(world_seed, pos.x, pos.z);

                    // Check if this portal seed is valid (12/12 eyes)
                    if valid_portal_seeds.contains(&portal_seed) {
                        local_results.push(WorldSeedMatch::new(
                            world_seed,
                            index,
                            pos.x,
                            pos.z,
                            portal_seed,
                        ));
                    }
                }
            }

            local_results
        })
        .collect()
}

/// Load valid portal seeds from a file (one seed per line)
#[allow(dead_code)] // Alternative API for external consumers
pub fn load_portal_seeds_from_file(path: &std::path::Path) -> std::io::Result<HashSet<i64>> {
    use std::fs::File;
    use std::io::{BufRead, BufReader};

    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut seeds = HashSet::new();

    for line in reader.lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        match line.parse::<i64>() {
            Ok(seed) => {
                seeds.insert(seed);
            }
            Err(e) => {
                eprintln!("Warning: Failed to parse seed '{}': {}", line, e);
            }
        }
    }

    Ok(seeds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_world_seeds_basic() {
        // Create a small set of valid portal seeds
        let mut valid_seeds = HashSet::new();
        
        // For world seed 0, stronghold 0 is at chunk (-13, -106)
        // Calculate its portal seed and add to valid set
        let portal_seed_0_0 = derive_portal_seed(0, -13, -106);
        valid_seeds.insert(portal_seed_0_0);

        // Search world seeds 0-10
        let matches = find_world_seeds(&valid_seeds, 0, 10);

        // Should find at least world seed 0, stronghold 0
        let found = matches.iter().any(|m| {
            m.world_seed == 0 && m.stronghold_index == 0 && m.portal_seed == portal_seed_0_0
        });
        assert!(found, "Should find world seed 0 with matching portal seed");
    }

    #[test]
    fn test_find_world_seeds_multiple_matches() {
        let mut valid_seeds = HashSet::new();

        // Add portal seeds from world seed 0 and world seed 1's actual strongholds
        let positions_0 = generate_stronghold_positions(0);
        let positions_1 = generate_stronghold_positions(1);
        
        let portal_0_0 = derive_portal_seed(0, positions_0[0].x, positions_0[0].z);
        let portal_1_0 = derive_portal_seed(1, positions_1[0].x, positions_1[0].z);
        
        valid_seeds.insert(portal_0_0);
        valid_seeds.insert(portal_1_0);

        let matches = find_world_seeds(&valid_seeds, 0, 10);

        // Should find both matches
        assert!(matches.iter().any(|m| m.world_seed == 0), "Should find world seed 0");
        assert!(matches.iter().any(|m| m.world_seed == 1), "Should find world seed 1");
    }

    #[test]
    fn test_find_world_seeds_no_matches() {
        let mut valid_seeds = HashSet::new();
        // Add a seed that won't match anything in range 0-10
        valid_seeds.insert(123456789);

        let matches = find_world_seeds(&valid_seeds, 0, 10);

        // Should find no matches
        assert!(matches.is_empty(), "Should find no matches");
    }

    #[test]
    fn test_world_seed_match_coordinates() {
        let m = WorldSeedMatch::new(12345, 5, 100, -50, 999999);

        assert_eq!(m.world_seed, 12345);
        assert_eq!(m.stronghold_index, 5);
        assert_eq!(m.chunk_x, 100);
        assert_eq!(m.chunk_z, -50);
        assert_eq!(m.block_x, 1608); // 100 * 16 + 8
        assert_eq!(m.block_z, -792); // -50 * 16 + 8
        assert_eq!(m.portal_seed, 999999);
    }

    #[test]
    fn test_multiple_strongholds_per_world_seed() {
        let mut valid_seeds = HashSet::new();

        // Add portal seeds from multiple strongholds in same world
        let positions = generate_stronghold_positions(0);
        for pos in positions.iter().take(3) {
            let portal = derive_portal_seed(0, pos.x, pos.z);
            valid_seeds.insert(portal);
        }

        let matches = find_world_seeds(&valid_seeds, 0, 1);

        // Should find 3 matches (all for world seed 0)
        assert_eq!(matches.len(), 3);
        assert!(matches.iter().all(|m| m.world_seed == 0));
        
        // Should have stronghold indices 0, 1, 2
        let indices: HashSet<_> = matches.iter().map(|m| m.stronghold_index).collect();
        assert_eq!(indices.len(), 3);
        assert!(indices.contains(&0));
        assert!(indices.contains(&1));
        assert!(indices.contains(&2));
    }
}
