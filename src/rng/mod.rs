mod legacy;
mod seed_upgrade;
mod xoroshiro;

pub use legacy::LegacyRandom;
pub use seed_upgrade::{mix_stafford_13, upgrade_seed_to_128bit, upgrade_seed_to_128bit_unmixed};
pub use xoroshiro::{Xoroshiro128PlusPlus, XoroshiroRandomSource};

/// Shared float conversion constant
pub(crate) const FLOAT_MULTIPLIER: f32 = 5.9604645E-8; // 2^-24

/// Stafford mix constants (for seed upgrade)
pub(crate) const GOLDEN_RATIO_64: i64 = -7046029254386353131_i64; // 0x9E3779B97F4A7C15
pub(crate) const SILVER_RATIO_64: i64 = 7640891576956012809_i64; // 0x6A09E667F3BCC909
