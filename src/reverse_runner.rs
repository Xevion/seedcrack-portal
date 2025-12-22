//! Reverse lookup runner - finds matching world seeds from valid portal seeds

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use indicatif::{ProgressBar, ProgressStyle};

use crate::backends::BackendSelector;
use crate::checkpoint::Checkpoint;
use crate::cli::OutputMode;
use crate::reverse_searcher::ReverseSearcher;
use crate::parse::{format_count_human, format_number};
use crate::progress::ProgressDisplay;

/// Load portal seeds from file
pub fn load_portal_seeds(path: &Path) -> Result<HashSet<i64>, String> {
    if !path.exists() {
        return Err(format!("Input file '{}' does not exist", path.display()));
    }

    let file = File::open(path)
        .map_err(|e| format!("Failed to open '{}': {}", path.display(), e))?;
    let reader = BufReader::new(file);

    let mut seeds = HashSet::new();
    for (line_num, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| format!("Error reading line {}: {}", line_num + 1, e))?;
        let line = line.trim();

        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let seed: i64 = line
            .parse()
            .map_err(|e| format!("Invalid seed on line {}: '{}' ({})", line_num + 1, line, e))?;

        seeds.insert(seed);
    }

    if seeds.is_empty() {
        return Err(format!("No valid portal seeds found in '{}'", path.display()));
    }

    Ok(seeds)
}



/// Select the appropriate reverse searcher based on flags and availability
fn select_reverse_searcher(
    force_cpu: bool,
    force_gpu: bool,
    threads: Option<usize>,
) -> Result<Box<dyn ReverseSearcher>, String> {
    let selector = BackendSelector::new(force_cpu, force_gpu, threads, OutputMode::Normal);
    selector.select_reverse_searcher()
}

