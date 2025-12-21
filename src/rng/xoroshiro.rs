/// Minecraft 1.21.4 Xoroshiro128++ RNG implementation
/// Source: net/minecraft/world/level/levelgen/Xoroshiro128PlusPlus.java

use super::{FLOAT_MULTIPLIER, GOLDEN_RATIO_64, SILVER_RATIO_64};
use crate::rng::upgrade_seed_to_128bit;

#[derive(Debug, Clone)]
pub struct Xoroshiro128PlusPlus {
    seed_lo: i64,
    seed_hi: i64,
}

impl Xoroshiro128PlusPlus {
    pub fn new(seed_lo: i64, seed_hi: i64) -> Self {
        let mut rng = Self { seed_lo, seed_hi };
        // Replicates Xoroshiro128PlusPlus.java:19-22
        if (rng.seed_lo | rng.seed_hi) == 0 {
            rng.seed_lo = GOLDEN_RATIO_64;
            rng.seed_hi = SILVER_RATIO_64;
        }
        rng
    }

    /// Create from a single 64-bit seed using Minecraft's upgrade function
    /// Replicates XoroshiroRandomSource.java:17 + RandomSupport.upgradeSeedTo128bit
    pub fn from_seed(seed: i64) -> Self {
        let (lo, hi) = upgrade_seed_to_128bit(seed);
        Self::new(lo, hi)
    }

    /// Core Xoroshiro128++ step
    /// Replicates Xoroshiro128PlusPlus.java:26-33
    #[inline]
    pub fn next_long(&mut self) -> i64 {
        let l = self.seed_lo;
        let m = self.seed_hi;

        let n = (l.wrapping_add(m)).rotate_left(17).wrapping_add(l);

        let m = m ^ l;

        self.seed_lo = l.rotate_left(49) ^ m ^ (m << 21);
        self.seed_hi = m.rotate_left(28);

        n
    }

    /// Get bits for float generation
    /// Replicates XoroshiroRandomSource.java:92-94
    #[inline]
    fn next_bits(&mut self, bits: u32) -> i64 {
        (self.next_long() as u64 >> (64 - bits)) as i64
    }

    /// Generate float in [0, 1)
    /// Replicates XoroshiroRandomSource.java:77-79
    #[inline]
    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * FLOAT_MULTIPLIER
    }

    /// Check if portal has all 12 eyes filled
    /// Replicates StrongholdPieces.java:820-822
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
    #[inline]
    pub fn check_portal_eyes(&mut self) -> [bool; 12] {
        let mut eyes = [false; 12];
        for i in 0..12 {
            eyes[i] = self.next_float() > 0.9;
        }
        eyes
    }
}

/// XoroshiroRandomSource - Wrapper with worldgen seed functions
/// Source: net/minecraft/world/level/levelgen/XoroshiroRandomSource.java
#[derive(Debug, Clone)]
pub struct XoroshiroRandomSource {
    rng: Xoroshiro128PlusPlus,
}

impl XoroshiroRandomSource {
    pub fn new(seed: i64) -> Self {
        Self {
            rng: Xoroshiro128PlusPlus::from_seed(seed),
        }
    }

    pub fn from_pair(seed_lo: i64, seed_hi: i64) -> Self {
        Self {
            rng: Xoroshiro128PlusPlus::new(seed_lo, seed_hi),
        }
    }

    /// Reset with new seed
    /// Replicates XoroshiroRandomSource.java:44-47
    pub fn set_seed(&mut self, seed: i64) {
        self.rng = Xoroshiro128PlusPlus::from_seed(seed);
    }

    #[inline]
    pub fn next_long(&mut self) -> i64 {
        self.rng.next_long()
    }

    #[inline]
    pub fn next_float(&mut self) -> f32 {
        self.rng.next_float()
    }

    /// Set decoration seed for chunk generation
    /// Replicates WorldgenRandom.java:40-46
    /// Returns the computed decoration seed
    pub fn set_decoration_seed(&mut self, world_seed: i64, block_x: i32, block_z: i32) -> i64 {
        self.set_seed(world_seed);
        let m = self.next_long() | 1;
        let n = self.next_long() | 1;
        let decoration_seed = (block_x as i64)
            .wrapping_mul(m)
            .wrapping_add((block_z as i64).wrapping_mul(n))
            ^ world_seed;
        self.set_seed(decoration_seed);
        decoration_seed
    }

