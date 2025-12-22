//! GPU-based world seed reverse lookup using CUDA

use cudarc::driver::{CudaContext, CudaSlice, LaunchConfig, PushKernelArg};
use std::sync::{Arc, Mutex};

use crate::reverse::WorldSeedMatch;
use crate::reverse_searcher::{ReverseResult, ReverseSearcher};

/// CUDA kernel for world seed lookup
///
/// Optimizations applied:
/// - Shared memory for portal seed lookups (~100x faster than global memory)
/// - Precomputed ring configuration loaded into shared memory once per block
/// - f32 trigonometry (faster sin/cos, sufficient precision for chunk coords)
const CUDA_LOOKUP_KERNEL: &str = r#"
extern "C" {

// Constants matching Minecraft 1.21.4
const int STRONGHOLD_DISTANCE = 32;
const int STRONGHOLD_COUNT = 128;
const float PI_F = 3.14159265358979323846f;

// Maximum portal seeds we can fit in shared memory
// 48KB shared memory / 8 bytes per i64 = 6144 max, but we use 512 for safety
const int MAX_SHARED_PORTAL_SEEDS = 512;

// LCG constants (Java's Random)
const unsigned long long LCG_MULTIPLIER = 25214903917ULL;
const unsigned long long LCG_INCREMENT = 11ULL;
const unsigned long long LCG_MODULUS_MASK = 0xFFFFFFFFFFFFULL;

// LegacyRandom implementation
struct LegacyRandom {
    unsigned long long seed;
};

__device__ void legacy_set_seed(LegacyRandom* rng, long long seed) {
    rng->seed = ((unsigned long long)seed ^ LCG_MULTIPLIER) & LCG_MODULUS_MASK;
}

__device__ int legacy_next(LegacyRandom* rng, int bits) {
    unsigned long long old_seed = rng->seed;
    unsigned long long new_seed = (old_seed * LCG_MULTIPLIER + LCG_INCREMENT) & LCG_MODULUS_MASK;
    rng->seed = new_seed;
    return (int)(new_seed >> (48 - bits));
}

__device__ long long legacy_next_long(LegacyRandom* rng) {
    long long high = (long long)legacy_next(rng, 32);
    long long low = (long long)legacy_next(rng, 32);
    return (high << 32) + low;
}

__device__ double legacy_next_double(LegacyRandom* rng) {
    long long high = (long long)legacy_next(rng, 26);
    long long low = (long long)legacy_next(rng, 27);
    return ((high << 27) + low) * 1.110223024625156540423631668090820312500e-16;
}

// Binary search in shared memory (much faster than global memory)
__device__ int binary_search_shared(const long long* shared_array, int size, long long value) {
    int left = 0;
    int right = size - 1;
    
    while (left <= right) {
        int mid = left + (right - left) / 2;
        long long mid_val = shared_array[mid];
        
        if (mid_val == value) {
            return mid;
        } else if (mid_val < value) {
            left = mid + 1;
        } else {
            right = mid - 1;
        }
    }
    
    return -1;
}

// Calculate large feature seed (portal seed derivation)
__device__ long long calculate_large_feature_seed(long long world_seed, int chunk_x, int chunk_z) {
    LegacyRandom rng;
    legacy_set_seed(&rng, world_seed);
    
    long long m = legacy_next_long(&rng);
    long long n = legacy_next_long(&rng);
    
    return ((long long)chunk_x * m + (long long)chunk_z * n) ^ world_seed;
}

// Main lookup kernel with shared memory optimization
__global__ void lookup_world_seeds_kernel(
    long long start_world_seed,
    long long count,
    const long long* valid_portal_seeds,
    int num_valid_seeds,
    const float* ring_base_distance,    // Precomputed: base distance for each stronghold
    const float* ring_angle_delta,      // Precomputed: angle delta after each stronghold
    const int* ring_ends,               // Precomputed: 1 if last stronghold in ring
    long long* out_world_seeds,
    int* out_stronghold_indices,
    int* out_chunk_x,
    int* out_chunk_z,
    long long* out_portal_seeds,
    int* result_count,
    unsigned int max_results
) {
    // Shared memory layout:
    // - Portal seeds (up to 512 * 8 = 4KB)
    // - Ring config: base_distance[128] + angle_delta[128] + ring_ends[128] = 1.5KB
    __shared__ long long shared_portal_seeds[MAX_SHARED_PORTAL_SEEDS];
    __shared__ float shared_base_distance[STRONGHOLD_COUNT];
    __shared__ float shared_angle_delta[STRONGHOLD_COUNT];
    __shared__ int shared_ring_ends[STRONGHOLD_COUNT];
    __shared__ int shared_num_seeds;
    
    // Cooperative loading into shared memory
    if (threadIdx.x == 0) {
        shared_num_seeds = min(num_valid_seeds, MAX_SHARED_PORTAL_SEEDS);
    }
    __syncthreads();
    
    // Each thread loads some data
    for (int i = threadIdx.x; i < shared_num_seeds; i += blockDim.x) {
        shared_portal_seeds[i] = valid_portal_seeds[i];
    }
    for (int i = threadIdx.x; i < STRONGHOLD_COUNT; i += blockDim.x) {
        shared_base_distance[i] = ring_base_distance[i];
        shared_angle_delta[i] = ring_angle_delta[i];
        shared_ring_ends[i] = ring_ends[i];
    }
    __syncthreads();
    
    // Calculate world seed for this thread
    long long thread_idx = (long long)blockIdx.x * blockDim.x + threadIdx.x;
    if (thread_idx >= count) return;
    
    long long world_seed = start_world_seed + thread_idx;
    
    // Initialize RNG for this world seed
    LegacyRandom rng;
    legacy_set_seed(&rng, world_seed);
    
    // Initial angle (only random component per world seed)
    float angle = (float)(legacy_next_double(&rng) * PI_F * 2.0);
    
    // Process all 128 strongholds using precomputed ring config from shared memory
    for (int i = 0; i < STRONGHOLD_COUNT; i++) {
        // Distance with random offset (base distance is precomputed)
        float distance = shared_base_distance[i] + (float)((legacy_next_double(&rng) - 0.5) * (STRONGHOLD_DISTANCE * 2.5));
        
        // Convert polar to cartesian using fast f32 trig
        float cos_angle, sin_angle;
        __sincosf(angle, &sin_angle, &cos_angle);
        int chunk_x = (int)roundf(cos_angle * distance);
        int chunk_z = (int)roundf(sin_angle * distance);
        
        // Derive portal seed for this stronghold
        long long portal_seed = calculate_large_feature_seed(world_seed, chunk_x, chunk_z);
        
        // Check if this portal seed is valid (shared memory binary search)
        if (binary_search_shared(shared_portal_seeds, shared_num_seeds, portal_seed) >= 0) {
            // Found a match! Store result
            int idx = atomicAdd(result_count, 1);
            if (idx < max_results) {
                out_world_seeds[idx] = world_seed;
                out_stronghold_indices[idx] = i;
                out_chunk_x[idx] = chunk_x;
                out_chunk_z[idx] = chunk_z;
                out_portal_seeds[idx] = portal_seed;
            }
        }
        
        // Advance angle using precomputed delta from shared memory
        angle += shared_angle_delta[i];
        
        // If this is the end of a ring, add random angle offset
        if (shared_ring_ends[i]) {
            angle += (float)(legacy_next_double(&rng) * PI_F * 2.0);
        }
    }
}

} // extern "C"
"#;

