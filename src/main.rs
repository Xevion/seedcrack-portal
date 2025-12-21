mod cpu;
mod gpu;
mod rng;
mod searcher;

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use clap::Parser;
use indicatif::{ProgressBar, ProgressStyle};

use cpu::CpuSearcher;
use gpu::CudaSearcher;
use searcher::SeedSearcher;

/// Minecraft Portal Seed Cracker
/// Searches for RNG seeds where all 12 end portal frames have eyes
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Starting seed (64-bit signed, like Minecraft world seeds)
    #[arg(short, long, default_value_t = 0)]
    start: i64,

    /// Number of seeds to search
    #[arg(short, long)]
    count: Option<u64>,

    /// Checkpoint file for resumable searches
    #[arg(long, default_value = "checkpoint.txt")]
    checkpoint: String,

    /// Resume from last checkpoint
    #[arg(short, long)]
    resume: bool,

    /// Checkpoint interval in millions of seeds
    #[arg(long, default_value_t = 10000)]
    checkpoint_interval: u64,

    /// Output file for found seeds
    #[arg(short, long, default_value = "found_seeds.txt")]
    output: String,

    /// Force CPU mode (multi-threaded)
    #[arg(long, conflicts_with = "gpu")]
    cpu: bool,

    /// Force GPU mode (CUDA)
    #[arg(long, conflicts_with = "cpu")]
    gpu: bool,

    /// Validate GPU implementation against CPU
    #[arg(long)]
    validate_gpu: bool,
}

/// Default search count: 1 trillion seeds
const DEFAULT_COUNT: u64 = 1_000_000_000_000;

/// Read checkpoint file to get last completed seed
fn read_checkpoint(path: &Path) -> Option<i64> {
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

/// Write checkpoint
fn write_checkpoint(path: &Path, seed: i64) -> std::io::Result<()> {
    // Atomic write: write to temp file then rename
    let temp_path = path.with_extension("tmp");
    let mut file = File::create(&temp_path)?;
    writeln!(file, "checkpoint {}", seed)?;
    file.flush()?;
    std::fs::rename(&temp_path, path)?;
    Ok(())
}

/// Select the appropriate searcher based on CLI flags and availability
fn select_searcher(args: &Args) -> Result<Box<dyn SeedSearcher>, String> {
    // Explicit --gpu flag
    if args.gpu {
        if !CudaSearcher::is_available() {
            return Err("GPU mode requested but CUDA is not available".to_string());
        }
        return Ok(Box::new(CudaSearcher::new()?));
    }

    // Explicit --cpu flag
    if args.cpu {
        return Ok(Box::new(CpuSearcher::new()?));
    }

    // Auto-detect: prefer GPU if available
    if CudaSearcher::is_available() {
        println!("Auto-detected CUDA GPU, using GPU mode");
        println!("  (use --cpu to force CPU mode)");
        println!();
        Ok(Box::new(CudaSearcher::new()?))
    } else {
        println!("No CUDA GPU detected, using CPU mode");
        println!();
        Ok(Box::new(CpuSearcher::new()?))
    }
}

fn main() {
    let args = Args::parse();

    // GPU validation mode
    if args.validate_gpu {
        println!("CUDA GPU Validation Mode");
        println!("━━━━━━━━━━━━━━━━━━━━━━━━━");
        match gpu::validate_cuda() {
            Ok(()) => println!("\nGPU validation successful!"),
            Err(e) => {
                eprintln!("GPU validation failed: {}", e);
                std::process::exit(1);
            }
        }
        return;
    }

    // Select searcher implementation
    let searcher = match select_searcher(&args) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Failed to initialize searcher: {}", e);
            std::process::exit(1);
        }
    };

    let checkpoint_path = Path::new(&args.checkpoint);
    let output_path = Path::new(&args.output);

    // Determine start seed (from args or checkpoint)
    let start_seed: i64 = if args.resume {
        match read_checkpoint(checkpoint_path) {
            Some(last) => {
                println!("Resuming from checkpoint: seed {}", last);
                last
            }
            None => {
                println!("No checkpoint found, starting from {}", args.start);
                args.start
            }
        }
    } else {
        args.start
    };

    let count = args.count.unwrap_or(DEFAULT_COUNT);
    let checkpoint_interval = args.checkpoint_interval * 1_000_000;

    println!("Minecraft Portal Seed Cracker (Xoroshiro128++)");
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    println!("Searching for seeds producing 12/12 portal eyes");
    println!("Backend: {}", searcher.description());
    println!("Start: {}", start_seed);
    println!("Count: {} seeds", count);
    println!("Checkpoint: every {} million seeds", args.checkpoint_interval);
    println!("Output: {}", args.output);
    println!();

    let progress_bar = ProgressBar::new(count);
    progress_bar.set_style(
        ProgressStyle::default_bar()
            .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} ({percent}%) | {per_sec} | ETA: {eta}")
            .unwrap()
            .progress_chars("█▓▒░  "),
    );

    let found_count = AtomicU64::new(0);
    let last_checkpoint = AtomicU64::new(0);
    let start_time = Instant::now();

    // Open output file for appending found seeds
    let output_file = Mutex::new(
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(output_path)
            .expect("Failed to open output file"),
    );

    // Process seeds in chunks using the selected searcher
    let chunk_size = 10_000_000u64; // 10M seeds per batch
    let num_chunks = (count + chunk_size - 1) / chunk_size;
    let mut all_found: Vec<i64> = Vec::new();

    for chunk_idx in 0..num_chunks {
        let chunk_offset = chunk_idx * chunk_size;
        let seeds_in_chunk = (count - chunk_offset).min(chunk_size);
        let chunk_start = start_seed.wrapping_add(chunk_offset as i64);

        // Search this batch
        let result = searcher
            .search_batch(chunk_start, seeds_in_chunk)
            .expect("Search batch failed");

        // Process found seeds
        for &seed in &result.found_seeds {
            let count = found_count.fetch_add(1, Ordering::Relaxed) + 1;
            progress_bar.suspend(|| {
                println!("Found #{}: seed {} (0x{:016X})", count, seed, seed as u64);
            });

            // Write to output file immediately
            if let Ok(mut file) = output_file.lock() {
                let _ = writeln!(file, "{}", seed);
                let _ = file.flush();
            }

            all_found.push(seed);
        }

        // Update progress
        progress_bar.inc(seeds_in_chunk);

        // Checkpoint periodically
        let processed = chunk_offset + seeds_in_chunk;
        let prev = last_checkpoint.load(Ordering::Relaxed);
        if processed >= prev + checkpoint_interval {
            if last_checkpoint
                .compare_exchange(prev, processed, Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
            {
                let checkpoint_seed = start_seed.wrapping_add(processed as i64);
                let _ = write_checkpoint(checkpoint_path, checkpoint_seed);
            }
        }
    }

    // Final checkpoint
    let final_seed = start_seed.wrapping_add(count as i64);
    let _ = write_checkpoint(checkpoint_path, final_seed);
    progress_bar.finish_with_message("Search complete");

    let elapsed = start_time.elapsed();
    let seeds_per_sec = count as f64 / elapsed.as_secs_f64();

    println!();
    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
    println!("Search complete!");
    println!("  Time: {:.2?}", elapsed);
    println!("  Speed: {:.2} million seeds/sec", seeds_per_sec / 1_000_000.0);
    println!("  Found: {} seeds with 12/12 eyes", all_found.len());

    if !all_found.is_empty() {
        println!();
        println!("Valid seeds (also saved to {}):", args.output);
        for seed in &all_found {
            println!("  {} (0x{:016X})", seed, *seed as u64);
        }
    }
}
