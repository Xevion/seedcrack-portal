// CUDA kernel for Minecraft portal seed cracking
// Implements Xoroshiro128++ RNG with native 64-bit integers

extern "C" {

// Stafford's Mix13 - high quality 64-bit mixing function
// Replicates RandomSupport.java:16-20
__device__ __forceinline__ long long mix_stafford_13(long long value) {
    value = (value ^ ((unsigned long long)value >> 30)) * -4658895280553007687LL;
    value = (value ^ ((unsigned long long)value >> 27)) * -7723592293110705685LL;
    return value ^ ((unsigned long long)value >> 31);
}

// Upgrade 64-bit seed to 128-bit Xoroshiro state
// Replicates RandomSupport.java:28-30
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
// Replicates Xoroshiro128PlusPlus.java:26-33
__device__ __forceinline__ long long xoroshiro_next(long long* s0, long long* s1) {
    long long l = *s0;
    long long m = *s1;
    
    // Result: rotateLeft(l + m, 17) + l
    long long result = rotl64(l + m, 17) + l;
    
    // Update state
    m ^= l;
    *s0 = rotl64(l, 49) ^ m ^ (m << 21);
    *s1 = rotl64(m, 28);
    
    return result;
}

// Generate float in [0, 1) from next 24 bits
// Replicates XoroshiroRandomSource.java:77-79
__device__ __forceinline__ float next_float(long long* s0, long long* s1) {
    // Take top 24 bits: (nextLong() >>> 40)
    long long bits = (unsigned long long)xoroshiro_next(s0, s1) >> 40;
    // Multiply by 2^-24
    return (float)bits * 5.9604645e-8f;
}

// Check if seed produces 12/12 portal eyes
// Uses bitmask approach to minimize branch divergence
__device__ __forceinline__ bool check_portal_all_eyes(long long seed) {
    long long s0, s1;
    upgrade_seed_to_128bit(seed, &s0, &s1);
    
    // Use bitmask to avoid per-iteration branches
    unsigned int mask = 0;
    #pragma unroll
    for (int i = 0; i < 12; i++) {
        mask |= (next_float(&s0, &s1) > 0.9f) << i;
    }
    
    return mask == 0xFFF;  // All 12 bits set
}

// Main kernel: check a batch of seeds
// Each thread checks one seed
__global__ void check_seeds_kernel(
    long long start_seed,
    unsigned int num_seeds,
    long long* results,        // Output: found seeds
    unsigned int* result_count // Output: number of found seeds (atomic)
) {
    unsigned int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= num_seeds) return;
    
    long long seed = start_seed + (long long)idx;
    
    if (check_portal_all_eyes(seed)) {
        // Atomically append to results
        unsigned int slot = atomicAdd(result_count, 1);
        if (slot < 1024) {  // Max results buffer size
            results[slot] = seed;
        }
    }
}

} // extern "C"