/// GPU device buffers for lookup results
struct GpuBuffers {
    world_seeds: Mutex<CudaSlice<i64>>,
    stronghold_indices: Mutex<CudaSlice<i32>>,
    chunk_x: Mutex<CudaSlice<i32>>,
    chunk_z: Mutex<CudaSlice<i32>>,
    portal_seeds: Mutex<CudaSlice<i64>>,
    result_count: Mutex<CudaSlice<i32>>,
    capacity: usize,
}

impl GpuBuffers {
    fn new(ctx: &Arc<CudaContext>, capacity: usize) -> Result<Self, String> {
        let stream = ctx.default_stream();
        Ok(Self {
            world_seeds: Mutex::new(
                stream
                    .alloc_zeros::<i64>(capacity)
                    .map_err(|e| format!("Failed to allocate world_seeds buffer: {}", e))?,
            ),
            stronghold_indices: Mutex::new(
                stream
                    .alloc_zeros::<i32>(capacity)
                    .map_err(|e| format!("Failed to allocate stronghold_indices buffer: {}", e))?,
            ),
            chunk_x: Mutex::new(
                stream
                    .alloc_zeros::<i32>(capacity)
                    .map_err(|e| format!("Failed to allocate chunk_x buffer: {}", e))?,
            ),
            chunk_z: Mutex::new(
                stream
                    .alloc_zeros::<i32>(capacity)
                    .map_err(|e| format!("Failed to allocate chunk_z buffer: {}", e))?,
            ),
            portal_seeds: Mutex::new(
                stream
                    .alloc_zeros::<i64>(capacity)
                    .map_err(|e| format!("Failed to allocate portal_seeds buffer: {}", e))?,
            ),
            result_count: Mutex::new(
                stream
                    .alloc_zeros::<i32>(1)
                    .map_err(|e| format!("Failed to allocate result_count buffer: {}", e))?,
            ),
            capacity,
        })
    }
}

