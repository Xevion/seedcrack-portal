//! Minecraft 1.21.11 seed upgrade functions
//! Source: net/minecraft/world/level/levelgen/RandomSupport.java

use super::{GOLDEN_RATIO_64, SILVER_RATIO_64};

/// Stafford's Mix13 variant - high quality 64-bit mixing function
/// Replicates RandomSupport.java:16-20
pub fn mix_stafford_13(mut value: i64) -> i64 {
    value = (value ^ ((value as u64) >> 30) as i64).wrapping_mul(-4658895280553007687_i64);
    value = (value ^ ((value as u64) >> 27) as i64).wrapping_mul(-7723592293110705685_i64);
    value ^ ((value as u64) >> 31) as i64
}

/// Upgrade 64-bit seed to 128-bit (unmixed)
/// Replicates RandomSupport.java:22-26
pub fn upgrade_seed_to_128bit_unmixed(seed: i64) -> (i64, i64) {
    let lo = seed ^ SILVER_RATIO_64;
    let hi = lo.wrapping_add(GOLDEN_RATIO_64);
    (lo, hi)
}

/// Upgrade 64-bit seed to 128-bit with mixing
/// Replicates RandomSupport.java:28-30
pub fn upgrade_seed_to_128bit(seed: i64) -> (i64, i64) {
    let (lo, hi) = upgrade_seed_to_128bit_unmixed(seed);
    (mix_stafford_13(lo), mix_stafford_13(hi))
}
