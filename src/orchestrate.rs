//! Search orchestration - handles the main portal seed search workflow

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use indicatif::{ProgressBar, ProgressStyle};
use serde::Serialize;

use crate::backends::BackendSelector;
use crate::checkpoint::{read_checkpoint, validate_checkpoint, write_checkpoint, Checkpoint};
use crate::cli::{OutputMode, SearchMode};
use crate::parse::{format_count_human, format_number};
use crate::progress::{ExponentialMovingAverage, ProgressDisplay};
use crate::searcher::SeedSearcher;

/// Full Minecraft seed space: 2^48 seeds
const FULL_SEARCH_SPACE: u64 = 281_474_976_710_656;

/// Default search count: full Minecraft seed space (2^48)
const DEFAULT_COUNT: u64 = FULL_SEARCH_SPACE;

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

/// Arguments for the search command (extracted for easier passing)
pub struct SearchArgs {
    pub start: i64,
    pub count: Option<u64>,
    pub end: Option<i64>,
    pub mode: Option<SearchMode>,
    pub checkpoint: PathBuf,
    pub resume: bool,
    pub checkpoint_interval: u64,
    pub output: PathBuf,
    pub output_mode: OutputMode,
    pub cpu: bool,
    pub gpu: bool,
    pub threads: Option<usize>,
    pub dry_run: bool,
    pub no_prompt: bool,
    pub validate_gpu: bool,
}

/// Select the appropriate searcher based on CLI flags and availability
pub fn select_searcher(
    use_gpu: bool,
    use_cpu: bool,
    threads: Option<usize>,
    output_mode: OutputMode,
) -> Result<Box<dyn SeedSearcher>, String> {
    let selector = BackendSelector::new(use_cpu, use_gpu, threads, output_mode);
    selector.select_portal_searcher()
}

/// Determine if the user explicitly specified search parameters
fn has_explicit_search_params(args: &SearchArgs) -> bool {
    args.start != 0 || args.count.is_some() || args.end.is_some() || args.mode.is_some()
}

