//! CUDA GPU acceleration for seed cracking
//! Uses cudarc for native CUDA support with 64-bit integers

use cudarc::driver::{CudaContext, CudaSlice, LaunchConfig, PushKernelArg};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::rng::Xoroshiro128PlusPlus;
use crate::searcher::{SearchResult, SeedSearcher};

/// CUDA kernel source code
const CUDA_KERNEL: &str = r#"
extern "C" {

// Stafford's Mix13 - high quality 64-bit mixing function
__device__ __forceinline__ long long mix_stafford_13(long long value) {
    value = (value ^ ((unsigned long long)value >> 30)) * -4658895280553007687LL;
    value = (value ^ ((unsigned long long)value >> 27)) * -7723592293110705685LL;
    return value ^ ((unsigned long long)value >> 31);
}

// Upgrade 64-bit seed to 128-bit Xoroshiro state
__device__ __forceinline__ void upgrade_seed_to_128bit(long long seed, long long* lo, long long* hi) {
    const long long SILVER_RATIO = 7640891576956012809LL;
    const long long GOLDEN_RATIO = -7046029254386353131LL;
    
    long long unmixed_lo = seed ^ SILVER_RATIO;
    long long unmixed_hi = unmixed_lo + GOLDEN_RATIO;
    
    *lo = mix_stafford_13(unmixed_lo);
    *hi = mix_stafford_13(unmixed_hi);
}

// Rotate left for signed long long
__device__ __forceinline__ long long rotl64(long long x, int k) {
    return (long long)(((unsigned long long)x << k) | ((unsigned long long)x >> (64 - k)));
}

// Xoroshiro128++ next step
__device__ __forceinline__ long long xoroshiro_next(long long* s0, long long* s1) {
    long long l = *s0;
    long long m = *s1;
    
    long long result = rotl64(l + m, 17) + l;
    
    m ^= l;
    *s0 = rotl64(l, 49) ^ m ^ (m << 21);
    *s1 = rotl64(m, 28);
    
    return result;
}

// Generate float in [0, 1) from next 24 bits
__device__ __forceinline__ float next_float(long long* s0, long long* s1) {
    long long bits = (unsigned long long)xoroshiro_next(s0, s1) >> 40;
    return (float)bits * 5.9604645e-8f;
}

// Check if seed produces 12/12 portal eyes (bitmask approach)
__device__ __forceinline__ bool check_portal_all_eyes(long long seed) {
    long long s0, s1;
    upgrade_seed_to_128bit(seed, &s0, &s1);
    
    unsigned int mask = 0;
    #pragma unroll
    for (int i = 0; i < 12; i++) {
        mask |= (next_float(&s0, &s1) > 0.9f) << i;
    }
    
    return mask == 0xFFF;
}

// Main kernel: check a batch of seeds
__global__ void check_seeds_kernel(
    long long start_seed,
    unsigned int num_seeds,
    long long* results,
    unsigned int* result_count
) {
    unsigned int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= num_seeds) return;
    
    long long seed = start_seed + (long long)idx;
    
    if (check_portal_all_eyes(seed)) {
        unsigned int slot = atomicAdd(result_count, 1);
        if (slot < 1024) {
            results[slot] = seed;
        }
    }
}

} // extern "C"
"#;

/// Pre-allocated device buffers for reuse across batches
struct DeviceBuffers {
    results: Mutex<CudaSlice<i64>>,
    result_count: Mutex<CudaSlice<u32>>,
    capacity: usize,
}

/// CUDA-based seed searcher
pub struct CudaSearcher {
    ctx: Arc<CudaContext>,
    module: Arc<cudarc::driver::CudaModule>,
    block_size: u32,
    buffers: DeviceBuffers,
}

impl CudaSearcher {
    /// Initialize CUDA context and compile kernel
    pub fn new() -> Result<Self, String> {
        Self::new_silent(false)
    }