/// Cached portal seeds buffer to avoid re-uploading every batch
struct CachedPortalSeeds {
    seeds: Vec<i64>,
    gpu_buffer: CudaSlice<i64>,
}

/// Precomputed ring configuration for all 128 strongholds
/// This is deterministic and identical for all world seeds
struct RingConfig {
    base_distance: CudaSlice<f32>,
    angle_delta: CudaSlice<f32>,
    ring_ends: CudaSlice<i32>,
}

const STRONGHOLD_COUNT: usize = 128;
const STRONGHOLD_DISTANCE: f32 = 32.0;
const STRONGHOLD_SPREAD: i32 = 3;

impl RingConfig {
    fn new(ctx: &Arc<CudaContext>) -> Result<Self, String> {
        let stream = ctx.default_stream();
        
        // Compute ring configuration on CPU
        let mut base_distance = vec![0.0f32; STRONGHOLD_COUNT];
        let mut angle_delta = vec![0.0f32; STRONGHOLD_COUNT];
        let mut ring_ends = vec![0i32; STRONGHOLD_COUNT];
        
        let mut current_ring = 0;
        let mut strongholds_in_ring = 0;
        let mut strongholds_per_ring = STRONGHOLD_SPREAD;
        
        for i in 0..STRONGHOLD_COUNT {
            // Base distance for this ring
            base_distance[i] = 4.0 * STRONGHOLD_DISTANCE + STRONGHOLD_DISTANCE * current_ring as f32 * 6.0;
            
            // Angle delta (2π / strongholds in this ring)
            angle_delta[i] = (std::f32::consts::PI * 2.0) / strongholds_per_ring as f32;
            
            strongholds_in_ring += 1;
            
            // Check if this is the last stronghold in the ring
            if strongholds_in_ring >= strongholds_per_ring {
                ring_ends[i] = 1;
                current_ring += 1;
                strongholds_in_ring = 0;
                
                // Calculate next ring's stronghold count
                strongholds_per_ring += 2 * strongholds_per_ring / (current_ring + 1);
                let remaining = (STRONGHOLD_COUNT - i - 1) as i32;
                if strongholds_per_ring > remaining {
                    strongholds_per_ring = remaining;
                }
            } else {
                ring_ends[i] = 0;
            }
        }
        
        // Upload to GPU
        let base_distance_gpu = stream
            .clone_htod(&base_distance)
            .map_err(|e| format!("Failed to upload base_distance: {}", e))?;
        let angle_delta_gpu = stream
            .clone_htod(&angle_delta)
            .map_err(|e| format!("Failed to upload angle_delta: {}", e))?;
        let ring_ends_gpu = stream
            .clone_htod(&ring_ends)
            .map_err(|e| format!("Failed to upload ring_ends: {}", e))?;
        
        Ok(Self {
            base_distance: base_distance_gpu,
            angle_delta: angle_delta_gpu,
            ring_ends: ring_ends_gpu,
        })
    }
}

/// CUDA context wrapper
struct GpuContext {
    ctx: Arc<CudaContext>,
    module: Arc<cudarc::driver::CudaModule>,
    buffers: GpuBuffers,
    ring_config: RingConfig,
    cached_portal_seeds: Mutex<Option<CachedPortalSeeds>>,
    block_size: u32,
}

