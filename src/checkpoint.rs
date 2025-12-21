//! Checkpoint management for resumable seed searches

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

/// Read checkpoint file to get last completed seed
pub fn read_checkpoint(path: &Path) -> Option<i64> {
    if !path.exists() {
        return None;
    }

    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);
    let last_line = reader.lines().filter_map(|l| l.ok()).last()?;

    last_line
        .strip_prefix("checkpoint ")
        .and_then(|s| s.parse::<i64>().ok())
}

/// Write checkpoint atomically (write to temp file then rename)
pub fn write_checkpoint(path: &Path, seed: i64) -> std::io::Result<()> {
    let temp_path = path.with_extension("tmp");
    let mut file = File::create(&temp_path)?;
    writeln!(file, "checkpoint {}", seed)?;
    file.flush()?;
    std::fs::rename(&temp_path, path)?;
    Ok(())
}
