# Seedcrack Portal

A tool for finding Minecraft seeds where End Portals naturally generate with all 12 ender eyes inserted.

## The Problem

End Portal frames have a 10% chance each to spawn with an ender eye. For all 12 frames to spawn with eyes:

```
P(all 12 eyes) = (0.1)^12 = 1 / 1,000,000,000,000
```

That's **1 in 1 trillion** - astronomically rare.

## The Solution

Brute-force search through Minecraft seeds by simulating the RNG chain without loading chunks:

```
World Seed → Structure Seed → ChunkRandom → Portal RNG
```

Since generation is deterministic, we can check billions of seeds quickly.

## Setup

### 1. Generate Minecraft Sources

```bash
just setup
# or: ./gradlew genSources
```

This downloads and decompiles Minecraft 1.21.4 sources into `.gradle/loom-cache/`.

### 2. Inspect Minecraft Code

Use the `mcjar` commands (via `bun scripts/mcjar.ts`) to explore Minecraft's decompiled source:

```bash
# List all stronghold generation files
just mcjar list "net/minecraft/world/level/levelgen/structure/structures/Stronghold*"

# Read the End Portal generation code
just mcjar cat net/minecraft/world/level/levelgen/structure/structures/StrongholdPieces.java

# Search for RandomSource usage
just mcjar grep "nextFloat" net/minecraft/util/RandomSource.java

# Search across multiple files
just mcjar grep-all "PortalRoom" "net/minecraft/world/level/levelgen/structure/structures/*.java"

# Adjust context lines for grep (default 3)
just mcjar grep --context 10 "randomSource.nextFloat" net/minecraft/world/level/levelgen/structure/structures/StrongholdPieces.java
```

### 3. Key Files to Study

**RNG Implementation:**
- `net/minecraft/util/RandomSource.java` - Random number interface
- `net/minecraft/world/level/levelgen/LegacyRandomSource.java` - Legacy RNG impl
- `net/minecraft/world/level/levelgen/XoroshiroRandomSource.java` - Modern RNG

**Structure Generation:**
- `net/minecraft/world/level/levelgen/structure/structures/StrongholdPieces.java` - Portal generation (line ~200)
- `net/minecraft/world/level/chunk/ChunkGenerator.java` - Structure placement
- `net/minecraft/core/RegistryAccess.java` - World seed derivation

**Portal Room Logic:**
```java
// From StrongholdPieces.PortalRoom.postProcess()
boolean[] bls = new boolean[12];

for (int l = 0; l < bls.length; l++) {
    bls[l] = randomSource.nextFloat() > 0.9F;  // 10% chance per eye
    bl &= bls[l];
}
```

## Project Structure

```
seedcrack-portal/
├── src/                    # Rust implementation
│   ├── main.rs            # Entry point
│   └── rng.rs             # Minecraft RNG simulation
├── tests/
│   └── java/              # Java reference implementations for test vectors
│       └── TestVectorGenerator.java
├── build.gradle            # Gradle setup to fetch MC sources (reference only)
├── scripts/mcjar.ts        # Tool to inspect MC decompiled sources
├── refs/                   # Cloned reference repos (gitignored)
│   ├── cubiomes/          # C library for MC structure finding
│   └── SeedCrackerX/      # Seed reverse-engineering mod
├── Justfile               # Task commands
└── README.md              # This file
```

## Testing

### RNG Verification

The project includes a comprehensive test suite to ensure the Rust RNG exactly matches Minecraft's behavior:

```bash
# Run all tests
cargo test

# Generate fresh test vectors from Java reference
cd tests/java
javac TestVectorGenerator.java
java TestVectorGenerator > test_vectors.txt
```

**Test Coverage:**
- Basic RNG state evolution matches Java's LCG implementation
- Bounded integer generation (`nextInt(bound)`)
- Float generation (`nextFloat()`) - critical for 10% portal eye checks
- Portal eye patterns across 100 known seeds

### Adding New Test Cases

1. Add test seeds to `TestVectorGenerator.java`
2. Regenerate vectors: `java TestVectorGenerator > test_vectors.txt`
3. Run `cargo test` to verify Rust implementation matches

## Implementation Plan

### Phase 1: RNG Simulation ✓ COMPLETE
1. ✓ Extract `RandomSource` implementation from MC sources
2. ✓ Replicate seed initialization for structure generation
3. ✓ Replicate portal room decoration RNG
4. ✓ Create comprehensive test suite with Java reference vectors

### Phase 2: Structure Position Calculation
1. Study `StrongholdStructure` placement logic
2. Calculate stronghold positions from world seed
3. Derive portal room position and orientation

### Phase 3: Brute Force Search
1. Implement multi-threaded seed testing
2. Early rejection optimization (fail fast on first non-eye)
3. Progress tracking and result output

### Phase 4: Optimization
1. SIMD vectorization for parallel RNG
2. GPU acceleration (CUDA/OpenCL)
3. Distributed search coordination

## Expected Performance

**Search Space:**
- Total seeds: 2^48 (~281 trillion)
- Expected valid seeds: ~281,000
- At 1M seeds/sec: ~3.3 days (single-threaded)
- At 10M seeds/sec: ~8 hours (multi-threaded Rust)
- At 100M seeds/sec: ~48 minutes (future: SIMD/GPU)

## References

- [Cubiomes](https://github.com/Cubitect/cubiomes) - C library for structure finding
- [SeedCrackerX](https://github.com/19MisterX98/SeedCrackerX) - Reverse-engineer seeds from structures
- Minecraft Wiki: [End Portal Frame](https://minecraft.fandom.com/wiki/End_Portal_Frame)

## Tools

- **Rust**: High-performance seed cracker implementation
- **Gradle + Loom**: Fetch and decompile Minecraft sources (reference only)
- **Just**: Command runner for common tasks
- **Bun**: TypeScript runtime for `mcjar.ts` utility
