//! CPU-based world seed reverse lookup using Rayon for parallelism

use rayon::prelude::*;
use std::collections::HashSet;

use crate::reverse::WorldSeedMatch;
use crate::reverse_searcher::{ReverseResult, ReverseSearcher};
use crate::stronghold::{derive_portal_seed, generate_stronghold_positions};

/// CPU-based multi-threaded world seed reverse lookup
pub struct CpuReverseSearcher {
    num_threads: usize,
}

impl CpuReverseSearcher {
    /// Create a new CPU reverse searcher using all available cores
    pub fn new() -> Result<Self, String> {
        Self::with_threads(None)
    }

    /// Create a CPU reverse searcher with a specific thread count
    pub fn with_threads(num_threads: Option<usize>) -> Result<Self, String> {
        let threads = match num_threads {
            Some(n) => {
                if n == 0 {
                    return Err("Thread count must be at least 1".to_string());
                }
                // Try to configure global thread pool (may fail if already configured)
                // This is expected and acceptable - rayon will use existing pool
                rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build_global()
                    .ok();
                n
            }
            None => rayon::current_num_threads(),
        };

        Ok(Self { num_threads: threads })
    }
}

impl Default for CpuReverseSearcher {
    fn default() -> Self {
        Self::new().expect("CPU reverse searcher should always be available")
    }
}

impl ReverseSearcher for CpuReverseSearcher {
    fn reverse_lookup(
        &self,
        valid_portal_seeds: &[i64],
        start_world_seed: i64,
        count: u64,
    ) -> Result<ReverseResult, String> {
        // Convert slice to HashSet for O(1) lookups
        let portal_set: HashSet<i64> = valid_portal_seeds.iter().copied().collect();

        // Batch world seeds into chunks for better cache efficiency
        let chunk_size = 10_000u64.max(count / (self.num_threads as u64 * 4));
        let num_chunks = count.div_ceil(chunk_size);

        let matches: Vec<WorldSeedMatch> = (0..num_chunks)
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
                        if portal_set.contains(&portal_seed) {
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
            .collect();

        Ok(ReverseResult {
            matches,
            world_seeds_checked: count,
        })
    }

    fn name(&self) -> &str {
        "CPU"
    }

    fn description(&self) -> String {
        format!("Multi-threaded CPU ({} threads)", self.num_threads)
    }

    fn is_available() -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_reverse_searcher_creation() {
        let searcher = CpuReverseSearcher::new();
        assert!(searcher.is_ok());
    }

    #[test]
    fn test_cpu_reverse_lookup() {
        let searcher = CpuReverseSearcher::new().unwrap();

        // Get portal seed for world seed 0, stronghold 0
        let positions = generate_stronghold_positions(0);
        let portal_seed = derive_portal_seed(0, positions[0].x, positions[0].z);

        let valid_seeds = vec![portal_seed];
        let result = searcher.reverse_lookup(&valid_seeds, 0, 10);
        assert!(result.is_ok());

        let result = result.unwrap();
        assert_eq!(result.world_seeds_checked, 10);

        // Should find at least world seed 0
        let found = result
            .matches
            .iter()
            .any(|m| m.world_seed == 0 && m.portal_seed == portal_seed);
        assert!(found);
    }

    #[test]
    fn test_cpu_with_threads() {
        // Note: Global thread pool may already be configured by other tests
        // This test verifies the searcher is created successfully
        let searcher = CpuReverseSearcher::with_threads(Some(4));
        assert!(searcher.is_ok());
        
        // Verify the searcher was created
        let searcher = searcher.unwrap();
        assert_eq!(searcher.name(), "CPU");
    }

    #[test]
    fn test_cpu_zero_threads_fails() {
        let searcher = CpuReverseSearcher::with_threads(Some(0));
        assert!(searcher.is_err());
    }
}