/// Check for and handle existing checkpoint with smart auto-resume
fn handle_checkpoint_resumption(
    args: &SearchArgs,
    checkpoint_path: &Path,
    search_start: i64,
    search_end: i64,
) -> Result<Option<Checkpoint>, String> {
    if !checkpoint_path.exists() {
        return Ok(None);
    }

    let checkpoint = read_checkpoint(checkpoint_path)
        .ok_or_else(|| "Failed to read checkpoint file".to_string())?;

    let user_specified_params = has_explicit_search_params(args);
    
    // Validate checkpoint against current search parameters
    if let Err(e) = validate_checkpoint(&checkpoint, search_start, search_end) {
        // Checkpoint doesn't match current parameters
        if args.output_mode != OutputMode::Quiet && args.output_mode != OutputMode::Json {
            eprintln!("Warning: {}", e);
            eprintln!();
            
            if !args.no_prompt {
                eprintln!("Continue with new search (will overwrite checkpoint)? [y/N]: ");
                let mut input = String::new();
                io::stdin().read_line(&mut input).ok();
                
                if !input.trim().to_lowercase().starts_with('y') {
                    return Err("Aborted by user".to_string());
                }
            }
        }
        return Ok(None);
    }

    // Checkpoint is valid and matches range
    
    // Check if checkpoint indicates completion
    let is_complete = checkpoint.current_position >= checkpoint.search_end;
    
    // If user explicitly requested --resume, just do it
    if args.resume {
        if is_complete && args.output_mode != OutputMode::Quiet && args.output_mode != OutputMode::Json {
            eprintln!("Note: Checkpoint indicates search was already completed.");
            eprintln!("Resuming will re-search the entire range.");
            eprintln!();
        }
        return Ok(Some(checkpoint));
    }
    
    // Smart auto-resume: if user didn't specify parameters, auto-resume is the default
    if !user_specified_params {
        if args.output_mode != OutputMode::Quiet && args.output_mode != OutputMode::Json {
            if is_complete {
                eprintln!("Detected previous search (COMPLETED):");
            } else {
                eprintln!("Detected previous search:");
            }
            eprintln!("  Range: {} to {} ({} seeds)", 
                checkpoint.search_start, 
                checkpoint.search_end,
                format_count_human(checkpoint.search_end.wrapping_sub(checkpoint.search_start) as u64)
            );
            eprintln!("  Progress: {:.1}% complete", checkpoint.progress_percent());
            eprintln!("  Checked: {} seeds", format_count_human(checkpoint.seeds_checked));
            eprintln!("  Found: {} valid portal seeds", checkpoint.seeds_found);
            
            let elapsed = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                .saturating_sub(checkpoint.timestamp);
            
            if elapsed < 3600 {
                eprintln!("  Last checkpoint: {} minutes ago", elapsed / 60);
            } else if elapsed < 86400 {
                eprintln!("  Last checkpoint: {:.1} hours ago", elapsed as f64 / 3600.0);
            } else {
                eprintln!("  Last checkpoint: {:.1} days ago", elapsed as f64 / 86400.0);
            }
            eprintln!();
            
            if is_complete {
                eprintln!("This search range has already been completed.");
                eprintln!("Use --start <seed> to search a different range.");
                eprintln!();
                return Ok(None);
            }
            
            if args.no_prompt {
                eprintln!("Auto-resuming from checkpoint...");
                eprintln!("  (use --start 0 to restart from beginning)");
                eprintln!();
                return Ok(Some(checkpoint));
            } else {
                eprint!("Resume from checkpoint? [Y/n]: ");
                io::stderr().flush().ok();
                let mut input = String::new();
                io::stdin().read_line(&mut input).ok();
                
                if input.trim().is_empty() || input.trim().to_lowercase().starts_with('y') {
                    eprintln!();
                    return Ok(Some(checkpoint));
                } else {
                    eprintln!("Starting new search from beginning...");
                    eprintln!();
                    return Ok(None);
                }
            }
        }
    } else {
        // User specified parameters explicitly - they probably want a new search
        // But still offer to resume if checkpoint matches
        if args.output_mode != OutputMode::Quiet && args.output_mode != OutputMode::Json {
            eprintln!("Found checkpoint at seed {} ({:.1}% complete).",
                checkpoint.current_position,
                checkpoint.progress_percent()
            );
            
            if !args.no_prompt {
                eprint!("Resume from checkpoint? [y/N]: ");
                io::stderr().flush().ok();
                let mut input = String::new();
                io::stdin().read_line(&mut input).ok();
                
                if input.trim().to_lowercase().starts_with('y') {
                    eprintln!();
                    return Ok(Some(checkpoint));
                }
            }
        }
    }

    Ok(None)
}

/// Validate seed range and check for conflicts
fn validate_seed_range(
    args: &SearchArgs,
    output_path: &Path,
    is_resuming: bool,
) -> Result<(), String> {
    // If resuming from checkpoint, output file is expected to exist
    if is_resuming {
        return Ok(());
    }

    // Check if output file already exists when starting a new search
    if output_path.exists() && args.output_mode != OutputMode::Quiet && args.output_mode != OutputMode::Json {
        let metadata = std::fs::metadata(output_path)
            .map_err(|e| format!("Failed to check output file: {}", e))?;
        
        if metadata.len() > 0 && !args.no_prompt {
            eprintln!("Warning: Output file '{}' already exists and is not empty.", output_path.display());
            eprintln!("  This may indicate a previous search in this range.");
            eprint!("Continue anyway? [y/N]: ");
            io::stderr().flush().ok();
            
            let mut input = String::new();
            io::stdin().read_line(&mut input).ok();
            
            if !input.trim().to_lowercase().starts_with('y') {
                return Err("Aborted by user".to_string());
            }
            eprintln!();
        }
    }

    Ok(())
}

