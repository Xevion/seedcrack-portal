//! Minecraft Legacy RNG (Java's LCG)
//! Source: net/minecraft/world/level/levelgen/LegacyRandomSource.java
//!
//! Used for some older features in Minecraft. Modern worldgen uses Xoroshiro128++.
//! Kept for compatibility and reference purposes.

use super::FLOAT_MULTIPLIER;

#[allow(dead_code)] // Used in LegacyRandom implementation methods
const LCG_MULTIPLIER: u64 = 25214903917;
#[allow(dead_code)] // Used in LegacyRandom implementation methods
const LCG_INCREMENT: u64 = 11;
#[allow(dead_code)] // Used in LegacyRandom implementation methods
const LCG_MODULUS_MASK: u64 = 0xFFFF_FFFF_FFFF; // 2^48 - 1

/// Reference implementation of Minecraft's LegacyRandomSource (Java LCG)
/// Used in tests to validate RNG correctness against Minecraft 1.21.11
#[allow(dead_code)] // Used in tests for RNG validation
#[derive(Debug, Clone)]
pub struct LegacyRandom {
    seed: u64,
}

impl LegacyRandom {
    #[allow(dead_code)] // Used in tests
    pub fn new(seed: i64) -> Self {
        let mut rng = Self { seed: 0 };
        rng.set_seed(seed);
        rng
    }

    #[allow(dead_code)] // Used in tests
    pub fn set_seed(&mut self, seed: i64) {
        // Replicates LegacyRandomSource.java:37
        self.seed = ((seed as u64) ^ LCG_MULTIPLIER) & LCG_MODULUS_MASK;
    }

    /// Core LCG step - mirrors LegacyRandomSource.next()
    #[inline]
    fn next(&mut self, bits: u32) -> i32 {
        // Replicates LegacyRandomSource.java:43-49
        let old_seed = self.seed;
        let new_seed = (old_seed
            .wrapping_mul(LCG_MULTIPLIER)
            .wrapping_add(LCG_INCREMENT))
            & LCG_MODULUS_MASK;
        self.seed = new_seed;
        (new_seed >> (48 - bits)) as i32
    }

    #[allow(dead_code)] // Used in tests
    pub fn next_int(&mut self) -> i32 {
        // Replicates BitRandomSource.java:12-14
        self.next(32)
    }

    #[allow(dead_code)] // Used in tests
    #[inline]
    pub fn next_float(&mut self) -> f32 {
        // Replicates BitRandomSource.java:48-50
        self.next(24) as f32 * FLOAT_MULTIPLIER
    }

    #[allow(dead_code)] // Used in stronghold module
    pub fn next_long(&mut self) -> i64 {
        // Replicates BitRandomSource.java:52-55
        let high = self.next(32) as i64;
        let low = self.next(32) as i64;
        (high << 32) + low
    }

    #[allow(dead_code)] // Used in stronghold module
    pub fn next_double(&mut self) -> f64 {
        // Replicates BitRandomSource.java:57-59
        let high = self.next(26) as i64;
        let low = self.next(27) as i64;
        ((high << 27) + low) as f64 * 1.1102230246251565e-16_f64
    }

    /// Check if portal has all 12 eyes filled
    /// Replicates StrongholdPieces.java:820-822
    #[allow(dead_code)] // Used in tests
    #[inline]
    pub fn check_portal_all_eyes(&mut self) -> bool {
        for _ in 0..12 {
            if self.next_float() <= 0.9 {
                return false;
            }
        }
        true
    }

    /// Get portal eye configuration as boolean array
    /// Replicates StrongholdPieces.java:820-822
    #[allow(dead_code)] // Used in tests
    #[inline]
    pub fn check_portal_eyes(&mut self) -> [bool; 12] {
        let mut eyes = [false; 12];
        for eye in &mut eyes {
            *eye = self.next_float() > 0.9;
        }
        eyes
    }
}

