//! Checkpoint management for resumable seed searches
//! Uses JSON format with metadata to prevent conflicts and enable smart resumption

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Checkpoint data structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    /// Search range identifier (hash of start+end to detect conflicts)
    pub range_id: String,
    /// Starting seed of the original search
    pub search_start: i64,
    /// Ending seed of the original search (exclusive)
    pub search_end: i64,
    /// Current position (next seed to check)
    pub current_position: i64,
    /// Total seeds checked so far
    pub seeds_checked: u64,
    /// Number of matching seeds found
    pub seeds_found: u64,
    /// Timestamp of checkpoint creation (Unix epoch seconds)
    pub timestamp: u64,
    /// Backend used (CPU/GPU)
    pub backend: String,
}

impl Checkpoint {
    /// Create a new checkpoint
    pub fn new(
        search_start: i64,
        search_end: i64,
        current_position: i64,
        seeds_checked: u64,
        seeds_found: u64,
        backend: &str,
    ) -> Self {
        let range_id = Self::compute_range_id(search_start, search_end);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        Self {
            range_id,
            search_start,
            search_end,
            current_position,
            seeds_checked,
            seeds_found,
            timestamp,
            backend: backend.to_string(),
        }
    }

    /// Compute a unique identifier for a search range
    fn compute_range_id(start: i64, end: i64) -> String {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut hasher = DefaultHasher::new();
        start.hash(&mut hasher);
        end.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    /// Check if this checkpoint matches the given search range
    pub fn matches_range(&self, start: i64, end: i64) -> bool {
        self.range_id == Self::compute_range_id(start, end)
    }

    /// Calculate progress percentage
    pub fn progress_percent(&self) -> f64 {
        let total = self.search_end.wrapping_sub(self.search_start) as u64;
        if total == 0 {
            return 100.0;
        }
        (self.seeds_checked as f64 / total as f64) * 100.0
    }

    /// Calculate remaining seeds
    #[allow(dead_code)] // Used in tests and useful for external API consumers
    pub fn remaining_seeds(&self) -> u64 {
        let total = self.search_end.wrapping_sub(self.search_start) as u64;
        total.saturating_sub(self.seeds_checked)
    }
}

/// Read checkpoint from file
pub fn read_checkpoint(path: &Path) -> Option<Checkpoint> {
    if !path.exists() {
        return None;
    }

    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

/// Write checkpoint atomically (write to temp file then rename)
pub fn write_checkpoint(path: &Path, checkpoint: &Checkpoint) -> std::io::Result<()> {
    let temp_path = path.with_extension("tmp");
    let json = serde_json::to_string_pretty(checkpoint)?;
    
    let mut file = File::create(&temp_path)?;
    file.write_all(json.as_bytes())?;
    file.flush()?;
    
    fs::rename(&temp_path, path)?;
    Ok(())
}

/// Validate checkpoint against current search parameters
/// Returns Ok(()) if checkpoint is valid, Err with description if not
pub fn validate_checkpoint(
    checkpoint: &Checkpoint,
    search_start: i64,
    search_end: i64,
) -> Result<(), String> {
    // Check if ranges match
    if !checkpoint.matches_range(search_start, search_end) {
        return Err(format!(
            "Checkpoint range mismatch!\n  \
            Checkpoint covers: {} to {}\n  \
            Current search: {} to {}\n  \
            This may indicate overlapping or different search ranges.",
            checkpoint.search_start, checkpoint.search_end, search_start, search_end
        ));
    }

    // Check if checkpoint is before the search range (invalid state)
    if checkpoint.current_position < search_start {
        return Err("Checkpoint position is before search start".to_string());
    }

    // Check if checkpoint position is way beyond the search range (corrupted)
    if checkpoint.current_position > search_end {
        return Err(format!(
            "Checkpoint position ({}) is beyond search end ({})",
            checkpoint.current_position, search_end
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_checkpoint_creation() {
        let cp = Checkpoint::new(0, 1_000_000, 500_000, 500_000, 42, "CPU");
        assert_eq!(cp.search_start, 0);
        assert_eq!(cp.search_end, 1_000_000);
        assert_eq!(cp.current_position, 500_000);
        assert_eq!(cp.seeds_found, 42);
    }

    #[test]
    fn test_range_matching() {
        let cp = Checkpoint::new(0, 1_000_000, 500_000, 500_000, 42, "CPU");
        assert!(cp.matches_range(0, 1_000_000));
        assert!(!cp.matches_range(0, 2_000_000));
        assert!(!cp.matches_range(100, 1_000_000));
    }

    #[test]
    fn test_progress_calculation() {
        let cp = Checkpoint::new(0, 1_000_000, 500_000, 500_000, 42, "CPU");
        assert_eq!(cp.progress_percent(), 50.0);
        assert_eq!(cp.remaining_seeds(), 500_000);
    }

    #[test]
    fn test_serialization() {
        let cp = Checkpoint::new(0, 1_000_000, 500_000, 500_000, 42, "CPU");
        let json = serde_json::to_string(&cp).unwrap();
        let decoded: Checkpoint = serde_json::from_str(&json).unwrap();
        
        assert_eq!(cp.range_id, decoded.range_id);
        assert_eq!(cp.current_position, decoded.current_position);
    }
}