/// Print configuration preview for dry-run mode
pub fn print_configuration(
    args: &SearchArgs,
    searcher: &dyn SeedSearcher,
    start_seed: i64,
    end_seed: i64,
    count: u64,
) {
    let estimated_rate = match searcher.name() {
        "GPU" => 37_000_000.0, // Estimate for GPU
        _ => 5_000_000.0,       // Estimate for CPU
    };
    
    let estimated_time_secs = count as f64 / estimated_rate;
    let hours = estimated_time_secs / 3600.0;
    
    let time_str = if hours < 1.0 {
        format!("{:.0} minutes", hours * 60.0)
    } else if hours < 24.0 {
        format!("{:.1} hours", hours)
    } else {
        format!("{:.1} days", hours / 24.0)
    };

    println!("Configuration Preview");
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━");
    if let Some(mode) = args.mode {
        println!("Mode: {:?}", mode);
    }
    println!("Backend: {}", searcher.description());
    println!("Search range: {} to {}", format_number(start_seed as u64), format_number(end_seed as u64));
    println!("Total seeds: {} ({})", format_number(count), format_count_human(count));
    println!("Estimated time: {} ({:.0}M seeds/sec)", time_str, estimated_rate / 1_000_000.0);
    println!("Checkpoint: every {}s → {}", args.checkpoint_interval, args.checkpoint.display());
    println!("Output: {}", args.output.display());
    println!();
    println!("Ready to start? Run without --dry-run");
}

/// Setup signal handler for graceful shutdown
fn setup_signal_handler(
    checkpoint_path: PathBuf,
    checkpoint_data: Arc<Mutex<Checkpoint>>,
    should_exit: Arc<AtomicBool>,
) -> Result<(), String> {
    use signal_hook::consts::SIGINT;
    use signal_hook::iterator::Signals;

    std::thread::spawn(move || {
        let mut signals = Signals::new([SIGINT]).expect("Failed to register signal handler");
        
        for sig in signals.forever() {
            if sig == SIGINT {
                eprintln!("\n\nReceived interrupt signal, writing checkpoint...");
                
                if let Ok(checkpoint) = checkpoint_data.lock() {
                    if let Err(e) = write_checkpoint(&checkpoint_path, &checkpoint) {
                        eprintln!("Failed to write checkpoint: {}", e);
                    } else {
                        eprintln!("Checkpoint saved to {}", checkpoint_path.display());
                    }
                }
                
                should_exit.store(true, Ordering::SeqCst);
                std::process::exit(0);
            }
        }
    });

    Ok(())
}

