// Seed search compute shader
// Implements Xoroshiro128++ RNG and portal eye check in WGSL
//
// Note: WGSL doesn't have native 64-bit integers, so we emulate them
// using pairs of 32-bit integers (lo, hi).

struct SearchParams {
    start_seed_lo: u32,
    start_seed_hi: u32,
    seed_count: u32,
    _padding: u32,
}

struct Results {
    count: atomic<u32>,
    // Each found seed stored as (lo, hi) pair
    seeds: array<u32, 2048>,  // MAX_RESULTS * 2
}

@group(0) @binding(0) var<uniform> params: SearchParams;
@group(0) @binding(1) var<storage, read_write> results: Results;

// Constants for mixStafford13
const SILVER_RATIO_LO: u32 = 0xF3BCC909u;
const SILVER_RATIO_HI: u32 = 0x6A09E667u;
const GOLDEN_RATIO_LO: u32 = 0x7F4A7C15u;
const GOLDEN_RATIO_HI: u32 = 0x9E3779B9u;

// 64-bit addition: (a_lo, a_hi) + (b_lo, b_hi)
fn add64(a_lo: u32, a_hi: u32, b_lo: u32, b_hi: u32) -> vec2<u32> {
    let lo = a_lo + b_lo;
    let carry = select(0u, 1u, lo < a_lo);
    let hi = a_hi + b_hi + carry;
    return vec2<u32>(lo, hi);
}

// 64-bit XOR
fn xor64(a_lo: u32, a_hi: u32, b_lo: u32, b_hi: u32) -> vec2<u32> {
    return vec2<u32>(a_lo ^ b_lo, a_hi ^ b_hi);
}

// 64-bit right shift (logical)
fn shr64(lo: u32, hi: u32, shift: u32) -> vec2<u32> {
    if (shift == 0u) {
        return vec2<u32>(lo, hi);
    } else if (shift < 32u) {
        let new_lo = (lo >> shift) | (hi << (32u - shift));
        let new_hi = hi >> shift;
        return vec2<u32>(new_lo, new_hi);
    } else if (shift < 64u) {
        let new_lo = hi >> (shift - 32u);
        return vec2<u32>(new_lo, 0u);
    }
    return vec2<u32>(0u, 0u);
}

// 64-bit left shift
fn shl64(lo: u32, hi: u32, shift: u32) -> vec2<u32> {
    if (shift == 0u) {
        return vec2<u32>(lo, hi);
    } else if (shift < 32u) {
        let new_hi = (hi << shift) | (lo >> (32u - shift));
        let new_lo = lo << shift;
        return vec2<u32>(new_lo, new_hi);
    } else if (shift < 64u) {
        let new_hi = lo << (shift - 32u);
        return vec2<u32>(0u, new_hi);
    }
    return vec2<u32>(0u, 0u);
}

// 64-bit rotate left
fn rotl64(lo: u32, hi: u32, shift: u32) -> vec2<u32> {
    let left = shl64(lo, hi, shift);
    let right = shr64(lo, hi, 64u - shift);
    return vec2<u32>(left.x | right.x, left.y | right.y);
}

// 64-bit multiplication (returns low 64 bits only)
fn mul64(a_lo: u32, a_hi: u32, b_lo: u32, b_hi: u32) -> vec2<u32> {
    // Split into 16-bit chunks to avoid overflow
    let a0 = a_lo & 0xFFFFu;
    let a1 = a_lo >> 16u;
    let a2 = a_hi & 0xFFFFu;
    let a3 = a_hi >> 16u;
    
    let b0 = b_lo & 0xFFFFu;
    let b1 = b_lo >> 16u;
    let b2 = b_hi & 0xFFFFu;
    let b3 = b_hi >> 16u;
    
    // Compute partial products (only need low 64 bits of result)
    var result_lo = a0 * b0;
    var result_hi = 0u;
    
    // Add a1*b0 << 16
    let p1 = a1 * b0;
    result_lo = result_lo + (p1 << 16u);
    result_hi = result_hi + (p1 >> 16u) + select(0u, 1u, result_lo < (p1 << 16u));
    
    // Add a0*b1 << 16
    let p2 = a0 * b1;
    let old_lo = result_lo;
    result_lo = result_lo + (p2 << 16u);
    result_hi = result_hi + (p2 >> 16u) + select(0u, 1u, result_lo < old_lo);
    
    // Add a2*b0 << 32
    result_hi = result_hi + a2 * b0;
    
    // Add a1*b1 << 32
    result_hi = result_hi + a1 * b1;
    
    // Add a0*b2 << 32
    result_hi = result_hi + a0 * b2;
    
    // Higher terms only affect bits beyond 64
    // a3*b0, a2*b1, a1*b2, a0*b3 would be << 48, contributing to high 16 bits
    result_hi = result_hi + ((a3 * b0) << 16u);
    result_hi = result_hi + ((a2 * b1) << 16u);
    result_hi = result_hi + ((a1 * b2) << 16u);
    result_hi = result_hi + ((a0 * b3) << 16u);
    
    return vec2<u32>(result_lo, result_hi);
}

