//! Minecraft 1.21.11 Xoroshiro128++ RNG and worldgen random implementation
//! Source: net/minecraft/world/level/levelgen/Xoroshiro128PlusPlus.java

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
        for eye in &mut eyes {
            *eye = self.next_float() > 0.9;
        }
        eyes
    }
}

/// Xoroshiro-backed `WorldgenRandom`, the random chunk decoration hands to structure pieces.
///
/// `WorldgenRandom` extends `LegacyRandomSource`, so `nextLong` is built from two
/// `next(32)` draws (high word first, low word sign-extended) rather than being the raw
/// Xoroshiro long. Floats come straight from the Xoroshiro stream.
#[derive(Debug, Clone)]
pub struct WorldgenRandom {
    rng: Xoroshiro128PlusPlus,
}

impl WorldgenRandom {
    pub fn new(seed: i64) -> Self {
        Self {
            rng: Xoroshiro128PlusPlus::from_seed(seed),
        }
    }

    #[inline]
    pub fn set_seed(&mut self, seed: i64) {
        self.rng = Xoroshiro128PlusPlus::from_seed(seed);
    }

    /// `next(32)`: the top 32 bits of one Xoroshiro long, as a signed int.
    #[inline]
    pub fn next_int32(&mut self) -> i32 {
        (self.rng.next_long() as u64 >> 32) as u32 as i32
    }

    /// `LegacyRandomSource.nextLong` on top of `next(32)`.
    #[inline]
    pub fn next_long(&mut self) -> i64 {
        let hi = self.next_int32() as i64;
        let lo = self.next_int32() as i64;
        (hi << 32).wrapping_add(lo)
    }

    #[inline]
    pub fn next_float(&mut self) -> f32 {
        self.rng.next_float()
    }

    /// `WorldgenRandom.setDecorationSeed`; returns the decoration seed.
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

    /// `WorldgenRandom.setFeatureSeed`.
    pub fn set_feature_seed(&mut self, decoration_seed: i64, feature_index: i32, step: i32) {
        self.set_seed(
            decoration_seed
                .wrapping_add(feature_index as i64)
                .wrapping_add(10000_i64.wrapping_mul(step as i64)),
        );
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
            (
                0,
                3038984756725240190,
                -3694039286755638414,
                4633751808701151732,
            ),
            (
                1,
                -1033667707219518978,
                6451672561743293322,
                -1821890263888393630,
            ),
            (
                42,
                -4695948378737616609,
                7341713790291473579,
                -7542733514721318211,
            ),
            (
                12345,
                -8118485274630516485,
                8241557746459281790,
                4143755034716878659,
            ),
            (
                -1,
                -8676505878415342125,
                -868585888688873692,
                -6331679347063163302,
            ),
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

        #[allow(clippy::excessive_precision)] // Test vectors must match Java output exactly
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
            assert_eq!(
                actual, expected_pattern,
                "Portal eyes failed for seed {}: expected {}, got {}",
                seed, expected_pattern, actual
            );
        }
    }

    // Vectors generated by running the real 1.21.11 WorldgenRandom/XoroshiroRandomSource
    // (tests/java/WorldgenReference.java): decoration seed, then the first two floats.
    #[test]
    fn test_worldgen_set_decoration_seed() {
        const EPSILON: f32 = 1e-6;

        #[allow(clippy::excessive_precision)]
        let cases: &[(i64, i32, i32, i64, f32, f32)] = &[
            (0, 0, 0, 0, 0.16474366, 0.7997457),
            (0, 16, 16, -6363423551466207232, 0.33205426, 0.45228678),
            (0, -32, 48, -3954633760918031152, 0.07621378, 0.21026528),
            (0, 1632, 1088, 3009794576948799712, 0.78137004, 0.5214875),
            (12345, 0, 0, 12345, 0.559896, 0.44677573),
            (12345, 16, 16, -8255451643406650247, 0.6428337, 0.23964387),
            (12345, -32, 48, -2476831614839651223, 0.73609877, 0.45293063),
            (-1, 16, 16, 323290720526500991, 0.44294912, 0.3253526),
            (-1, -32, 48, 7825676445684439183, 0.8583688, 0.74178153),
            (
                -4009611042014201934,
                16,
                16,
                -8294221961918781550,
                0.5143149,
                0.9259722,
            ),
            (
                -4009611042014201934,
                1632,
                1088,
                4790338735614175954,
                0.6139019,
                0.55016005,
            ),
        ];

        for &(world_seed, block_x, block_z, expected_dec_seed, f1, f2) in cases {
            let mut rng = WorldgenRandom::new(0);
            let dec_seed = rng.set_decoration_seed(world_seed, block_x, block_z);
            assert_eq!(
                dec_seed, expected_dec_seed,
                "decoration seed for ({world_seed}, {block_x}, {block_z})"
            );
            assert!(
                (rng.next_float() - f1).abs() < EPSILON,
                "f1 for ({world_seed}, {block_x}, {block_z})"
            );
            assert!(
                (rng.next_float() - f2).abs() < EPSILON,
                "f2 for ({world_seed}, {block_x}, {block_z})"
            );
        }
    }

    #[test]
    fn test_worldgen_set_feature_seed_after_decoration() {
        const EPSILON: f32 = 1e-6;

        #[allow(clippy::excessive_precision)]
        let cases: &[(i64, i32, i32, f32, f32)] = &[
            (0, 0, 0, 0.82387483, 0.70803916),
            (0, 16, 16, 0.9259413, 0.19366187),
            (12345, 1632, 1088, 0.09737998, 0.052990437),
            (-1, 0, 0, 0.39884186, 0.1050663),
            (-4009611042014201934, 1632, 1088, 0.29412377, 0.82267946),
        ];

        for &(world_seed, block_x, block_z, g1, g2) in cases {
            let mut rng = WorldgenRandom::new(0);
            let dec_seed = rng.set_decoration_seed(world_seed, block_x, block_z);
            rng.set_feature_seed(dec_seed, 19, 4);
            assert!(
                (rng.next_float() - g1).abs() < EPSILON,
                "g1 for ({world_seed}, {block_x}, {block_z})"
            );
            assert!(
                (rng.next_float() - g2).abs() < EPSILON,
                "g2 for ({world_seed}, {block_x}, {block_z})"
            );
        }
    }

    // A real 12-eye portal from a 1.21.11 server: frames at x 1642..=1646, z 1099..=1103,
    // all in chunk (102, 68). Its eyes are draws 760..772 of the stronghold feature stream
    // (step 4, structure index 19) after 760 draws spent by earlier pieces in that chunk.
    #[test]
    fn test_known_world_seed_twelve_eye_portal() {
        let world_seed: i64 = -4009611042014201934;
        let mut rng = WorldgenRandom::new(0);
        let dec_seed = rng.set_decoration_seed(world_seed, 102 * 16, 68 * 16);
        rng.set_feature_seed(dec_seed, 19, 4);

        for _ in 0..760 {
            rng.next_float();
        }
        for frame in 0..12 {
            assert!(rng.next_float() > 0.9, "frame {frame} should have an eye");
        }
    }
}