    /// Initialize without printing status messages
    fn new_silent(silent: bool) -> Result<Self, String> {
        const MAX_RESULTS: usize = 1024;
        
        // Initialize CUDA context for GPU 0
        let ctx = CudaContext::new(0).map_err(|e| format!("Failed to create CUDA context: {}", e))?;

        if !silent {
            eprintln!("Using GPU: CUDA Device");
            eprintln!("Compiling CUDA kernel...");
        }

        // Compile PTX at runtime (let NVRTC choose default arch)
        let ptx = cudarc::nvrtc::compile_ptx(CUDA_KERNEL)
            .map_err(|e| format!("Failed to compile CUDA kernel: {}", e))?;

        // Load module
        let module = ctx.load_module(ptx).map_err(|e| format!("Failed to load CUDA module: {}", e))?;

        // Pre-allocate device buffers for reuse across all batches
        let stream = ctx.default_stream();
        let results = stream
            .alloc_zeros(MAX_RESULTS)
            .map_err(|e| format!("Failed to allocate results buffer: {}", e))?;
        let result_count = stream
            .alloc_zeros(1)
            .map_err(|e| format!("Failed to allocate result count: {}", e))?;

        // Block size: 256 is optimal for this kernel on tested GPUs
        // (larger blocks may reduce occupancy due to register pressure)
        let block_size = 256;

        Ok(Self {
            ctx,
            module,
            block_size,
            buffers: DeviceBuffers {
                results: Mutex::new(results),
                result_count: Mutex::new(result_count),
                capacity: MAX_RESULTS,
            },
        })
    }

    /// Internal search implementation
    fn search_batch_internal(&self, start_seed: i64, count: u32) -> Result<Vec<i64>, String> {
        let stream = self.ctx.default_stream();

        // Zero out result counter for this batch (reusing pre-allocated buffer)
        let mut result_count_guard = self.buffers.result_count.lock().unwrap();
        stream
            .memset_zeros(&mut *result_count_guard)
            .map_err(|e| format!("Failed to zero result count: {}", e))?;

        // Get kernel function
        let kernel = self
            .module
            .load_function("check_seeds_kernel")
            .map_err(|e| format!("Failed to load kernel function: {}", e))?;

        // Calculate grid dimensions
        let num_blocks = (count + self.block_size - 1) / self.block_size;
        let config = LaunchConfig {
            grid_dim: (num_blocks, 1, 1),
            block_dim: (self.block_size, 1, 1),
            shared_mem_bytes: 0,
        };

        // Launch kernel using builder pattern
        let results_guard = self.buffers.results.lock().unwrap();
        unsafe {
            stream
                .launch_builder(&kernel)
                .arg(&start_seed)
                .arg(&count)
                .arg(&*results_guard)
                .arg(&*result_count_guard)
                .launch(config)
                .map_err(|e| format!("Failed to launch kernel: {}", e))?;
        }
        drop(results_guard);
        drop(result_count_guard);

        // Async copy result count - start transfer while GPU may still be finishing
        let result_count_guard = self.buffers.result_count.lock().unwrap();
        let host_count: Vec<u32> = stream
            .clone_dtoh(&*result_count_guard)
            .map_err(|e| format!("Failed to copy result count: {}", e))?;
        drop(result_count_guard);

        let found_count = host_count[0] as usize;
        if found_count == 0 {
            return Ok(Vec::new());
        }

        // Check for buffer overflow
        if found_count > self.buffers.capacity {
            return Err(format!(
                "GPU result buffer overflow: found {} seeds but buffer holds only {}. \
                Reduce batch size or implement larger result buffer.",
                found_count, self.buffers.capacity
            ));
        }

        // Async copy only the valid results (not entire buffer)
        let results_guard = self.buffers.results.lock().unwrap();
        let host_results: Vec<i64> = stream
            .clone_dtoh(&*results_guard)
            .map_err(|e| format!("Failed to copy results: {}", e))?;
        drop(results_guard);

        Ok(host_results[..found_count].to_vec())
    }

    /// Check if CUDA is available on this system
    pub fn is_available() -> bool {
        CudaContext::new(0).is_ok()
    }
}