// mixStafford13 - 64-bit mixing function
fn mix_stafford_13(lo: u32, hi: u32) -> vec2<u32> {
    // value ^= value >>> 30
    var v = xor64(lo, hi, shr64(lo, hi, 30u).x, shr64(lo, hi, 30u).y);
    
    // value *= 0xBF58476D1CE4E5B9
    v = mul64(v.x, v.y, 0x1CE4E5B9u, 0xBF58476Du);
    
    // value ^= value >>> 27
    let shifted = shr64(v.x, v.y, 27u);
    v = xor64(v.x, v.y, shifted.x, shifted.y);
    
    // value *= 0x94D049BB133111EB
    v = mul64(v.x, v.y, 0x133111EBu, 0x94D049BBu);
    
    // value ^= value >>> 31
    let shifted2 = shr64(v.x, v.y, 31u);
    v = xor64(v.x, v.y, shifted2.x, shifted2.y);
    
    return v;
}

// Upgrade 64-bit seed to 128-bit Xoroshiro state
fn upgrade_seed(seed_lo: u32, seed_hi: u32) -> vec4<u32> {
    // lo = seed ^ SILVER_RATIO
    let lo = xor64(seed_lo, seed_hi, SILVER_RATIO_LO, SILVER_RATIO_HI);
    
    // hi = lo + GOLDEN_RATIO
    let hi = add64(lo.x, lo.y, GOLDEN_RATIO_LO, GOLDEN_RATIO_HI);
    
    // Apply mixing
    let mixed_lo = mix_stafford_13(lo.x, lo.y);
    let mixed_hi = mix_stafford_13(hi.x, hi.y);
    
    return vec4<u32>(mixed_lo.x, mixed_lo.y, mixed_hi.x, mixed_hi.y);
}

// Xoroshiro128++ next step, returns next random value
// state: (seed_lo_lo, seed_lo_hi, seed_hi_lo, seed_hi_hi)
fn xoroshiro_next(state: ptr<function, vec4<u32>>) -> vec2<u32> {
    let s0_lo = (*state).x;
    let s0_hi = (*state).y;
    let s1_lo = (*state).z;
    let s1_hi = (*state).w;
    
    // result = rotl(s0 + s1, 17) + s0
    let sum = add64(s0_lo, s0_hi, s1_lo, s1_hi);
    let rotated = rotl64(sum.x, sum.y, 17u);
    let result = add64(rotated.x, rotated.y, s0_lo, s0_hi);
    
    // s1 ^= s0
    let new_s1 = xor64(s1_lo, s1_hi, s0_lo, s0_hi);
    
    // state.lo = rotl(s0, 49) ^ s1 ^ (s1 << 21)
    let rot49 = rotl64(s0_lo, s0_hi, 49u);
    let shl21 = shl64(new_s1.x, new_s1.y, 21u);
    let xor1 = xor64(rot49.x, rot49.y, new_s1.x, new_s1.y);
    let new_lo = xor64(xor1.x, xor1.y, shl21.x, shl21.y);
    
    // state.hi = rotl(s1, 28)
    let new_hi = rotl64(new_s1.x, new_s1.y, 28u);
    
    (*state) = vec4<u32>(new_lo.x, new_lo.y, new_hi.x, new_hi.y);
    
    return result;
}

// Get float in [0, 1) from RNG - uses top 24 bits
fn next_float(state: ptr<function, vec4<u32>>) -> f32 {
    let value = xoroshiro_next(state);
    // Take top 24 bits: (value >>> 40) as upper bits
    // value >>> 40 = take bits 40-63 = hi >> 8
    let bits = value.y >> 8u;
    return f32(bits) * 5.9604645e-8;  // 2^-24
}

// Check if all 12 portal eyes are filled
fn check_portal_all_eyes(state: ptr<function, vec4<u32>>) -> bool {
    for (var i = 0u; i < 12u; i = i + 1u) {
        if (next_float(state) <= 0.9) {
            return false;
        }
    }
    return true;
}

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) global_id: vec3<u32>) {
    let idx = global_id.x;
    if (idx >= params.seed_count) {
        return;
    }
    
    // Calculate seed for this thread
    let seed = add64(params.start_seed_lo, params.start_seed_hi, idx, 0u);
    
    // Initialize Xoroshiro state
    var state = upgrade_seed(seed.x, seed.y);
    
    // Check portal eyes
    if (check_portal_all_eyes(&state)) {
        // Found a match! Store it
        let slot = atomicAdd(&results.count, 1u);
        if (slot < 1024u) {
            results.seeds[slot * 2u] = seed.x;
            results.seeds[slot * 2u + 1u] = seed.y;
        }
    }
}