    /// Set feature seed for structure placement
    /// Replicates WorldgenRandom.java:48-51
    pub fn set_feature_seed(&mut self, decoration_seed: i64, feature_index: i32, step: i32) {
        let seed = decoration_seed
            .wrapping_add(feature_index as i64)
            .wrapping_add(10000_i64.wrapping_mul(step as i64));
        self.set_seed(seed);
    }

    /// Set large feature seed (for structure generation)
    /// Replicates WorldgenRandom.java:53-58
    pub fn set_large_feature_seed(&mut self, world_seed: i64, chunk_x: i32, chunk_z: i32) -> i64 {
        self.set_seed(world_seed);
        let m = self.next_long();
        let n = self.next_long();
        let seed = (chunk_x as i64)
            .wrapping_mul(m)
            ^ (chunk_z as i64).wrapping_mul(n)
            ^ world_seed;
        self.set_seed(seed);
        seed
    }

    /// Check if portal has all 12 eyes filled
    #[inline]
    pub fn check_portal_all_eyes(&mut self) -> bool {
        self.rng.check_portal_all_eyes()
    }

    /// Get portal eye configuration
    #[inline]
    pub fn check_portal_eyes(&mut self) -> [bool; 12] {
        self.rng.check_portal_eyes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_xoroshiro_seed_upgrade() {
        let cases: &[(i64, i64, i64)] = &[
            (0, 3847398142028685078, 7192185014346937746),
            (1, 5272463233947570727, 1927618558350093866),
            (42, 6720814022939733433, -2851323883594622011),
            (12345, 733019005196230046, -3494074583369400597),
            (-1, -110783831392733308, 2932223646667407290),
            (i64::MAX, -5345562080669513825, -3799270749775305465),
            (i64::MIN, -6382634648412944878, 5448932524140013571),
        ];

        for &(seed, expected_lo, expected_hi) in cases {
            let (lo, hi) = upgrade_seed_to_128bit(seed);
            assert_eq!(lo, expected_lo, "seed upgrade lo failed for seed {}", seed);
            assert_eq!(hi, expected_hi, "seed upgrade hi failed for seed {}", seed);
        }
    }

    #[test]
    fn test_xoroshiro_next_long() {
        let cases: &[(i64, i64, i64, i64)] = &[
            (0, 3038984756725240190, -3694039286755638414, 4633751808701151732),
            (1, -1033667707219518978, 6451672561743293322, -1821890263888393630),
            (42, -4695948378737616609, 7341713790291473579, -7542733514721318211),
            (12345, -8118485274630516485, 8241557746459281790, 4143755034716878659),
            (-1, -8676505878415342125, -868585888688873692, -6331679347063163302),
        ];

        for &(seed, n1, n2, n3) in cases {
            let mut rng = Xoroshiro128PlusPlus::from_seed(seed);
            assert_eq!(rng.next_long(), n1, "nextLong(1) failed for seed {}", seed);
            assert_eq!(rng.next_long(), n2, "nextLong(2) failed for seed {}", seed);
            assert_eq!(rng.next_long(), n3, "nextLong(3) failed for seed {}", seed);
        }
    }

    #[test]
    fn test_xoroshiro_next_float() {
        const EPSILON: f32 = 1e-6;

        let cases: &[(i64, f32, f32, f32)] = &[
            (0, 0.164743662, 0.799745679, 0.251196146),
            (1, 0.943964720, 0.349745870, 0.901235104),
            (42, 0.745432079, 0.397995055, 0.591107547),
            (12345, 0.559895992, 0.446775734, 0.224633396),
            (-1, 0.529645622, 0.952913821, 0.656758964),
        ];

        for &(seed, f1, f2, f3) in cases {
            let mut rng = Xoroshiro128PlusPlus::from_seed(seed);
            let actual_f1 = rng.next_float();
            let actual_f2 = rng.next_float();
            let actual_f3 = rng.next_float();

            assert!((actual_f1 - f1).abs() < EPSILON,
                "nextFloat(1) failed for seed {}: expected {}, got {}", seed, f1, actual_f1);
            assert!((actual_f2 - f2).abs() < EPSILON,
                "nextFloat(2) failed for seed {}: expected {}, got {}", seed, f2, actual_f2);
            assert!((actual_f3 - f3).abs() < EPSILON,
                "nextFloat(3) failed for seed {}: expected {}, got {}", seed, f3, actual_f3);
        }
    }

    #[test]
    fn test_xoroshiro_portal_eyes() {
        let cases: &[(i64, &str)] = &[
            (0, "000000010000"),
            (1, "101000000000"),
            (42, "000000000000"),
            (12345, "000000000000"),
            (-1, "010000000000"),
            (281474976710655, "001010001001"),
        ];

        for &(seed, expected_pattern) in cases {
            let mut rng = Xoroshiro128PlusPlus::from_seed(seed);
            let eyes = rng.check_portal_eyes();
            let actual: String = eyes.iter().map(|&b| if b { '1' } else { '0' }).collect();
            assert_eq!(actual, expected_pattern,
                "Portal eyes failed for seed {}: expected {}, got {}", seed, expected_pattern, actual);
        }
    }

    #[test]
    fn test_xoroshiro_set_decoration_seed() {
        const EPSILON: f32 = 1e-6;

        let cases: &[(i64, i32, i32, i64, f32, f32)] = &[
            (0, 0, 0, 0, 0.164743662, 0.799745679),
            (0, 16, 16, 7965871593223180064, 0.908616662, 0.546437204),
            (0, -32, 48, 2139763126164944304, 0.795112967, 0.043680727),
            (12345, 0, 0, 12345, 0.559895992, 0.446775734),
            (12345, 16, 16, 1969159549260240793, 0.068492591, 0.204637229),
            (-1, 0, 0, -1, 0.529645622, 0.952913821),
            (-1, 16, 16, 5147515683991040127, 0.447073698, 0.716465890),
        ];

        for &(world_seed, block_x, block_z, expected_dec_seed, f1, f2) in cases {
            let mut rng = XoroshiroRandomSource::new(0);
            let dec_seed = rng.set_decoration_seed(world_seed, block_x, block_z);

            assert_eq!(dec_seed, expected_dec_seed,
                "setDecorationSeed failed for ({}, {}, {}): expected {}, got {}",
                world_seed, block_x, block_z, expected_dec_seed, dec_seed);

            let actual_f1 = rng.next_float();
            let actual_f2 = rng.next_float();

            assert!((actual_f1 - f1).abs() < EPSILON,
                "Post-decoration f1 failed for ({}, {}, {}): expected {}, got {}",
                world_seed, block_x, block_z, f1, actual_f1);
            assert!((actual_f2 - f2).abs() < EPSILON,
                "Post-decoration f2 failed for ({}, {}, {}): expected {}, got {}",
                world_seed, block_x, block_z, f2, actual_f2);
        }
    }

    #[test]
    fn test_xoroshiro_set_feature_seed() {
        const EPSILON: f32 = 1e-6;

        let cases: &[(i64, i32, i32, f32, f32)] = &[
            (0, 0, 0, 0.164743662, 0.799745679),
            (0, 0, 1, 0.975834072, 0.275664866),
            (0, 1, 0, 0.943964720, 0.349745870),
            (0, 1, 1, 0.344779968, 0.257016182),
            (12345, 0, 0, 0.559895992, 0.446775734),
            (12345, 1, 0, 0.477359414, 0.315630555),
            (-99999, 0, 0, 0.969057918, 0.057901621),
        ];

        for &(dec_seed, fi, step, f1, f2) in cases {
            let mut rng = XoroshiroRandomSource::new(0);
            rng.set_feature_seed(dec_seed, fi, step);

            let actual_f1 = rng.next_float();
            let actual_f2 = rng.next_float();

            assert!((actual_f1 - f1).abs() < EPSILON,
                "setFeatureSeed f1 failed for ({}, {}, {}): expected {}, got {}",
                dec_seed, fi, step, f1, actual_f1);
            assert!((actual_f2 - f2).abs() < EPSILON,
                "setFeatureSeed f2 failed for ({}, {}, {}): expected {}, got {}",
                dec_seed, fi, step, f2, actual_f2);
        }
    }
}