impl LegacyRandom {
    /// `BitRandomSource.nextInt(bound)`; `bound` must be positive.
    #[inline]
    pub fn next_int_bounded(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        if bound & (bound - 1) == 0 {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }

    /// `BitRandomSource.nextBoolean`.
    #[inline]
    pub fn next_boolean(&mut self) -> bool {
        self.next(1) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test vector type: (seed, internal_seed, next_int1, next_int2, next_int3, next_float1, next_float2, next_float3, portal_eyes)
    type TestVector = (i64, u64, i32, i32, i32, f32, f32, f32, &'static str);

    // Test vectors generated from TestVectorGenerator.java
    #[allow(clippy::excessive_precision)] // Test vectors must match Java output exactly
    const TEST_VECTORS: &[TestVector] = &[
        (
            0,
            25214903917,
            -1155484576,
            -723955400,
            1033096058,
            0.606345177,
            0.637417376,
            0.309050560,
            "000000000000",
        ),
        (
            1,
            25214903916,
            -1155869325,
            431529176,
            1761283695,
            0.407439768,
            0.207714796,
            0.036235332,
            "000000001000",
        ),
        (
            42,
            25214903879,
            -1170105035,
            234785527,
            -1360544799,
            0.047939301,
            0.308719397,
            0.942073524,
            "000001000010",
        ),
        (
            12345,
            25214899796,
            1553932502,
            -2090749135,
            -287790814,
            0.917114675,
            0.833091319,
            0.037672937,
            "001100000001",
        ),
        (
            -1,
            281449761806738,
            1155099827,
            1887904451,
            52699159,
            0.548034608,
            0.662084460,
            0.600795448,
            "000000000000",
        ),
        (
            i64::MAX,
            281449761806738,
            1155099827,
            1887904451,
            52699159,
            0.548034608,
            0.662084460,
            0.600795448,
            "000000000000",
        ),
        (
            i64::MIN,
            25214903917,
            -1155484576,
            -723955400,
            1033096058,
            0.606345177,
            0.637417376,
            0.309050560,
            "000000000000",
        ),
        (
            25214903917,
            0,
            0,
            4232237,
            178803790,
            0.176642597,
            0.364602208,
            0.091330588,
            "000000000000",
        ),
        (
            281474976710655,
            281449761806738,
            1155099827,
            1887904451,
            52699159,
            0.548034608,
            0.662084460,
            0.600795448,
            "000000000000",
        ),
        (
            123456789012345,
            123477505947924,
            -1421006947,
            -2071311287,
            -583755257,
            0.609146714,
            0.881559312,
            0.839361370,
            "000000010000",
        ),
        (
            987654321098765,
            143219678819936,
            -1290249429,
            -996676148,
            -33455020,
            0.005507171,
            0.059688151,
            0.177858770,
            "001000000000",
        ),
        (
            0xDEADBEEF,
            21479118978,
            568599855,
            1162663216,
            1484323161,
            0.091237783,
            0.552363575,
            0.856406927,
            "000000000000",
        ),
        (
            0xCAFEBABE,
            21811584211,
            -809658437,
            1621471862,
            572849049,
            0.468759656,
            0.440767109,
            0.921092868,
            "000001000000",
        ),
    ];

    #[test]
    fn test_seed_initialization() {
        for &(seed, expected_internal, ..) in TEST_VECTORS {
            let rng = LegacyRandom::new(seed);
            assert_eq!(
                rng.seed, expected_internal,
                "Seed initialization failed for seed {}",
                seed
            );
        }
    }

    #[test]
    fn test_next_int() {
        for &(seed, _, n1, n2, n3, ..) in TEST_VECTORS {
            let mut rng = LegacyRandom::new(seed);
            assert_eq!(rng.next_int(), n1, "nextInt(1) failed for seed {}", seed);
            assert_eq!(rng.next_int(), n2, "nextInt(2) failed for seed {}", seed);
            assert_eq!(rng.next_int(), n3, "nextInt(3) failed for seed {}", seed);
        }
    }

    #[test]
    fn test_next_float() {
        const EPSILON: f32 = 1e-6;

        for &(seed, _, _, _, _, f1, f2, f3, ..) in TEST_VECTORS {
            let mut rng = LegacyRandom::new(seed);

            // Skip 3 ints to match Java test setup
            rng.next_int();
            rng.next_int();
            rng.next_int();

            let actual_f1 = rng.next_float();
            let actual_f2 = rng.next_float();
            let actual_f3 = rng.next_float();

            assert!(
                (actual_f1 - f1).abs() < EPSILON,
                "nextFloat(1) failed for seed {}: expected {}, got {}",
                seed,
                f1,
                actual_f1
            );
            assert!(
                (actual_f2 - f2).abs() < EPSILON,
                "nextFloat(2) failed for seed {}: expected {}, got {}",
                seed,
                f2,
                actual_f2
            );
            assert!(
                (actual_f3 - f3).abs() < EPSILON,
                "nextFloat(3) failed for seed {}: expected {}, got {}",
                seed,
                f3,
                actual_f3
            );
        }
    }

    #[test]
    fn test_portal_eyes() {
        for &(seed, _, _, _, _, _, _, _, eye_str) in TEST_VECTORS {
            let mut rng = LegacyRandom::new(seed);
            let eyes = rng.check_portal_eyes();

            let actual_str: String = eyes.iter().map(|&b| if b { '1' } else { '0' }).collect();

            assert_eq!(
                actual_str, eye_str,
                "Portal eye pattern mismatch for seed {}: expected {}, got {}",
                seed, eye_str, actual_str
            );
        }
    }

    #[test]
    fn test_portal_all_eyes_optimization() {
        let test_seeds = [0i64, 1, 42, 12345, -1, 0xDEADBEEF];

        for &seed in &test_seeds {
            let mut rng1 = LegacyRandom::new(seed);
            let mut rng2 = LegacyRandom::new(seed);

            let all_eyes_fast = rng1.check_portal_all_eyes();
            let eyes = rng2.check_portal_eyes();
            let all_eyes_slow = eyes.iter().all(|&e| e);

            assert_eq!(
                all_eyes_fast, all_eyes_slow,
                "check_portal_all_eyes optimization failed for seed {}",
                seed
            );
        }
    }

    #[test]
    fn test_seed_0_sequence() {
        #[allow(clippy::excessive_precision)] // Test vectors must match Java output exactly
        let expected: [f32; 20] = [
            0.730967760,
            0.831440985,
            0.240536392,
            0.606345177,
            0.637417376,
            0.309050560,
            0.550436974,
            0.117006600,
            0.597545266,
            0.781534612,
            0.333218396,
            0.252776146,
            0.385189176,
            0.613035738,
            0.984841526,
            0.982819498,
            0.879182518,
            0.023081839,
            0.941249132,
            0.175976753,
        ];

        const EPSILON: f32 = 1e-6;
        let mut rng = LegacyRandom::new(0);

        for (i, &expected_val) in expected.iter().enumerate() {
            let actual = rng.next_float();
            assert!(
                (actual - expected_val).abs() < EPSILON,
                "Seed 0 sequence mismatch at position {}: expected {}, got {}",
                i,
                expected_val,
                actual
            );
        }
    }

    #[test]
    fn test_seed_1_sequence() {
        #[allow(clippy::excessive_precision)] // Test vectors must match Java output exactly
        let expected: [f32; 8] = [
            0.730878174,
            0.100473166,
            0.410080791,
            0.407439768,
            0.207714796,
            0.036235332,
            0.332717001,
            0.658867180,
        ];

        const EPSILON: f32 = 1e-6;
        let mut rng = LegacyRandom::new(1);

        for (i, &expected_val) in expected.iter().enumerate() {
            let actual = rng.next_float();
            assert!(
                (actual - expected_val).abs() < EPSILON,
                "Seed 1 sequence mismatch at position {}: expected {}, got {}",
                i,
                expected_val,
                actual
            );
        }
    }
}
