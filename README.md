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

```bash
# Generate Minecraft 1.21.4 decompiled sources (one-time)
just setup

# Inspect Minecraft code
just mcjar cat net/minecraft/world/level/levelgen/structure/structures/StrongholdPieces.java
just mcjar grep "nextFloat" <file>
just mcjar list "net/minecraft/world/level/levelgen/**"
```

**Key Minecraft code** (read-only reference):
- `StrongholdPieces.java` - Portal generation logic
- `LegacyRandomSource.java` - Java LCG implementation
- `XoroshiroRandomSource.java` - Modern RNG

Portal eye generation:
```java
// StrongholdPieces.PortalRoom.postProcess()
for (int l = 0; l < 12; l++) {
    hasEye[l] = randomSource.nextFloat() > 0.9F;  // 10% chance
}
```

## Project Structure

```
seedcrack-portal/
├── src/
│   ├── rng/               # Modular RNG (legacy, xoroshiro, seed_upgrade)
│   ├── cpu.rs             # Multi-threaded CPU backend
│   ├── gpu.rs             # CUDA GPU backend
│   ├── checkpoint.rs      # Save/resume support
│   ├── searcher.rs        # Backend trait
│   └── main.rs            # CLI orchestration
├── tests/java/            # Java test vector generator
├── scripts/mcjar.ts       # MC source inspection tool
└── build.gradle           # MC source decompilation (reference only)
```

## Usage

```bash
# CPU backend (multi-threaded)
cargo run --release -- cpu --start 0 --end 1000000

# GPU backend (CUDA)
cargo run --release -- gpu --start 0 --end 1000000

# Resume from checkpoint
cargo run --release -- cpu --checkpoint checkpoint.json
```

## Testing

```bash
# Verify RNG matches Minecraft behavior
cargo test

# Regenerate test vectors (if needed)
cd tests/java
javac TestVectorGenerator.java && java TestVectorGenerator
```

Tests validate:
- Java LCG state evolution
- `nextInt(bound)` and `nextFloat()` correctness
- Portal eye generation patterns

## Implementation Status

- ✓ RNG simulation (legacy + xoroshiro)
- ✓ CPU backend (rayon parallelization)
- ✓ GPU backend (CUDA)
- ✓ Checkpoint/resume system
- ✓ Test suite with Java reference vectors
- Future: Structure position calculation, distributed search

## Performance

**Search Space:**
- Total seeds: 2^48 (~281 trillion)
- Expected valid seeds: ~281k
- CPU: 1M-10M seeds/sec → ~8 hours
- GPU: 100M+ seeds/sec target → ~48 minutes

## References

- [Cubiomes](https://github.com/Cubitect/cubiomes) - C library for MC structure finding
- [SeedCrackerX](https://github.com/19MisterX98/SeedCrackerX) - Reverse-engineer seeds
- [Minecraft Wiki: End Portal Frame](https://minecraft.fandom.com/wiki/End_Portal_Frame)
