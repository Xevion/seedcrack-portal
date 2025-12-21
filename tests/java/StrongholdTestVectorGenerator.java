import java.util.ArrayList;
import java.util.List;
import java.util.Random;

/**
 * Generates test vectors for stronghold position calculation and seed derivation.
 * This replicates Minecraft 1.21.4's exact logic for stronghold placement.
 * 
 * Based on:
 * - ConcentricRingsStructurePlacement.java (ring generation)
 * - WorldgenRandom.java (seed derivation)
 * - StrongholdStructure.java (structure generation)
 * 
 * Compile: javac StrongholdTestVectorGenerator.java
 * Run: java StrongholdTestVectorGenerator
 */
public class StrongholdTestVectorGenerator {
    
    // Minecraft 1.21.4 stronghold configuration
    private static final int DISTANCE = 32;  // Distance between rings (in chunks)
    private static final int SPREAD = 3;     // Initial number of strongholds in first ring
    private static final int COUNT = 128;    // Total strongholds
    
    public static void main(String[] args) {
        System.out.println("=== Stronghold Position Test Vectors ===");
        System.out.println();
        
        // Test multiple world seeds
        long[] testSeeds = {
            0L,
            12345L,
            -9876543210L,
            340454221380L,  // One of our found portal seeds
            824310659967L,  // Another found portal seed
            1234567890123456L,
            Long.MAX_VALUE,
            Long.MIN_VALUE
        };
        
        for (long worldSeed : testSeeds) {
            System.out.println("World Seed: " + worldSeed);
            System.out.println("Stronghold positions (first 20):");
            
            List<ChunkPos> positions = generateStrongholdPositions(worldSeed);
            for (int i = 0; i < Math.min(20, positions.size()); i++) {
                ChunkPos pos = positions.get(i);
                System.out.println("  [" + i + "] chunk=(" + pos.x + ", " + pos.z + ") block=(" + 
                                   (pos.x * 16 + 8) + ", " + (pos.z * 16 + 8) + ")");
            }
            System.out.println();
        }
        
        System.out.println("=== Seed Derivation Test Vectors ===");
        System.out.println();
        
        // Test seed derivation: world_seed + chunk_pos -> portal RNG seed
        for (long worldSeed : new long[]{0L, 12345L, 340454221380L}) {
            System.out.println("World Seed: " + worldSeed);
            List<ChunkPos> positions = generateStrongholdPositions(worldSeed);
            
            // Test first 5 strongholds
            for (int i = 0; i < Math.min(5, positions.size()); i++) {
                ChunkPos pos = positions.get(i);
                
                // Calculate the portal RNG seed for this stronghold
                long portalSeed = derivePortalSeed(worldSeed, pos.x, pos.z);
                
                System.out.println("  Stronghold[" + i + "] at chunk (" + pos.x + ", " + pos.z + "):");
                System.out.println("    Portal RNG seed: " + portalSeed);
                System.out.println("    Portal RNG seed (hex): 0x" + Long.toHexString(portalSeed).toUpperCase());
                
                // Also show the intermediate steps
                long largeFeatureSeed = calculateLargeFeatureSeed(worldSeed, pos.x, pos.z);
                System.out.println("    Large feature seed: " + largeFeatureSeed);
            }
            System.out.println();
        }
        
        System.out.println("=== Reverse Lookup Test ===");
        System.out.println();
        
        // Given a portal RNG seed, find which world seeds could produce it
        long targetPortalSeed = 340454221380L;
        System.out.println("Target portal RNG seed: " + targetPortalSeed);
        System.out.println("Searching world seeds 0-1000000 for matches...");
        
        int matchCount = 0;
        for (long worldSeed = 0; worldSeed < 1000000L && matchCount < 10; worldSeed++) {
            List<ChunkPos> positions = generateStrongholdPositions(worldSeed);
            for (int i = 0; i < positions.size(); i++) {
                ChunkPos pos = positions.get(i);
                long portalSeed = derivePortalSeed(worldSeed, pos.x, pos.z);
                
                if (portalSeed == targetPortalSeed) {
                    System.out.println("  MATCH: world_seed=" + worldSeed + 
                                       " stronghold[" + i + "] at chunk(" + pos.x + ", " + pos.z + ")");
                    matchCount++;
                }
            }
        }
        
        if (matchCount == 0) {
            System.out.println("  No matches found in range.");
        }
    }
    
