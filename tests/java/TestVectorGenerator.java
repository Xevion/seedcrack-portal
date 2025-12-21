import java.util.concurrent.atomic.AtomicLong;

/**
 * Reference implementation to generate test vectors for validating Rust RNG.
 * Replicates Minecraft 1.21.4's LegacyRandomSource (java.util.Random)
 */
public class TestVectorGenerator {
    // Java LCG constants from LegacyRandomSource.java
    private static final long MULTIPLIER = 25214903917L;
    private static final long INCREMENT = 11L;
    private static final long MODULUS_MASK = 281474976710655L; // 2^48 - 1
    private static final float FLOAT_MULTIPLIER = 5.9604645E-8F; // 2^-24

    private final AtomicLong seed = new AtomicLong();

    public TestVectorGenerator(long seed) {
        setSeed(seed);
    }

    public void setSeed(long seed) {
        this.seed.set((seed ^ MULTIPLIER) & MODULUS_MASK);
    }

    // Core LCG step - mirrors LegacyRandomSource.next()
    private int next(int bits) {
        long oldSeed = seed.get();
        long newSeed = (oldSeed * MULTIPLIER + INCREMENT) & MODULUS_MASK;
        seed.set(newSeed);
        return (int)(newSeed >>> (48 - bits));
    }

    public float nextFloat() {
        return next(24) * FLOAT_MULTIPLIER;
    }

    public int nextInt() {
        return next(32);
    }

    public long nextLong() {
        int high = next(32);
        int low = next(32);
        return ((long)high << 32) + low;
    }

    // Portal eye check - mirrors StrongholdPieces.java:820-822
    public boolean[] checkPortalEyes() {
        boolean[] eyes = new boolean[12];
        for (int i = 0; i < 12; i++) {
            eyes[i] = nextFloat() > 0.9F;
        }
        return eyes;
    }

    public static void main(String[] args) {
        System.out.println("# Minecraft 1.21.4 RNG Test Vectors");
        System.out.println("# Format: seed,internal_seed,n1,n2,n3,f1,f2,f3,eyes");
        System.out.println();

        // Test seeds including edge cases
        long[] testSeeds = {
            0L,
            1L,
            42L,
            12345L,
            -1L,
            Long.MAX_VALUE,
            Long.MIN_VALUE,
            0x5DEECE66DL, // The multiplier itself
            281474976710655L, // Max 48-bit value
            // Random search space samples
            123456789012345L,
            987654321098765L,
            0xDEADBEEFL,
            0xCAFEBABEL
        };

        for (long seed : testSeeds) {
            TestVectorGenerator rng = new TestVectorGenerator(seed);
            
            // Record internal seed state after initialization
            long internalSeed = rng.seed.get();
            
            // Generate test outputs
            int n1 = rng.nextInt();
            int n2 = rng.nextInt();
            int n3 = rng.nextInt();
            
            // Reset for float generation
            rng.setSeed(seed);
            rng.nextInt(); rng.nextInt(); rng.nextInt(); // Skip to same state
            
            float f1 = rng.nextFloat();
            float f2 = rng.nextFloat();
            float f3 = rng.nextFloat();
            
            // Reset for portal check
            rng.setSeed(seed);
            boolean[] eyes = rng.checkPortalEyes();
            
            // Format: seed,internal_seed,n1,n2,n3,f1,f2,f3,eyes_as_binary
            StringBuilder eyeStr = new StringBuilder();
            for (boolean eye : eyes) {
                eyeStr.append(eye ? '1' : '0');
            }
            
            System.out.printf("%d,%d,%d,%d,%d,%.9f,%.9f,%.9f,%s%n",
                seed, internalSeed, n1, n2, n3, f1, f2, f3, eyeStr.toString());
        }
        
        System.out.println();
        System.out.println("# Additional sequences for specific seeds");
        
        // Generate longer sequences for pattern validation
        long[] detailedSeeds = {0L, 1L, 42L};
        for (long seed : detailedSeeds) {
            System.out.printf("%n# Seed %d - First 20 nextFloat() calls:%n", seed);
            TestVectorGenerator rng = new TestVectorGenerator(seed);
            for (int i = 0; i < 20; i++) {
                System.out.printf("%.9f%n", rng.nextFloat());
            }
        }
    }
}
