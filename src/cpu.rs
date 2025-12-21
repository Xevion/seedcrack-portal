//! CPU-based seed searching using Rayon for parallelism

use rayon::prelude::*;

use crate::rng::Xoroshiro128PlusPlus;
use crate::searcher::{SearchResult, SeedSearcher};

/// CPU-based multi-threaded seed searcher
pub struct CpuSearcher {
    num_threads: usize,
}

impl CpuSearcher {
    /// Create a new CPU searcher using all available cores
    pub fn new() -> Result<Self, String> {
        Self::with_threads(None)
    }

    /// Create a CPU searcher with a specific thread count
    /// If None, uses all available cores
    pub fn with_threads(num_threads: Option<usize>) -> Result<Self, String> {
        let threads = match num_threads {
            Some(n) => {
                if n == 0 {
                    return Err("Thread count must be at least 1".to_string());
                }
                // Configure rayon thread pool
                rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .build_global()
                    .ok(); // Ignore error if already initialized
                n
            }
            None => rayon::current_num_threads(),
        };
        
        Ok(Self { num_threads: threads })
    }
}

impl Default for CpuSearcher {
    fn default() -> Self {
        Self::new().expect("CPU searcher should always be available")
    }
}

impl SeedSearcher for CpuSearcher {
    fn search_batch(&self, start_seed: i64, count: u64) -> Result<SearchResult, String> {
        // Chunk size tuned for CPU cache efficiency and parallelism balance
        // Each chunk should be large enough to amortize thread overhead
        // but small enough to fit working set in L3 cache
        let chunk_size = 1_000_000u64.max(count / (self.num_threads as u64 * 4));
        let num_chunks = (count + chunk_size - 1) / chunk_size;

        let found_seeds: Vec<i64> = (0..num_chunks)
            .into_par_iter()
            .flat_map(|chunk_idx| {
                let chunk_offset = chunk_idx * chunk_size;
                let seeds_in_chunk = (count - chunk_offset).min(chunk_size);
                let mut local_results = Vec::new();

                for i in 0..seeds_in_chunk {
                    let seed = start_seed.wrapping_add((chunk_offset + i) as i64);
                    let mut rng = Xoroshiro128PlusPlus::from_seed(seed);
                    
                    if rng.check_portal_all_eyes() {
                        local_results.push(seed);
                    }
                }

                local_results
            })
            .collect();

        Ok(SearchResult {
            found_seeds,
            seeds_checked: count,
        })
    }

    fn name(&self) -> &str {
        "CPU"
    }

    fn description(&self) -> String {
        format!("Multi-threaded CPU ({} threads)", self.num_threads)
    }

    fn is_available() -> bool {
        true // CPU is always available
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_searcher_creation() {
        let searcher = CpuSearcher::new();
        assert!(searcher.is_ok());
    }

    #[test]
    fn test_cpu_search_batch() {
        let searcher = CpuSearcher::new().unwrap();
        let result = searcher.search_batch(0, 10_000);
        assert!(result.is_ok());
        
        let result = result.unwrap();
        assert_eq!(result.seeds_checked, 10_000);
        // We don't know exact count, but should be consistent
    }

    #[test]
    fn test_cpu_with_threads() {
        let searcher = CpuSearcher::with_threads(Some(4));
        assert!(searcher.is_ok());
    }

    #[test]
    fn test_cpu_zero_threads_fails() {
        let searcher = CpuSearcher::with_threads(Some(0));
        assert!(searcher.is_err());
    }
    
    #[test]
    fn test_cpu_auto_threads() {
        let searcher = CpuSearcher::with_threads(None);
        assert!(searcher.is_ok());
    }
}