impl GpuContext {
    fn new(device_id: usize) -> Result<Self, String> {
        // Initialize CUDA context
        let ctx = CudaContext::new(device_id)
            .map_err(|e| format!("Failed to initialize CUDA device {}: {}", device_id, e))?;

        // Compile kernel
        let ptx = cudarc::nvrtc::compile_ptx(CUDA_LOOKUP_KERNEL)
            .map_err(|e| format!("Failed to compile CUDA kernel: {}", e))?;

        // Load module
        let module = ctx
            .load_module(ptx)
            .map_err(|e| format!("Failed to load PTX module: {}", e))?;

        // Precompute ring configuration and upload to GPU
        let ring_config = RingConfig::new(&ctx)?;

        // Allocate result buffers (1M results max)
        let buffer_capacity = 1_000_000;
        let buffers = GpuBuffers::new(&ctx, buffer_capacity)?;

        Ok(Self {
            ctx,
            module,
            buffers,
            ring_config,
            cached_portal_seeds: Mutex::new(None),
            block_size: 256,
        })
    }

    /// Get or create cached portal seeds buffer
    fn get_portal_seeds_buffer(
        &self,
        portal_seeds: &[i64],
    ) -> Result<std::sync::MutexGuard<'_, Option<CachedPortalSeeds>>, String> {
        let mut cache = self.cached_portal_seeds.lock().unwrap();

        // Check if we need to update the cache
        let needs_update = match &*cache {
            None => true,
            Some(cached) => {
                // Compare sorted seeds (portal_seeds should already be sorted by caller)
                cached.seeds != portal_seeds
            }
        };

        if needs_update {
            let stream = self.ctx.default_stream();
            let gpu_buffer = stream
                .clone_htod(portal_seeds)
                .map_err(|e| format!("Failed to copy portal seeds to GPU: {}", e))?;

            *cache = Some(CachedPortalSeeds {
                seeds: portal_seeds.to_vec(),
                gpu_buffer,
            });
        }

        Ok(cache)
    }
}

/// GPU-based world seed reverse lookup using CUDA
pub struct CudaReverseSearcher {
    context: GpuContext,
}

impl CudaReverseSearcher {
    /// Create a new GPU reverse searcher
    pub fn new() -> Result<Self, String> {
        Self::with_device(0)
    }

    /// Create a GPU reverse searcher on a specific device
    pub fn with_device(device_id: usize) -> Result<Self, String> {
        let context = GpuContext::new(device_id)?;
        Ok(Self { context })
    }
}

