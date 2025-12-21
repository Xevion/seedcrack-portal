/// Minecraft 1.21.4 RNG implementations
/// 
/// Two RNG types are used:
/// - LegacyRandom: Java's LCG (java.util.Random), used for some older features
/// - Xoroshiro128PlusPlus: Modern RNG used for structure decoration (including portal eyes)

// ============================================================================
// Constants
// ============================================================================

// LegacyRandom (LCG) constants
const LCG_MULTIPLIER: u64 = 25214903917;
const LCG_INCREMENT: u64 = 11;
const LCG_MODULUS_MASK: u64 = 0xFFFF_FFFF_FFFF; // 2^48 - 1

// Shared float conversion constant
const FLOAT_MULTIPLIER: f32 = 5.9604645E-8; // 2^-24

// Stafford mix constants (for seed upgrade)
const GOLDEN_RATIO_64: i64 = -7046029254386353131_i64; // 0x9E3779B97F4A7C15
const SILVER_RATIO_64: i64 = 7640891576956012809_i64; // 0x6A09E667F3BCC909

// ============================================================================
// Xoroshiro128PlusPlus - Used for structure decoration in MC 1.21.4
// Source: net/minecraft/world/level/levelgen/Xoroshiro128PlusPlus.java
// ============================================================================

#[derive(Debug, Clone)]
pub struct Xoroshiro128PlusPlus {
    seed_lo: i64,
    seed_hi: i64,
}

impl Xoroshiro128PlusPlus {
    #[inline]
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
    #[inline]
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
        
        // rotateLeft(l + m, 17) + l
        let n = (l.wrapping_add(m)).rotate_left(17).wrapping_add(l);
        
        // m ^= l
        let m = m ^ l;
        
        // seedLo = rotateLeft(l, 49) ^ m ^ (m << 21)
        self.seed_lo = l.rotate_left(49) ^ m ^ (m << 21);
        
        // seedHi = rotateLeft(m, 28)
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

// ============================================================================
// XoroshiroRandomSource - Wrapper with worldgen seed functions
// Source: net/minecraft/world/level/levelgen/XoroshiroRandomSource.java
// ============================================================================

#[derive(Debug, Clone)]
pub struct XoroshiroRandomSource {
    rng: Xoroshiro128PlusPlus,
}

impl XoroshiroRandomSource {
    #[inline]
    pub fn new(seed: i64) -> Self {
        Self {
            rng: Xoroshiro128PlusPlus::from_seed(seed),
        }
    }

    #[inline]
    pub fn from_pair(seed_lo: i64, seed_hi: i64) -> Self {
        Self {
            rng: Xoroshiro128PlusPlus::new(seed_lo, seed_hi),
        }
    }

    /// Reset with new seed
    /// Replicates XoroshiroRandomSource.java:44-47
    #[inline]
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
    #[inline]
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
    #[inline]
    pub fn set_feature_seed(&mut self, decoration_seed: i64, feature_index: i32, step: i32) {
        let seed = decoration_seed
            .wrapping_add(feature_index as i64)
            .wrapping_add(10000_i64.wrapping_mul(step as i64));
        self.set_seed(seed);
    }

    /// Set large feature seed (for structure generation)
    /// Replicates WorldgenRandom.java:53-58
    #[inline]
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

// ============================================================================
// Seed upgrade functions
// Source: net/minecraft/world/level/levelgen/RandomSupport.java
// ============================================================================

/// Stafford's Mix13 variant - high quality 64-bit mixing function
/// Replicates RandomSupport.java:16-20
#[inline]
pub fn mix_stafford_13(mut value: i64) -> i64 {
    value = (value ^ ((value as u64) >> 30) as i64).wrapping_mul(-4658895280553007687_i64);
    value = (value ^ ((value as u64) >> 27) as i64).wrapping_mul(-7723592293110705685_i64);
    value ^ ((value as u64) >> 31) as i64
}

/// Upgrade 64-bit seed to 128-bit (unmixed)
/// Replicates RandomSupport.java:22-26
#[inline]
pub fn upgrade_seed_to_128bit_unmixed(seed: i64) -> (i64, i64) {
    let lo = seed ^ SILVER_RATIO_64;
    let hi = lo.wrapping_add(GOLDEN_RATIO_64);
    (lo, hi)
}

/// Upgrade 64-bit seed to 128-bit with mixing
/// Replicates RandomSupport.java:28-30
#[inline]
pub fn upgrade_seed_to_128bit(seed: i64) -> (i64, i64) {
    let (lo, hi) = upgrade_seed_to_128bit_unmixed(seed);
    (mix_stafford_13(lo), mix_stafford_13(hi))
}

// ============================================================================
// LegacyRandom - Java's LCG (kept for compatibility/reference)
// Source: net/minecraft/world/level/levelgen/LegacyRandomSource.java
// ============================================================================

#[derive(Debug, Clone)]
pub struct LegacyRandom {
    seed: u64,
}

impl LegacyRandom {
    #[inline]
    pub fn new(seed: i64) -> Self {
        let mut rng = Self { seed: 0 };
        rng.set_seed(seed);
        rng
    }

    /// Create RNG with a raw internal seed (no XOR scrambling)
    /// Used for brute-force searching the 48-bit seed space
    #[inline]
    pub fn from_internal_seed(seed: u64) -> Self {
        Self {
            seed: seed & LCG_MODULUS_MASK,
        }
    }

    #[inline]
    pub fn set_seed(&mut self, seed: i64) {
        // Replicates LegacyRandomSource.java:37
        // (seed ^ LCG_MULTIPLIER) & LCG_MODULUS_MASK
        self.seed = ((seed as u64) ^ LCG_MULTIPLIER) & LCG_MODULUS_MASK;
    }

