//! World seed reverse lookup abstraction
//! Provides unified interface for CPU and GPU-based world seed reverse lookup

use std::fmt;
use crate::reverse::WorldSeedMatch;

/// Result of a world seed reverse lookup batch
#[derive(Debug, Clone)]
pub struct ReverseResult {
    /// World seed matches found (world_seed + coordinates + portal_seed)
    pub matches: Vec<WorldSeedMatch>,
    /// Number of world seeds actually checked in this batch
    #[allow(dead_code)] // Used for validation and debugging
    pub world_seeds_checked: u64,
}

/// Trait for world seed reverse lookup implementations (CPU/GPU)
pub trait ReverseSearcher: Send + Sync {
    /// Search a batch of consecutive world seeds to find matches
    /// 
    /// For each world seed in the range [start_world_seed, start_world_seed + count):
    /// 1. Generate all 128 stronghold positions
    /// 2. Derive the portal seed for each stronghold
    /// 3. Check if that portal seed exists in valid_portal_seeds
    /// 4. Return all matches found
    fn reverse_lookup(
        &self,
        valid_portal_seeds: &[i64],
        start_world_seed: i64,
        count: u64,
    ) -> Result<ReverseResult, String>;

    /// Get the name of this reverse searcher implementation
    fn name(&self) -> &str;

    /// Get a description of the searcher's backend
    fn description(&self) -> String;

    /// Check if this searcher is available on the current system
    fn is_available() -> bool
    where
        Self: Sized;
}

/// Display implementation for searcher info
impl fmt::Display for dyn ReverseSearcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name(), self.description())
    }
}
