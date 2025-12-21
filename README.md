# seedcrack-portal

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
World Seed (64-bit) → Portal Seed (48-bit) → 12 Eye Checks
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
│   ├── progress.rs        # Progress display
│   ├── parse.rs           # CLI argument parsing
│   ├── searcher.rs        # Backend trait
│   └── main.rs            # CLI orchestration
├── tests/java/            # Java test vector generator
├── scripts/mcjar.ts       # MC source inspection tool
└── build.gradle           # MC source decompilation (reference only)
```

## Usage

**Search for valid portal seeds:**

```bash
# CPU backend (multi-threaded)
cargo run --release -- --cpu --start 0 --end 1000000

# GPU backend (CUDA, auto-detected if available)
cargo run --release -- --gpu --start 0 --end 1000000

# Resume from checkpoint
cargo run --release -- --resume

# Benchmark performance
cargo run --release -- bench
```

**Find matching world seeds:**

```bash
# Lookup world seeds from found portal seeds
cargo run --release -- lookup --input found_seeds.txt --output world_seeds.txt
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

## Performance

**Portal Seed Search:**
- Portal seed search space: 2^48 (~281 trillion)
- Expected valid portal seeds: ~281 (1 in 1 trillion)
- CPU: ~2.1 billion portal seeds/sec → ~1.6 days
- GPU: ~14.6 billion portal seeds/sec → ~5.6 hours

**World Seed Lookup:**
- World seed search space: 2^64 (~18 quintillion)
- Expected matching world seeds: ~144k (each world seed has 128 strongholds)
- Each matching world seed contains ≥1 valid portal

## References

- [Cubiomes](https://github.com/Cubitect/cubiomes) - C library for MC structure finding
- [SeedCrackerX](https://github.com/19MisterX98/SeedCrackerX) - Reverse-engineer seeds
- [Minecraft Wiki: End Portal Frame](https://minecraft.wiki/w/End_Portal_Frame#Natural_generation)
