/**
 * Reference implementation to generate test vectors for validating Rust RNG.
 * Tests both LegacyRandomSource and Xoroshiro128PlusPlus from Minecraft 1.21.4
 */
public class TestVectorGenerator {
    // ========================================================================
    // LegacyRandomSource (Java LCG)
    // ========================================================================
    
    private static final long LCG_MULTIPLIER = 25214903917L;
    private static final long LCG_INCREMENT = 11L;
    private static final long LCG_MODULUS_MASK = 281474976710655L; // 2^48 - 1
    private static final float FLOAT_MULTIPLIER = 5.9604645E-8F; // 2^-24

    static class LegacyRandom {
        private long seed;

        LegacyRandom(long seed) {
            setSeed(seed);
        }

        void setSeed(long seed) {
            this.seed = (seed ^ LCG_MULTIPLIER) & LCG_MODULUS_MASK;
        }

        private int next(int bits) {
            seed = (seed * LCG_MULTIPLIER + LCG_INCREMENT) & LCG_MODULUS_MASK;
            return (int)(seed >>> (48 - bits));
        }

        float nextFloat() {
            return next(24) * FLOAT_MULTIPLIER;
        }

        int nextInt() {
            return next(32);
        }

        long nextLong() {
            int high = next(32);
            int low = next(32);
            return ((long)high << 32) + low;
        }
    }

    // ========================================================================
    // Xoroshiro128PlusPlus - Modern RNG for structure decoration
    // ========================================================================
    
    private static final long GOLDEN_RATIO_64 = -7046029254386353131L; // 0x9E3779B97F4A7C15
    private static final long SILVER_RATIO_64 = 7640891576956012809L;  // 0x6A09E667F3BCC909

    static long mixStafford13(long value) {
        value = (value ^ (value >>> 30)) * -4658895280553007687L;
        value = (value ^ (value >>> 27)) * -7723592293110705685L;
        return value ^ (value >>> 31);
    }

    static long[] upgradeSeedTo128bit(long seed) {
        long lo = seed ^ SILVER_RATIO_64;
        long hi = lo + GOLDEN_RATIO_64;
        return new long[] { mixStafford13(lo), mixStafford13(hi) };
    }

    static class Xoroshiro128PlusPlus {
        private long seedLo;
        private long seedHi;

        Xoroshiro128PlusPlus(long seedLo, long seedHi) {
            this.seedLo = seedLo;
            this.seedHi = seedHi;
            if ((seedLo | seedHi) == 0) {
                this.seedLo = GOLDEN_RATIO_64;
                this.seedHi = SILVER_RATIO_64;
            }
        }

        static Xoroshiro128PlusPlus fromSeed(long seed) {
            long[] upgraded = upgradeSeedTo128bit(seed);
            return new Xoroshiro128PlusPlus(upgraded[0], upgraded[1]);
        }

        long nextLong() {
            long l = seedLo;
            long m = seedHi;
            long n = Long.rotateLeft(l + m, 17) + l;
            m ^= l;
            seedLo = Long.rotateLeft(l, 49) ^ m ^ (m << 21);
            seedHi = Long.rotateLeft(m, 28);
            return n;
        }

        float nextFloat() {
            return (nextLong() >>> 40) * FLOAT_MULTIPLIER;
        }
    }

    // ========================================================================
    // XoroshiroRandomSource - Wrapper with worldgen methods
    // ========================================================================

    static class XoroshiroRandomSource {
        private Xoroshiro128PlusPlus rng;

        XoroshiroRandomSource(long seed) {
            rng = Xoroshiro128PlusPlus.fromSeed(seed);
        }

        void setSeed(long seed) {
            rng = Xoroshiro128PlusPlus.fromSeed(seed);
        }

        long nextLong() {
            return rng.nextLong();
        }

        float nextFloat() {
            return rng.nextFloat();
        }

        // WorldgenRandom.setDecorationSeed
        long setDecorationSeed(long worldSeed, int blockX, int blockZ) {
            setSeed(worldSeed);
            long m = nextLong() | 1L;
            long n = nextLong() | 1L;
            long decorationSeed = (long)blockX * m + (long)blockZ * n ^ worldSeed;
            setSeed(decorationSeed);
            return decorationSeed;
        }

        // WorldgenRandom.setFeatureSeed
        void setFeatureSeed(long decorationSeed, int featureIndex, int step) {
            long seed = decorationSeed + featureIndex + 10000L * step;
            setSeed(seed);
        }

        // WorldgenRandom.setLargeFeatureSeed
        long setLargeFeatureSeed(long worldSeed, int chunkX, int chunkZ) {
            setSeed(worldSeed);
            long m = nextLong();
            long n = nextLong();
            long seed = (long)chunkX * m ^ (long)chunkZ * n ^ worldSeed;
            setSeed(seed);
            return seed;
        }

        boolean[] checkPortalEyes() {
            boolean[] eyes = new boolean[12];
            for (int i = 0; i < 12; i++) {
                eyes[i] = nextFloat() > 0.9F;
            }
            return eyes;
        }
    }

