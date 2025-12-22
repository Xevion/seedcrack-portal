//! Benchmarking utilities for seed searchers

use serde::Serialize;
use std::time::{Duration, Instant};

use crate::cpu::CpuSearcher;
use crate::gpu::CudaSearcher;
use crate::parse::format_count_human;
use crate::searcher::SeedSearcher;

/// Benchmark result for a single backend
#[derive(Serialize)]
pub struct BenchResult {
    pub backend: String,
    pub seeds_per_sec: u64,
    pub seeds_checked: u64,
    pub duration_secs: f64,
    pub warmup_duration_secs: f64,
    pub warmup_iterations: usize,
}

/// Benchmark a single backend for a fixed duration with warmup phase
pub fn benchmark_backend(searcher: &dyn SeedSearcher, duration_secs: u64) -> Result<BenchResult, String> {
    const WARMUP_BATCH_SIZE: u64 = 50_000_000; // 50M seeds per warmup iteration
    const WARMUP_WINDOW_SIZE: usize = 10; // Track last N measurements for stability
    const STABILITY_THRESHOLD: f64 = 0.10; // 10% coefficient of variation (relaxed for GPU variance)
    const MIN_WARMUP_ITERATIONS: usize = 5; // Minimum iterations before checking stability
    const MAX_WARMUP_ITERATIONS: usize = 150; // Maximum iterations before giving up
    const MIN_REASONABLE_RATE: f64 = 100_000.0; // 100K seeds/sec minimum
    const PROGRESS_INTERVAL: usize = 10; // Show progress every N iterations

    eprintln!("  Warmup phase: waiting for throughput to stabilize...");
    
    let warmup_start = Instant::now();
    let mut warmup_rates = Vec::new();
    let mut seed_offset = 0i64;
    let mut warmup_iterations = 0;
    let mut last_progress_report = 0;

    // Warmup phase: run until rate stabilizes
    loop {
        let batch_start = Instant::now();
        let _ = searcher.search_batch(seed_offset, WARMUP_BATCH_SIZE);
        let batch_duration = batch_start.elapsed().as_secs_f64();
        
        let rate = WARMUP_BATCH_SIZE as f64 / batch_duration;
        warmup_rates.push(rate);
        warmup_iterations += 1;
        seed_offset = seed_offset.wrapping_add(WARMUP_BATCH_SIZE as i64);

        // Check for max iterations
        if warmup_iterations >= MAX_WARMUP_ITERATIONS {
            let warmup_elapsed = warmup_start.elapsed().as_secs();
            return Err(format!(
                "Warmup failed to stabilize after {} iterations ({:.1}s)\n  \
                 Current rate: {:.2}M seeds/sec\n  \
                 This workload has high variance - consider hardware issues or resource contention.",
                warmup_iterations,
                warmup_elapsed,
                rate / 1_000_000.0
            ));
        }

        // Need minimum iterations before checking stability
        if warmup_iterations < MIN_WARMUP_ITERATIONS {
            continue;
        }

        // Calculate coefficient of variation over sliding window
        let window_start = warmup_rates.len().saturating_sub(WARMUP_WINDOW_SIZE);
        let window = &warmup_rates[window_start..];
        
        let mean = window.iter().sum::<f64>() / window.len() as f64;
        
        // Check if rate is reasonable
        if mean < MIN_REASONABLE_RATE {
            return Err(format!(
                "Warmup failed: throughput too low ({:.2}K seeds/sec, minimum: {:.0}K)\n  \
                 This may indicate hardware issues or incorrect configuration.",
                mean / 1_000.0,
                MIN_REASONABLE_RATE / 1_000.0
            ));
        }
        
        let variance = window.iter()
            .map(|&x| (x - mean).powi(2))
            .sum::<f64>() / window.len() as f64;
        let std_dev = variance.sqrt();
        let cv = std_dev / mean; // Coefficient of variation

        // Show progress periodically instead of every iteration
        if warmup_iterations - last_progress_report >= PROGRESS_INTERVAL {
            eprintln!("    Iteration {}: {:.2}M seeds/sec (CV: {:.1}%)", 
                warmup_iterations,
                rate / 1_000_000.0,
                cv * 100.0
            );
            last_progress_report = warmup_iterations;
        }

        // Check if stable
        if cv < STABILITY_THRESHOLD {
            let warmup_duration = warmup_start.elapsed();
            eprintln!("  Warmup complete: stabilized at {:.2}M seeds/sec after {:.1}s ({} iterations)",
                mean / 1_000_000.0,
                warmup_duration.as_secs_f64(),
                warmup_iterations
            );
            break;
        }
    }

    let warmup_duration = warmup_start.elapsed();

    // Main benchmark phase
    eprintln!("  Running benchmark for {}s...", duration_secs);
    let target_duration = Duration::from_secs(duration_secs);
    let batch_size = 100_000_000u64; // 100M seeds per batch

    let bench_start = Instant::now();
    let mut total_seeds = 0u64;

    while bench_start.elapsed() < target_duration {
        let _ = searcher.search_batch(seed_offset, batch_size);
        total_seeds += batch_size;
        seed_offset = seed_offset.wrapping_add(batch_size as i64);
    }

    let elapsed = bench_start.elapsed();
    let seeds_per_sec = (total_seeds as f64 / elapsed.as_secs_f64()) as u64;

    Ok(BenchResult {
        backend: searcher.name().to_string(),
        seeds_per_sec,
        seeds_checked: total_seeds,
        duration_secs: elapsed.as_secs_f64(),
        warmup_duration_secs: warmup_duration.as_secs_f64(),
        warmup_iterations,
    })
}

/// Run benchmarks for specified backends
pub fn run_benchmark(bench_cpu: bool, bench_gpu: bool, duration: u64) -> Result<Vec<BenchResult>, String> {
    let mut results = Vec::new();

    // Determine which backends to benchmark
    let do_cpu = bench_cpu || !bench_gpu;
    let do_gpu = bench_gpu || (!bench_cpu && CudaSearcher::is_available());

    if do_cpu {
        eprintln!("Benchmarking CPU...");
        let searcher = CpuSearcher::with_threads(None)?;
        let result = benchmark_backend(&searcher, duration)?;
        eprintln!(
            "  CPU: {:.2}M seeds/sec ({} seeds in {:.1}s, warmup: {:.1}s)",
            result.seeds_per_sec as f64 / 1_000_000.0,
            format_count_human(result.seeds_checked),
            result.duration_secs,
            result.warmup_duration_secs
        );
        results.push(result);
    }

    if do_gpu {
        if !CudaSearcher::is_available() {
            if bench_gpu {
                return Err("GPU benchmark requested but CUDA is not available".to_string());
            }
        } else {
            eprintln!("Benchmarking GPU...");
            let searcher = CudaSearcher::new()?;
            let result = benchmark_backend(&searcher, duration)?;
            eprintln!(
                "  GPU: {:.2}M seeds/sec ({} seeds in {:.1}s, warmup: {:.1}s)",
                result.seeds_per_sec as f64 / 1_000_000.0,
                format_count_human(result.seeds_checked),
                result.duration_secs,
                result.warmup_duration_secs
            );
            results.push(result);
        }
    }

    // Output JSON to stdout
    println!("{}", serde_json::to_string_pretty(&results).unwrap());

    Ok(results)
}
