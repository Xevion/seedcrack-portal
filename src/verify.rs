//! Seed verification utilities

use serde::Serialize;
use std::fs;
use std::path::Path;

use crate::parse::parse_seed;
use crate::rng::Xoroshiro128PlusPlus;

/// JSON output for machine-readable mode
#[derive(Serialize)]
#[serde(tag = "type")]
pub enum JsonOutput {
    #[serde(rename = "progress")]
    Progress {
        seeds_checked: u64,
        found: u64,
        rate: u64,
        elapsed_sec: u64,
    },
    #[serde(rename = "found")]
    Found { seed: i64, index: u64 },
    #[serde(rename = "complete")]
    Complete {
        total_checked: u64,
        total_found: u64,
        duration_sec: u64,
    },
}

/// Verify a specific seed's portal eye pattern
pub fn verify_seed(seed: i64, detailed: bool, index: Option<usize>) {
    let mut rng = Xoroshiro128PlusPlus::from_seed(seed);
    let eyes = rng.check_portal_eyes();
    let all_eyes = eyes.iter().all(|&e| e);
    let eye_count = eyes.iter().filter(|&&e| e).count();

    let prefix = if let Some(idx) = index {
        format!("{:3}: ", idx + 1)
    } else {
        String::new()
    };

    if detailed {
        println!("{}{:13} (0x{:016X})", prefix, seed, seed as u64);
        for (i, &has_eye) in eyes.iter().enumerate() {
            println!("  Frame {:2}: {}", i, if has_eye { "eye" } else { "empty" });
        }
        println!("  Eyes: {}/12", eye_count);
    } else {
        let status = if all_eyes { "OK" } else { "FAIL" };
        println!("{}{:13} (0x{:016X}): {}", prefix, seed, seed as u64, status);
    }
}

/// Verify seeds from a file or single seed argument
pub fn run_verify(seed: Option<i64>, file: &Path, detailed: bool) -> Result<(), String> {
    if let Some(s) = seed {
        // Verify single seed from argument
        verify_seed(s, detailed, None);
    } else {
        // Read seeds from file
        if !file.exists() {
            return Err(format!("File '{}' does not exist", file.display()));
        }

        let contents = fs::read_to_string(file)
            .map_err(|e| format!("Failed to read file '{}': {}", file.display(), e))?;

        let seeds: Vec<i64> = contents
            .lines()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| {
                parse_seed(line).map_err(|e| {
                    format!("Failed to parse seed '{}': {}", line, e)
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        if seeds.is_empty() {
            return Err(format!(
                "No valid portal seeds found in file '{}'",
                file.display()
            ));
        }

        for (idx, &s) in seeds.iter().enumerate() {
            verify_seed(s, detailed, Some(idx));
        }
    }
    Ok(())
}