    /// Core LCG step - mirrors LegacyRandomSource.next()
    #[inline]
    fn next(&mut self, bits: u32) -> i32 {
        // Replicates LegacyRandomSource.java:43-49
        let old_seed = self.seed;
        let new_seed = (old_seed.wrapping_mul(LCG_MULTIPLIER).wrapping_add(LCG_INCREMENT)) & LCG_MODULUS_MASK;
        self.seed = new_seed;
        (new_seed >> (48 - bits)) as i32
    }

    #[inline]
    pub fn next_int(&mut self) -> i32 {
        // Replicates BitRandomSource.java:12-14
        self.next(32)
    }

    #[inline]
    pub fn next_float(&mut self) -> f32 {
        // Replicates BitRandomSource.java:48-50
        self.next(24) as f32 * FLOAT_MULTIPLIER
    }

    #[inline]
    pub fn next_long(&mut self) -> i64 {
        // Replicates BitRandomSource.java:35-40
        let high = self.next(32);
        let low = self.next(32);
        ((high as i64) << 32) + (low as i64)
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
    /// Replicates StrongholdPieces.java:820-822
    #[inline]
    pub fn check_portal_eyes(&mut self) -> [bool; 12] {
        let mut eyes = [false; 12];
        for i in 0..12 {
            eyes[i] = self.next_float() > 0.9;
        }
        eyes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ========================================================================
    // Xoroshiro128PlusPlus Tests
    // ========================================================================

    #[test]
    fn test_xoroshiro_seed_upgrade() {
        // Test vectors from Java: seed -> (lo, hi)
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
        // Test vectors: seed -> (n1, n2, n3)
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
        
        // Test vectors: seed -> (f1, f2, f3)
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
        // Test vectors: seed -> eye pattern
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
        
        // Test vectors: (worldSeed, blockX, blockZ) -> (decSeed, f1, f2)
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
        
        // Test vectors: (decSeed, featureIndex, step) -> (f1, f2)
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

    // ========================================================================
    // LegacyRandom Tests
    // ========================================================================

    // Test vectors generated from TestVectorGenerator.java
    const TEST_VECTORS: &[(i64, u64, i32, i32, i32, f32, f32, f32, &str)] = &[
        (0, 25214903917, -1155484576, -723955400, 1033096058, 0.606345177, 0.637417376, 0.309050560, "000000000000"),
        (1, 25214903916, -1155869325, 431529176, 1761283695, 0.407439768, 0.207714796, 0.036235332, "000000001000"),
        (42, 25214903879, -1170105035, 234785527, -1360544799, 0.047939301, 0.308719397, 0.942073524, "000001000010"),
        (12345, 25214899796, 1553932502, -2090749135, -287790814, 0.917114675, 0.833091319, 0.037672937, "001100000001"),
        (-1, 281449761806738, 1155099827, 1887904451, 52699159, 0.548034608, 0.662084460, 0.600795448, "000000000000"),
        (i64::MAX, 281449761806738, 1155099827, 1887904451, 52699159, 0.548034608, 0.662084460, 0.600795448, "000000000000"),
        (i64::MIN, 25214903917, -1155484576, -723955400, 1033096058, 0.606345177, 0.637417376, 0.309050560, "000000000000"),
        (25214903917, 0, 0, 4232237, 178803790, 0.176642597, 0.364602208, 0.091330588, "000000000000"),
        (281474976710655, 281449761806738, 1155099827, 1887904451, 52699159, 0.548034608, 0.662084460, 0.600795448, "000000000000"),
        (123456789012345, 123477505947924, -1421006947, -2071311287, -583755257, 0.609146714, 0.881559312, 0.839361370, "000000010000"),
        (987654321098765, 143219678819936, -1290249429, -996676148, -33455020, 0.005507171, 0.059688151, 0.177858770, "001000000000"),
        (0xDEADBEEF, 21479118978, 568599855, 1162663216, 1484323161, 0.091237783, 0.552363575, 0.856406927, "000000000000"),
        (0xCAFEBABE, 21811584211, -809658437, 1621471862, 572849049, 0.468759656, 0.440767109, 0.921092868, "000001000000"),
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
                seed, f1, actual_f1
            );
            assert!(
                (actual_f2 - f2).abs() < EPSILON,
                "nextFloat(2) failed for seed {}: expected {}, got {}",
                seed, f2, actual_f2
            );
            assert!(
                (actual_f3 - f3).abs() < EPSILON,
                "nextFloat(3) failed for seed {}: expected {}, got {}",
                seed, f3, actual_f3
            );
        }
    }

    #[test]
    fn test_portal_eyes() {
        for &(seed, _, _, _, _, _, _, _, eye_str) in TEST_VECTORS {
            let mut rng = LegacyRandom::new(seed);
            let eyes = rng.check_portal_eyes();
            
            let actual_str: String = eyes.iter()
                .map(|&b| if b { '1' } else { '0' })
                .collect();
            
            assert_eq!(
                actual_str, eye_str,
                "Portal eye pattern mismatch for seed {}: expected {}, got {}",
                seed, eye_str, actual_str
            );
        }
    }

    #[test]
    fn test_portal_all_eyes_optimization() {
        // Verify that check_portal_all_eyes() matches check_portal_eyes().all()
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
        // First 20 nextFloat() calls for seed 0 from Java reference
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
                i, expected_val, actual
            );
        }
    }

    #[test]
    fn test_seed_1_sequence() {
        // First 8 nextFloat() calls for seed 1 from Java reference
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
                i, expected_val, actual
            );
        }
    }
}
