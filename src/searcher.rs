//! Seed searcher abstraction
//! Provides unified interface for CPU and GPU-based seed searching

use std::fmt;

/// Result of a seed search batch
#[derive(Debug, Clone)]
pub struct SearchResult {
    /// Seeds that matched the portal criteria (12/12 eyes)
    pub found_seeds: Vec<i64>,
    /// Number of seeds actually checked in this batch
    #[allow(dead_code)] // Used in main.rs for progress reporting and benchmarking
    pub seeds_checked: u64,
}

/// Trait for seed searching implementations (CPU/GPU)
pub trait SeedSearcher: Send + Sync {
    /// Search a batch of consecutive seeds starting from `start_seed`
    /// Returns all seeds where the portal has 12/12 eyes filled
    fn search_batch(&self, start_seed: i64, count: u64) -> Result<SearchResult, String>;

    /// Get the name of this searcher implementation
    fn name(&self) -> &str;

    /// Get a description of the searcher's backend
    fn description(&self) -> String;

    /// Check if this searcher is available on the current system
    #[allow(dead_code)] // Used in main.rs via CudaSearcher::is_available() and CpuSearcher::is_available()
    fn is_available() -> bool
    where
        Self: Sized;
}

/// Display implementation for searcher info
impl fmt::Display for dyn SeedSearcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name(), self.description())
    }
}