    /**
     * Generate stronghold positions using Minecraft's concentric rings algorithm.
     * Based on ConcentricRingsStructurePlacement::generateRingPositions
     */
    private static List<ChunkPos> generateStrongholdPositions(long worldSeed) {
        List<ChunkPos> positions = new ArrayList<>();
        
        // The "concentric rings seed" is derived from the world seed
        // In MC, this goes through RandomState, but for strongholds it's: worldSeed XOR salt
        // The salt for strongholds is 0 (no structure-specific salt for strongholds)
        long concentricRingsSeed = worldSeed;
        
        Random random = new Random(concentricRingsSeed);
        double angle = random.nextDouble() * Math.PI * 2.0;
        
        int currentRingIndex = 0;
        int strongholdsInCurrentRing = 0;
        int strongholdsPerRing = SPREAD;
        
        for (int i = 0; i < COUNT; i++) {
            // Calculate distance from origin
            // Formula: 4 * distance + distance * ringIndex * 6 + randomOffset
            double distance = 4 * DISTANCE + DISTANCE * currentRingIndex * 6 
                            + (random.nextDouble() - 0.5) * (DISTANCE * 2.5);
            
            // Convert polar to cartesian (in chunk coordinates)
            int chunkX = (int)Math.round(Math.cos(angle) * distance);
            int chunkZ = (int)Math.round(Math.sin(angle) * distance);
            
            positions.add(new ChunkPos(chunkX, chunkZ));
            
            // Advance angle for next stronghold in ring
            angle += (Math.PI * 2.0) / strongholdsPerRing;
            
            strongholdsInCurrentRing++;
            if (strongholdsInCurrentRing >= strongholdsPerRing) {
                // Move to next ring
                currentRingIndex++;
                strongholdsInCurrentRing = 0;
                
                // Increase strongholds per ring: k += 2*k/(m+1)
                strongholdsPerRing += 2 * strongholdsPerRing / (currentRingIndex + 1);
                strongholdsPerRing = Math.min(strongholdsPerRing, COUNT - i - 1);
                
                // Random angle offset for new ring
                angle += random.nextDouble() * Math.PI * 2.0;
            }
        }
        
        return positions;
    }
    
    /**
     * Derive the portal RNG seed from world seed and stronghold chunk position.
     * This follows the chain: worldSeed -> largeFeatureSeed -> xoroshiro state
     */
    private static long derivePortalSeed(long worldSeed, int chunkX, int chunkZ) {
        // Step 1: Calculate large feature seed
        // Based on WorldgenRandom::setLargeFeatureSeed
        long largeFeatureSeed = calculateLargeFeatureSeed(worldSeed, chunkX, chunkZ);
        
        // Step 2: The largeFeatureSeed becomes the input to XoroshiroRandomSource
        // In StrongholdStructure.java line 27:
        //   generationContext.random().setLargeFeatureSeed(seed, chunkX, chunkZ)
        // This sets the RNG state, which is then used for portal generation
        
        // The portal RNG seed is the largeFeatureSeed that gets passed to XoroshiroRandomSource
        return largeFeatureSeed;
    }
    
    /**
     * Calculate large feature seed using WorldgenRandom::setLargeFeatureSeed logic
     */
    private static long calculateLargeFeatureSeed(long worldSeed, int chunkX, int chunkZ) {
        Random random = new Random(worldSeed);
        long m = random.nextLong();
        long n = random.nextLong();
        long largeFeatureSeed = (long)chunkX * m ^ (long)chunkZ * n ^ worldSeed;
        return largeFeatureSeed;
    }
    
    /**
     * Upgrade 64-bit seed to 128-bit using RandomSupport::upgradeSeedTo128bit
     */
    private static Seed128bit upgradeSeedTo128bit(long seed) {
        Seed128bit unmixed = upgradeSeedTo128bitUnmixed(seed);
        return new Seed128bit(mixStafford13(unmixed.lo), mixStafford13(unmixed.hi));
    }
    
    /**
     * RandomSupport::upgradeSeedTo128bitUnmixed
     */
    private static Seed128bit upgradeSeedTo128bitUnmixed(long seed) {
        long lo = seed ^ 7640891576956012809L;  // SILVER_RATIO_64
        long hi = lo + -7046029254386353131L;   // GOLDEN_RATIO_64
        return new Seed128bit(lo, hi);
    }
    
    /**
     * RandomSupport::mixStafford13
     */
    private static long mixStafford13(long z) {
        z = (z ^ (z >>> 30)) * 0xBF58476D1CE4E5B9L;
        z = (z ^ (z >>> 27)) * 0x94D049BB133111EBL;
        return z ^ (z >>> 31);
    }
    
    static class ChunkPos {
        final int x, z;
        ChunkPos(int x, int z) {
            this.x = x;
            this.z = z;
        }
    }
    
    static class Seed128bit {
        final long lo, hi;
        Seed128bit(long lo, long hi) {
            this.lo = lo;
            this.hi = hi;
        }
    }
}