impl SeedSearcher for CudaSearcher {
    fn search_batch(&self, start_seed: i64, count: u64) -> Result<SearchResult, String> {
        const MAX_BATCH: u64 = u32::MAX as u64;
        
        // If batch fits in single kernel launch, process directly
        if count <= MAX_BATCH {
            let found_seeds = self.search_batch_internal(start_seed, count as u32)?;
            return Ok(SearchResult {
                found_seeds,
                seeds_checked: count,
            });
        }

        // For larger batches, chunk into multiple kernel launches
        let mut all_found = Vec::new();
        let num_chunks = (count + MAX_BATCH - 1) / MAX_BATCH;
        
        for chunk_idx in 0..num_chunks {
            let chunk_offset = chunk_idx * MAX_BATCH;
            let chunk_size = (count - chunk_offset).min(MAX_BATCH) as u32;
            let chunk_start = start_seed.wrapping_add(chunk_offset as i64);
            
            let chunk_results = self.search_batch_internal(chunk_start, chunk_size)?;
            all_found.extend(chunk_results);
        }
        
        Ok(SearchResult {
            found_seeds: all_found,
            seeds_checked: count,
        })
    }

    fn name(&self) -> &str {
        "CUDA GPU"
    }

    fn description(&self) -> String {
        "NVIDIA CUDA GPU acceleration".to_string()
    }

    fn is_available() -> bool {
        CudaSearcher::is_available()
    }
}

/// Validate CUDA implementation against CPU
pub fn validate_cuda() -> Result<(), String> {
    let searcher = CudaSearcher::new_silent(false)?;

    println!("Validating GPU against CPU implementation...\n");

    // Test seeds that we know the results for
    let test_seeds: Vec<i64> = vec![
        0, 1, 42, 12345, -1, -12345,
        1000000, 2000000, 3000000,
        i64::MAX / 2, i64::MIN / 2,
    ];

    // Compare GPU and CPU results for individual seeds
    println!("Testing individual seed computations...");
    for &seed in &test_seeds {
        let mut cpu_rng = Xoroshiro128PlusPlus::from_seed(seed);
        let cpu_result = cpu_rng.check_portal_all_eyes();

        // For GPU, we search a batch of 1
        let gpu_results = searcher.search_batch_internal(seed, 1)?;
        let gpu_result = !gpu_results.is_empty();

        if cpu_result != gpu_result {
            return Err(format!(
                "Mismatch at seed {}: CPU={}, GPU={}",
                seed, cpu_result, gpu_result
            ));
        }
    }
    println!("  Individual seeds: PASS");

    // Test a larger batch
    println!("Testing batch computation (10,000 seeds)...");
    let batch_start = 0i64;
    let batch_size = 10_000u32;

    let gpu_found = searcher.search_batch_internal(batch_start, batch_size)?;

    // Verify with CPU
    let mut cpu_found = Vec::new();
    for i in 0..batch_size {
        let seed = batch_start + i as i64;
        let mut rng = Xoroshiro128PlusPlus::from_seed(seed);
        if rng.check_portal_all_eyes() {
            cpu_found.push(seed);
        }
    }

    if gpu_found.len() != cpu_found.len() {
        return Err(format!(
            "Batch mismatch: CPU found {} seeds, GPU found {} seeds",
            cpu_found.len(),
            gpu_found.len()
        ));
    }

    // Sort and compare
    let mut gpu_sorted = gpu_found.clone();
    gpu_sorted.sort();
    let mut cpu_sorted = cpu_found.clone();
    cpu_sorted.sort();

    if gpu_sorted != cpu_sorted {
        return Err(format!(
            "Batch results differ: CPU={:?}, GPU={:?}",
            cpu_sorted, gpu_sorted
        ));
    }
    println!("  Batch computation: PASS (found {} matching seeds)", cpu_found.len());

    // Benchmark
    println!("\nBenchmarking GPU throughput...");
    let bench_size = 10_000_000u32;
    let start = Instant::now();
    let _ = searcher.search_batch_internal(0, bench_size)?;
    let elapsed = start.elapsed();
    let seeds_per_sec = bench_size as f64 / elapsed.as_secs_f64();
    println!(
        "  Throughput: {:.2} million seeds/sec ({} seeds in {:.2}ms)",
        seeds_per_sec / 1_000_000.0,
        bench_size,
        elapsed.as_secs_f64() * 1000.0
    );

    Ok(())
}