    // ========================================================================
    // Main - Generate test vectors
    // ========================================================================

    public static void main(String[] args) {
        System.out.println("# Minecraft 1.21.4 RNG Test Vectors");
        System.out.println();

        // Test seeds
        long[] testSeeds = {
            0L, 1L, 42L, 12345L, -1L,
            Long.MAX_VALUE, Long.MIN_VALUE,
            0x5DEECE66DL,           // LCG multiplier
            281474976710655L,       // Max 48-bit value
            123456789012345L,
            0xDEADBEEFL,
            0xCAFEBABEL
        };

        // ====================================================================
        // Xoroshiro128++ tests
        // ====================================================================
        System.out.println("=== Xoroshiro128PlusPlus Tests ===");
        System.out.println("Format: seed,lo,hi,n1,n2,n3,f1,f2,f3");
        System.out.println();

        for (long seed : testSeeds) {
            long[] upgraded = upgradeSeedTo128bit(seed);
            Xoroshiro128PlusPlus rng = Xoroshiro128PlusPlus.fromSeed(seed);
            
            long n1 = rng.nextLong();
            long n2 = rng.nextLong();
            long n3 = rng.nextLong();
            
            rng = Xoroshiro128PlusPlus.fromSeed(seed);
            float f1 = rng.nextFloat();
            float f2 = rng.nextFloat();
            float f3 = rng.nextFloat();
            
            System.out.printf("seed=%d lo=%d hi=%d n1=%d n2=%d n3=%d f1=%.9f f2=%.9f f3=%.9f%n",
                seed, upgraded[0], upgraded[1], n1, n2, n3, f1, f2, f3);
        }

        // ====================================================================
        // XoroshiroRandomSource worldgen tests
        // ====================================================================
        System.out.println();
        System.out.println("=== XoroshiroRandomSource Worldgen Tests ===");
        System.out.println();

        // Test setDecorationSeed
        System.out.println("# setDecorationSeed(worldSeed, blockX, blockZ)");
        int[][] coords = { {0, 0}, {16, 16}, {-32, 48}, {1000, -2000} };
        for (long worldSeed : new long[] {0L, 12345L, -1L}) {
            for (int[] coord : coords) {
                XoroshiroRandomSource rng = new XoroshiroRandomSource(0);
                long decSeed = rng.setDecorationSeed(worldSeed, coord[0], coord[1]);
                float f1 = rng.nextFloat();
                float f2 = rng.nextFloat();
                System.out.printf("worldSeed=%d blockX=%d blockZ=%d -> decSeed=%d f1=%.9f f2=%.9f%n",
                    worldSeed, coord[0], coord[1], decSeed, f1, f2);
            }
        }

        // Test setFeatureSeed
        System.out.println();
        System.out.println("# setFeatureSeed(decorationSeed, featureIndex, step)");
        for (long decSeed : new long[] {0L, 12345L, -99999L}) {
            for (int fi = 0; fi < 3; fi++) {
                for (int step = 0; step < 2; step++) {
                    XoroshiroRandomSource rng = new XoroshiroRandomSource(0);
                    rng.setFeatureSeed(decSeed, fi, step);
                    float f1 = rng.nextFloat();
                    float f2 = rng.nextFloat();
                    System.out.printf("decSeed=%d fi=%d step=%d -> f1=%.9f f2=%.9f%n",
                        decSeed, fi, step, f1, f2);
                }
            }
        }

        // Test portal eyes with various world seeds
        System.out.println();
        System.out.println("=== Portal Eye Tests (direct seed) ===");
        for (long seed : testSeeds) {
            XoroshiroRandomSource rng = new XoroshiroRandomSource(seed);
            boolean[] eyes = rng.checkPortalEyes();
            StringBuilder sb = new StringBuilder();
            int count = 0;
            for (boolean eye : eyes) {
                sb.append(eye ? '1' : '0');
                if (eye) count++;
            }
            System.out.printf("seed=%d eyes=%s count=%d%n", seed, sb, count);
        }

        // ====================================================================
        // LegacyRandom tests (for reference)
        // ====================================================================
        System.out.println();
        System.out.println("=== LegacyRandom Tests ===");
        System.out.println("Format: seed,n1,n2,n3,f1,f2,f3");
        System.out.println();

        for (long seed : testSeeds) {
            LegacyRandom rng = new LegacyRandom(seed);
            int n1 = rng.nextInt();
            int n2 = rng.nextInt();
            int n3 = rng.nextInt();
            
            rng.setSeed(seed);
            rng.nextInt(); rng.nextInt(); rng.nextInt();
            float f1 = rng.nextFloat();
            float f2 = rng.nextFloat();
            float f3 = rng.nextFloat();
            
            System.out.printf("seed=%d n1=%d n2=%d n3=%d f1=%.9f f2=%.9f f3=%.9f%n",
                seed, n1, n2, n3, f1, f2, f3);
        }
    }
}