pub fn run_search(args: SearchArgs) -> Result<(), String> {
    // GPU validation mode
    if args.validate_gpu {
        println!("CUDA GPU Validation Mode");
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━");
        return crate::gpu::validate_cuda();
    }

    // Select searcher implementation
    let searcher = select_searcher(args.gpu, args.cpu, args.threads, args.output_mode)?;

    // If --resume is set, load checkpoint first and use its parameters
    let (search_start, search_end, existing_checkpoint) = if args.resume {
        // Check if checkpoint exists
        if !args.checkpoint.exists() {
            return Err(format!(
                "Cannot resume: checkpoint file '{}' does not exist",
                args.checkpoint.display()
            ));
        }

        // Load checkpoint
        let checkpoint = read_checkpoint(&args.checkpoint)
            .ok_or_else(|| format!("Failed to read checkpoint file: {}", args.checkpoint.display()))?;

        // Use checkpoint's search_start (--start conflicts with --resume)
        let cp_start = checkpoint.search_start;
        
        // Determine search_end: allow --end, --count, or --mode to override checkpoint's end
        let cp_end = if let Some(end) = args.end {
            end
        } else if let Some(c) = args.count {
            // User specified --count, calculate new end from checkpoint start
            cp_start.wrapping_add(c as i64)
        } else if let Some(mode) = args.mode {
            // User specified --mode, calculate new end from checkpoint start
            let count = mode.default_count();
            cp_start.wrapping_add(count as i64)
        } else {
            // No override specified, use checkpoint's end
            checkpoint.search_end
        };

        // Validate checkpoint is not corrupted
        if cp_start >= checkpoint.search_end {
            return Err(format!(
                "Invalid checkpoint: search_start ({}) >= search_end ({})",
                cp_start, checkpoint.search_end
            ));
        }

        // Validate new end is valid
        if cp_end <= cp_start {
            return Err(format!(
                "Invalid search range: end ({}) <= start ({})",
                cp_end, cp_start
            ));
        }

        if args.output_mode != OutputMode::Quiet && args.output_mode != OutputMode::Json {
            eprintln!("Resuming from checkpoint: {}", args.checkpoint.display());
            eprintln!("  Original range: {} to {}", cp_start, checkpoint.search_end);
            if cp_end != checkpoint.search_end {
                eprintln!("  Extended range: {} to {}", cp_start, cp_end);
            }
            eprintln!("  Progress: {:.1}% complete", checkpoint.progress_percent());
            eprintln!("  Checked: {} seeds", format_count_human(checkpoint.seeds_checked));
            eprintln!("  Found: {} valid portal seeds", checkpoint.seeds_found);
            eprintln!();
        }

        (cp_start, cp_end, Some(checkpoint))
    } else {
        // Determine search range from CLI arguments
        let start = args.start;
        let end = if let Some(end) = args.end {
            end
        } else {
            let count = if let Some(c) = args.count {
                c
            } else if let Some(mode) = args.mode {
                mode.default_count()
            } else {
                DEFAULT_COUNT
            };
            start.wrapping_add(count as i64)
        };

        // Handle checkpoint resumption (auto-resume logic)
        let checkpoint = handle_checkpoint_resumption(
            &args,
            &args.checkpoint,
            start,
            end,
        )?;

        (start, end, checkpoint)
    };

    let total_count = search_end.wrapping_sub(search_start) as u64;

    let (actual_start, seeds_already_checked, seeds_already_found) = if let Some(cp) = &existing_checkpoint {
        (cp.current_position, cp.seeds_checked, cp.seeds_found)
    } else {
        (search_start, 0, 0)
    };

    let remaining_count = search_end.wrapping_sub(actual_start) as u64;
    let is_resuming = existing_checkpoint.is_some();

    // Validate seed range
    validate_seed_range(&args, &args.output, is_resuming)?;

    // Dry run mode
    if args.dry_run {
        print_configuration(&args, searcher.as_ref(), search_start, search_end, total_count);
        return Ok(());
    }

    // Print search header (unless in quiet/json mode)
    if args.output_mode != OutputMode::Quiet && args.output_mode != OutputMode::Json {
        println!("Minecraft Portal Seed Cracker (Xoroshiro128++)");
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
        println!("Searching for seeds producing 12/12 portal eyes");
        println!("Backend: {}", searcher.description());
        println!("Range: {} to {}", search_start, search_end);
        println!("Total: {} seeds ({})", format_number(total_count), format_count_human(total_count));
        
        if seeds_already_checked > 0 {
            println!("Resuming: {:.1}% complete ({} already checked)",
                (seeds_already_checked as f64 / total_count as f64) * 100.0,
                format_count_human(seeds_already_checked)
            );
            println!("Remaining: {} seeds", format_count_human(remaining_count));
        }
        
        println!("Checkpoint: every {}s → {}", args.checkpoint_interval, args.checkpoint.display());
        println!("Output: {}", args.output.display());
        println!();
    }

    // Setup progress tracking
    let (progress_bar, mut progress_display) = if args.output_mode == OutputMode::Normal {
        let pb = ProgressBar::new(remaining_count);
        pb.set_style(
            ProgressStyle::default_bar()
                .template("{msg}\n{bar:60.cyan/blue}\n{prefix}")
                .unwrap()
                .progress_chars("█▓▒░ "),
        );
        let display = ProgressDisplay::new(searcher.description(), total_count);
        (Some(pb), Some(display))
    } else {
        (None, None)
    };

    let found_count = AtomicU64::new(seeds_already_found);
    let processed_count = AtomicU64::new(0);
    let start_time = Instant::now();
    let last_checkpoint_time = Arc::new(Mutex::new(Instant::now()));
    let should_exit = Arc::new(AtomicBool::new(false));

    // Create checkpoint structure
    let checkpoint_data = Arc::new(Mutex::new(Checkpoint::new(
        search_start,
        search_end,
        actual_start,
        seeds_already_checked,
        seeds_already_found,
        searcher.name(),
    )));

    // Setup signal handler for Ctrl+C
    setup_signal_handler(
        args.checkpoint.clone(),
        checkpoint_data.clone(),
        should_exit.clone(),
    )?;

    // Open output file for appending found seeds
    let output_file = Arc::new(Mutex::new(
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&args.output)
            .map_err(|e| format!("Failed to open output file: {}", e))?,
    ));

    // Rate smoothing
    let mut rate_ema = ExponentialMovingAverage::new(0.1);
    let mut last_progress_time = Instant::now();
    let mut last_progress_count = 0u64;

    // Process seeds in chunks
    let chunk_size = 10_000_000u64; // 10M seeds per batch
    let num_chunks = remaining_count.div_ceil(chunk_size);

    for chunk_idx in 0..num_chunks {
        if should_exit.load(Ordering::Relaxed) {
            break;
        }

        let chunk_offset = chunk_idx * chunk_size;
        let seeds_in_chunk = (remaining_count - chunk_offset).min(chunk_size);
        let chunk_start = actual_start.wrapping_add(chunk_offset as i64);

        // Search this batch
        let result = searcher
            .search_batch(chunk_start, seeds_in_chunk)
            .map_err(|e| format!("Search batch failed: {}", e))?;

        // Process found seeds
        for &seed in &result.found_seeds {
            let count = found_count.fetch_add(1, Ordering::Relaxed) + 1;
            
            match args.output_mode {
                OutputMode::Json => {
                    let output = JsonOutput::Found {
                        seed,
                        index: count,
                    };
                    println!("{}", serde_json::to_string(&output).unwrap());
                }
                OutputMode::Quiet => {
                    println!("{}", seed);
                }
                OutputMode::Normal => {
                    if let Some(ref pb) = progress_bar {
                        pb.suspend(|| {
                            println!("Found #{}: seed {} (0x{:016X})", count, seed, seed as u64);
                        });
                    }
                }
                OutputMode::Verbose => {
                    println!("Found #{}: seed {} (0x{:016X})", count, seed, seed as u64);
                }
            }

            // Write to output file immediately
            if let Ok(mut file) = output_file.lock() {
                writeln!(file, "{}", seed).ok();
                file.flush().ok();
            }
        }

        // Update progress
        let new_processed = processed_count.fetch_add(seeds_in_chunk, Ordering::Relaxed) + seeds_in_chunk;
        
        // Always update progress bar position (indicatif handles refresh rate internally)
        if let Some(ref pb) = progress_bar {
            pb.inc(seeds_in_chunk);
        }
        
        // Calculate rate and update display text at ~20 FPS (50ms intervals)
        let now = Instant::now();
        let time_delta = now.duration_since(last_progress_time).as_secs_f64();
        if time_delta >= 0.05 {
            let count_delta = new_processed - last_progress_count;
            let current_rate = count_delta as f64 / time_delta;
            let smoothed_rate = rate_ema.update(current_rate);
            
            // Update enhanced progress display text
            if let (Some(pb), Some(pd)) = (&progress_bar, &mut progress_display) {
                let header = pd.render_header(
                    new_processed + seeds_already_checked,
                    smoothed_rate,
                    found_count.load(Ordering::Relaxed),
                );
                let footer = pd.render_checkpoint(args.checkpoint_interval);
                pb.set_message(header);
                pb.set_prefix(footer);
            }
            
            // Verbose/JSON output only every second
            if time_delta >= 1.0 {
                if args.output_mode == OutputMode::Verbose {
                    println!("Progress: {} seeds | {:.2}M seeds/sec | {} found",
                        format_count_human(new_processed + seeds_already_checked),
                        smoothed_rate / 1_000_000.0,
                        found_count.load(Ordering::Relaxed)
                    );
                } else if args.output_mode == OutputMode::Json {
                    let output = JsonOutput::Progress {
                        seeds_checked: new_processed + seeds_already_checked,
                        found: found_count.load(Ordering::Relaxed),
                        rate: smoothed_rate as u64,
                        elapsed_sec: start_time.elapsed().as_secs(),
                    };
                    println!("{}", serde_json::to_string(&output).unwrap());
                }
            }
            
            last_progress_time = now;
            last_progress_count = new_processed;
        }

        // Time-based checkpoint
        let mut last_cp_time = last_checkpoint_time.lock().unwrap();
        if now.duration_since(*last_cp_time).as_secs() >= args.checkpoint_interval {
            let current_position = chunk_start.wrapping_add(seeds_in_chunk as i64);
            
            if let Ok(mut checkpoint) = checkpoint_data.lock() {
                checkpoint.current_position = current_position;
                checkpoint.seeds_checked = new_processed + seeds_already_checked;
                checkpoint.seeds_found = found_count.load(Ordering::Relaxed);
                
                if let Err(e) = write_checkpoint(&args.checkpoint, &checkpoint) {
                    eprintln!("Warning: Failed to write checkpoint: {}", e);
                }
            }
            
            // Update progress display checkpoint timestamp
            if let Some(ref mut pd) = progress_display {
                pd.mark_checkpoint();
            }
            
            *last_cp_time = now;
        }
    }

    // Final checkpoint (only if search completed, not interrupted)
    if !should_exit.load(Ordering::Relaxed)
        && let Ok(mut checkpoint) = checkpoint_data.lock()
    {
        checkpoint.current_position = search_end;
        checkpoint.seeds_checked = total_count;
        checkpoint.seeds_found = found_count.load(Ordering::Relaxed);
        
        if let Err(e) = write_checkpoint(&args.checkpoint, &checkpoint) {
            eprintln!("Warning: Failed to write final checkpoint: {}", e);
        }
    }

    if let Some(pb) = progress_bar {
        pb.finish_with_message("Search complete");
    }

    let elapsed = start_time.elapsed();
    let actual_checked = processed_count.load(Ordering::Relaxed);
    let seeds_per_sec = actual_checked as f64 / elapsed.as_secs_f64();
    let total_found = found_count.load(Ordering::Relaxed);

    // Final output
    match args.output_mode {
        OutputMode::Json => {
            let output = JsonOutput::Complete {
                total_checked: actual_checked + seeds_already_checked,
                total_found,
                duration_sec: elapsed.as_secs(),
            };
            println!("{}", serde_json::to_string(&output).unwrap());
        }
        OutputMode::Quiet => {
            // Nothing extra to print
        }
        _ => {
            println!();
            println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
            println!("Search complete!");
            println!("  Time: {:.2?}", elapsed);
            println!("  Speed: {:.2}M seeds/sec", seeds_per_sec / 1_000_000.0);
            println!("  Checked: {} seeds", format_count_human(actual_checked + seeds_already_checked));
            println!("  Found: {} seeds with 12/12 eyes", total_found);
            println!("  Results saved to: {}", args.output.display());
        }
    }

    Ok(())
}