/// Run the reverse lookup phase with progress tracking
#[allow(clippy::too_many_arguments)]
pub fn run_reverse_lookup(
    input_path: &Path,
    output_path: &Path,
    start: i64,
    count: Option<u64>,
    end: Option<i64>,
    checkpoint_path: &Path,
    resume: bool,
    threads: Option<usize>,
    bench: bool,
    force_cpu: bool,
    force_gpu: bool,
) -> Result<(), String> {
    // Select backend
    let searcher = select_reverse_searcher(force_cpu, force_gpu, threads)?;

    // Load portal seeds
    eprintln!("Loading portal seeds from '{}'...", input_path.display());
    let portal_seeds = load_portal_seeds(input_path)?;
    eprintln!("  Loaded {} valid portal seeds", format_number(portal_seeds.len() as u64));

    // Determine search range
    let search_end = if let Some(e) = end {
        e
    } else if let Some(c) = count {
        start.wrapping_add(c as i64)
    } else {
        281_474_976_710_656i64 // Full portal seed search space (2^48)
    };

    let total_seeds = (search_end.wrapping_sub(start)) as u64;

    // Handle resume
    let (actual_start, initial_found) = if resume && checkpoint_path.exists() {
        match fs::read_to_string(checkpoint_path) {
            Ok(json) => match serde_json::from_str::<Checkpoint>(&json) {
                Ok(checkpoint) => {
                    eprintln!("Resuming from checkpoint:");
                    eprintln!("  Progress: {:.1}% complete", 
                        (checkpoint.seeds_checked as f64 / total_seeds as f64) * 100.0);
                    eprintln!("  Checked: {} world seeds", format_count_human(checkpoint.seeds_checked));
                    eprintln!("  Found: {} matches", checkpoint.seeds_found);
                    (checkpoint.current_position, checkpoint.seeds_found)
                }
                Err(_) => {
                    eprintln!("Warning: Could not parse checkpoint, starting from beginning");
                    (start, 0)
                }
            },
            Err(_) => {
                eprintln!("Warning: Could not read checkpoint, starting from beginning");
                (start, 0)
            }
        }
    } else {
        (start, 0)
    };

    // Benchmark mode: quick throughput test
    if bench {
        eprintln!("\nBenchmark Mode - Testing lookup throughput");
        eprintln!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        eprintln!("Backend: {}", searcher.description());
        eprintln!("Portal seeds: {}", format_number(portal_seeds.len() as u64));
        
        let bench_count = 10_000_000u64; // 10M world seeds
        let bench_start = Instant::now();
        
        let portal_seeds_vec: Vec<i64> = portal_seeds.iter().copied().collect();
        let result = searcher.reverse_lookup(&portal_seeds_vec, actual_start, bench_count)?;
        
        let elapsed = bench_start.elapsed();
        let seeds_per_sec = (bench_count as f64 / elapsed.as_secs_f64()) as u64;
        
        eprintln!("\nBenchmark Results:");
        eprintln!("  Checked: {} world seeds", format_count_human(bench_count));
        eprintln!("  Found: {} matches", result.matches.len());
        eprintln!("  Time: {:.2}s", elapsed.as_secs_f64());
        eprintln!("  Throughput: {}/sec ({:.2}M/sec)", 
            format_count_human(seeds_per_sec),
            seeds_per_sec as f64 / 1_000_000.0
        );
        
        // Estimate full search time (2^48 seeds)
        let full_search_space = 281_474_976_710_656u64; // FULL_SEARCH_SPACE
        let full_search_secs = full_search_space as f64 / seeds_per_sec as f64;
        let days = (full_search_secs / 86400.0) as u64;
        let hours = ((full_search_secs % 86400.0) / 3600.0) as u64;
        let mins = ((full_search_secs % 3600.0) / 60.0) as u64;
        
        eprintln!("\nEstimated full search time (2^48 = {} seeds):", format_count_human(full_search_space));
        eprintln!("  {}d {}h {}m", days, hours, mins);
        
        return Ok(());
    }

    // Full search mode
    eprintln!("\nWorld Seed Lookup");
    eprintln!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    eprintln!("Finding matching world seeds with 12/12 portal eyes");
    eprintln!("Backend: {}", searcher.description());
    eprintln!("Range: {} to {}", start, search_end);
    eprintln!("Total: {} world seeds ({})", format_number(total_seeds), format_count_human(total_seeds));
    eprintln!("Portal DB: {} valid portal seeds", format_number(portal_seeds.len() as u64));
    eprintln!("Checkpoint: every 5s → {}", checkpoint_path.display());
    eprintln!("Output: {}", output_path.display());

    // Setup progress tracking
    let pb = ProgressBar::new(total_seeds);
    pb.set_style(
        ProgressStyle::default_bar()
            .template("{msg}\n{bar:60.cyan/blue}\n{prefix}")
            .unwrap()
            .progress_chars("█▓▒░ "),
    );
    let mut progress_display = ProgressDisplay::new(searcher.description(), total_seeds);

    // Atomic counters
    let checked = Arc::new(AtomicU64::new((actual_start - start) as u64));
    let found_count = Arc::new(AtomicU64::new(initial_found));
    let running = Arc::new(AtomicBool::new(true));

    // Signal handler for graceful shutdown
    let running_clone = running.clone();
    ctrlc::set_handler(move || {
        running_clone.store(false, Ordering::SeqCst);
    })
    .map_err(|e| format!("Failed to set signal handler: {}", e))?;

    // Open output file (append mode)
    let output_file = Arc::new(std::sync::Mutex::new(
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(output_path)
            .map_err(|e| format!("Failed to open output file: {}", e))?,
    ));

    // Checkpoint tracking
    let mut last_checkpoint = Instant::now();
    let checkpoint_interval = std::time::Duration::from_secs(5);
    
    // Rate smoothing
    let mut last_progress_time = Instant::now();
    let mut last_progress_count = 0u64;

    // Process in chunks
    const CHUNK_SIZE: u64 = 1_000_000; // 1M world seeds per chunk
    let mut current = actual_start;

    let search_start_time = Instant::now();
    
    // Convert portal seeds to Vec for searcher API
    let portal_seeds_vec: Vec<i64> = portal_seeds.iter().copied().collect();

    while current < search_end && running.load(Ordering::SeqCst) {
        let chunk_end = (current + CHUNK_SIZE as i64).min(search_end);
        let chunk_count = (chunk_end - current) as u64;

        // Search this chunk
        let result = searcher.reverse_lookup(&portal_seeds_vec, current, chunk_count)?;
        let matches = result.matches;

        // Write matches
        if !matches.is_empty() {
            let mut file = output_file.lock().unwrap();
            for m in &matches {
                writeln!(
                    file,
                    "{}  stronghold_{}  chunk=({}, {})  block=({}, {})  portal_seed={}",
                    m.world_seed,
                    m.stronghold_index,
                    m.chunk_x,
                    m.chunk_z,
                    m.block_x,
                    m.block_z,
                    m.portal_seed
                )
                .map_err(|e| format!("Failed to write to output: {}", e))?;
            }
            file.flush()
                .map_err(|e| format!("Failed to flush output: {}", e))?;

            found_count.fetch_add(matches.len() as u64, Ordering::SeqCst);
        }

        // Update progress
        checked.fetch_add(chunk_count, Ordering::SeqCst);
        let total_checked = checked.load(Ordering::SeqCst);
        let total_found = found_count.load(Ordering::SeqCst);
        
        // Always update progress bar position
        pb.inc(chunk_count);
        
        // Calculate rate and update display text at ~20 FPS (50ms intervals)
        let now = Instant::now();
        let time_delta = now.duration_since(last_progress_time).as_secs_f64();
        if time_delta >= 0.05 {
            let count_delta = total_checked - last_progress_count;
            let current_rate = count_delta as f64 / time_delta;
            
            // Update enhanced progress display text
            let header = progress_display.render_header(
                total_checked,
                current_rate,
                total_found,
            );
            let footer = progress_display.render_checkpoint(checkpoint_interval.as_secs());
            pb.set_message(header);
            pb.set_prefix(footer);
            
            last_progress_time = now;
            last_progress_count = total_checked;
        }

        // Checkpoint
        if last_checkpoint.elapsed() >= checkpoint_interval {
            let checkpoint = Checkpoint::new(
                start,
                search_end,
                current + chunk_count as i64,
                total_checked,
                total_found,
                "Lookup",
            );

            let json = serde_json::to_string_pretty(&checkpoint)
                .map_err(|e| format!("Failed to serialize checkpoint: {}", e))?;
            fs::write(checkpoint_path, json)
                .map_err(|e| format!("Failed to write checkpoint: {}", e))?;

            // Update progress display checkpoint timestamp
            progress_display.mark_checkpoint();
            last_checkpoint = Instant::now();
        }

        current = chunk_end;
    }

    pb.finish_with_message("Search complete");

    let total_checked = checked.load(Ordering::SeqCst);
    let total_found = found_count.load(Ordering::SeqCst);
    let elapsed = search_start_time.elapsed();

    let seeds_per_sec = total_checked as f64 / elapsed.as_secs_f64();
    
    eprintln!();
    eprintln!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    eprintln!("Search complete!");
    eprintln!("  Time: {:.2?}", elapsed);
    eprintln!("  Speed: {:.2}M seeds/sec", seeds_per_sec / 1_000_000.0);
    eprintln!("  Checked: {} world seeds", format_count_human(total_checked));
    eprintln!("  Found: {} world seeds with 12/12 eyes", total_found);
    eprintln!("  Results saved to: {}", output_path.display());

    // Clean up checkpoint on successful completion
    if current >= search_end {
        let _ = fs::remove_file(checkpoint_path);
    }

    Ok(())
}