impl ReverseSearcher for CudaReverseSearcher {
    fn reverse_lookup(
        &self,
        valid_portal_seeds: &[i64],
        start_world_seed: i64,
        count: u64,
    ) -> Result<ReverseResult, String> {
        let stream = self.context.ctx.default_stream();

        // Sort portal seeds for binary search (and caching comparison)
        let mut sorted_seeds = valid_portal_seeds.to_vec();
        sorted_seeds.sort_unstable();

        // Get cached portal seeds buffer (uploads only if changed)
        let cache_guard = self.context.get_portal_seeds_buffer(&sorted_seeds)?;
        let cached = cache_guard
            .as_ref()
            .ok_or("Portal seeds cache unexpectedly empty")?;

        // Reset result count
        let mut result_count_guard = self.context.buffers.result_count.lock().unwrap();
        stream
            .memset_zeros(&mut *result_count_guard)
            .map_err(|e| format!("Failed to reset result count: {}", e))?;
        drop(result_count_guard);

        // Get kernel function
        let kernel = self
            .context
            .module
            .load_function("lookup_world_seeds_kernel")
            .map_err(|e| format!("Failed to load kernel function: {}", e))?;

        // Calculate grid dimensions
        let num_blocks = ((count + self.context.block_size as u64 - 1) / self.context.block_size as u64) as u32;
        let config = LaunchConfig {
            grid_dim: (num_blocks, 1, 1),
            block_dim: (self.context.block_size, 1, 1),
            shared_mem_bytes: 0,
        };

        // Launch kernel
        let num_valid = sorted_seeds.len() as i32;
        let max_results = self.context.buffers.capacity as u32;

        {
            let world_seeds_guard = self.context.buffers.world_seeds.lock().unwrap();
            let stronghold_indices_guard = self.context.buffers.stronghold_indices.lock().unwrap();
            let chunk_x_guard = self.context.buffers.chunk_x.lock().unwrap();
            let chunk_z_guard = self.context.buffers.chunk_z.lock().unwrap();
            let portal_seeds_guard = self.context.buffers.portal_seeds.lock().unwrap();
            let result_count_guard = self.context.buffers.result_count.lock().unwrap();

            unsafe {
                stream
                    .launch_builder(&kernel)
                    .arg(&start_world_seed)
                    .arg(&count)
                    .arg(&cached.gpu_buffer)
                    .arg(&num_valid)
                    .arg(&self.context.ring_config.base_distance)
                    .arg(&self.context.ring_config.angle_delta)
                    .arg(&self.context.ring_config.ring_ends)
                    .arg(&*world_seeds_guard)
                    .arg(&*stronghold_indices_guard)
                    .arg(&*chunk_x_guard)
                    .arg(&*chunk_z_guard)
                    .arg(&*portal_seeds_guard)
                    .arg(&*result_count_guard)
                    .arg(&max_results)
                    .launch(config)
                    .map_err(|e| format!("Failed to launch kernel: {}", e))?;
            }
        }
        
        // Release cache lock before reading results
        drop(cache_guard);

        // Read back result count
        let num_results = {
            let result_count_guard = self.context.buffers.result_count.lock().unwrap();
            let result_count_host: Vec<i32> = stream
                .clone_dtoh(&*result_count_guard)
                .map_err(|e| format!("Failed to copy result count from GPU: {}", e))?;
            result_count_host[0].min(max_results as i32) as usize
        };

        // Read back results if any were found
        let matches = if num_results > 0 {
            let world_seeds_guard = self.context.buffers.world_seeds.lock().unwrap();
            let stronghold_indices_guard = self.context.buffers.stronghold_indices.lock().unwrap();
            let chunk_x_guard = self.context.buffers.chunk_x.lock().unwrap();
            let chunk_z_guard = self.context.buffers.chunk_z.lock().unwrap();
            let portal_seeds_guard = self.context.buffers.portal_seeds.lock().unwrap();

            let world_seeds: Vec<i64> = stream
                .clone_dtoh(&*world_seeds_guard)
                .map_err(|e| format!("Failed to copy world seeds from GPU: {}", e))?;
            let stronghold_indices: Vec<i32> = stream
                .clone_dtoh(&*stronghold_indices_guard)
                .map_err(|e| format!("Failed to copy stronghold indices from GPU: {}", e))?;
            let chunk_x: Vec<i32> = stream
                .clone_dtoh(&*chunk_x_guard)
                .map_err(|e| format!("Failed to copy chunk_x from GPU: {}", e))?;
            let chunk_z: Vec<i32> = stream
                .clone_dtoh(&*chunk_z_guard)
                .map_err(|e| format!("Failed to copy chunk_z from GPU: {}", e))?;
            let portal_seeds: Vec<i64> = stream
                .clone_dtoh(&*portal_seeds_guard)
                .map_err(|e| format!("Failed to copy portal seeds from GPU: {}", e))?;

            (0..num_results)
                .map(|i| {
                    WorldSeedMatch::new(
                        world_seeds[i],
                        stronghold_indices[i] as usize,
                        chunk_x[i],
                        chunk_z[i],
                        portal_seeds[i],
                    )
                })
                .collect()
        } else {
            Vec::new()
        };

        Ok(ReverseResult {
            matches,
            world_seeds_checked: count,
        })
    }

    fn name(&self) -> &str {
        "GPU"
    }

    fn description(&self) -> String {
        format!(
            "CUDA GPU ({} threads/block)",
            self.context.block_size
        )
    }

    fn is_available() -> bool {
        CudaContext::new(0).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stronghold::{derive_portal_seed, generate_stronghold_positions};

    #[test]
    fn test_gpu_availability() {
        // This test just checks if GPU is available
        let available = CudaReverseSearcher::is_available();
        println!("GPU available: {}", available);
    }

    #[test]
    #[ignore] // Only run when GPU is available
    fn test_gpu_reverse_lookup_basic() {
        let searcher = CudaReverseSearcher::new();
        if searcher.is_err() {
            println!("Skipping GPU test - no CUDA device available");
            return;
        }
        let searcher = searcher.unwrap();

        // Get portal seed for world seed 0, stronghold 0
        let positions = generate_stronghold_positions(0);
        let portal_seed = derive_portal_seed(0, positions[0].x, positions[0].z);

        let valid_seeds = vec![portal_seed];
        let result = searcher.reverse_lookup(&valid_seeds, 0, 10);
        assert!(result.is_ok());

        let result = result.unwrap();
        assert_eq!(result.world_seeds_checked, 10);

        // Should find at least world seed 0
        let found = result
            .matches
            .iter()
            .any(|m| m.world_seed == 0 && m.portal_seed == portal_seed);
        assert!(found);
    }
}
