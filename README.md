# seedcrack-portal

A tool for finding Minecraft seeds where End Portals naturally generate with all 12 ender eyes inserted.

## The Problem

End Portal frames have a 10% chance each to spawn with an ender eye. For all 12 frames to spawn with eyes:

```
P(all 12 eyes) = (0.1)^12 = 1 / 1,000,000,000,000
```

That's **1 in 1 trillion** - astronomically rare.

## How the eyes are actually decided

Verified against a real 1.21.11 server (`scripts/ground-truth/`) and the decompiled sources:

1. A stronghold's start chunk is a ring position nudged to a preferred biome (needs the full 64-bit world seed). Ring positions come from the low 48 bits only.
2. The piece layout (which rooms exist, where the portal room is) is generated from `setLargeFeatureSeed(seed, startChunk)` on a Legacy 48-bit random. It depends only on the low 48 bits of the world seed and the start chunk.
3. Each chunk is later decorated with a Xoroshiro `WorldgenRandom`: `setDecorationSeed(worldSeed, chunkMinX, chunkMinZ)`, then `setFeatureSeed(.., 19, 4)` for strongholds. Pieces intersecting the chunk run `postProcess` in list order, sharing that one stream. The portal room's 12 eye rolls are the 12 draws after whatever the earlier pieces consumed (`draw_offset`).

Because the layout (and therefore `draw_offset`) is independent of the upper 16 bits of the world seed, one layout is evaluated once and its eye requirement is then checked against all 65,536 values of the upper bits, using a GF(2) jump-ahead matrix instead of stepping the generator.

An earlier version of this project assumed the eyes were the first 12 draws of the large-feature seed and searched a 2^48 "portal seed" space. That does not match the game, and that pipeline (`search`, `reverse`, `verify`, `bench`) has been removed. Any `found_seeds.txt` / `world_seeds.txt` it produced should be discarded.

## Setup

```bash
# Generate Minecraft 1.21.11 decompiled sources (one-time)
just setup

# Inspect Minecraft code
just mcjar cat net/minecraft/world/level/levelgen/structure/structures/StrongholdPieces.java
just mcjar grep "nextFloat" <file>
just mcjar list "net/minecraft/world/level/levelgen/**"
```

**Key Minecraft code** (read-only reference, 1.21.11):

- `ChunkGenerator.applyBiomeDecoration` - seeds the per-chunk random
- `WorldgenRandom.java` - `setDecorationSeed`, `setFeatureSeed`, `setLargeFeatureSeed`
- `StrongholdStructure.java` / `StrongholdPieces.java` - layout and `postProcess`
- `ChunkGeneratorStructureState.java` - concentric ring positions

## Project Structure

```
seedcrack-portal/
├── src/
│   ├── rng/               # Legacy LCG, Xoroshiro128++, WorldgenRandom
│   ├── stronghold.rs      # Ring positions, setLargeFeatureSeed
│   ├── biome/             # Overworld climate sampler and the stronghold biome search
│   ├── stronghold_gen.rs  # Stronghold layout and per-chunk draw offsets
│   ├── eye_scan.rs        # Jump-ahead eye check over the upper 16 seed bits (CPU)
│   ├── scan_gpu.rs        # Same check as a CUDA kernel
│   ├── portal_scan.rs     # Ties layout and eye check together
│   └── scan_runner.rs     # `scan` command: ranges, checkpoints, output
├── tests/data/stronghold_truth/   # Real strongholds recorded from a 1.21.11 server
├── scripts/ground-truth/  # Server, region-file and candidate verification tooling
└── scripts/mcjar.ts       # MC source inspection tool
```

## Usage

```bash
# Scan low-48-bit seeds 0..1000 (each covers 65,536 world seeds x 128 strongholds)
cargo run --release -- scan --start 0 --count 1000

# Resume a scan with its saved --eyes and --output; --cpu forces the CPU backend
cargo run --release -- scan --resume

# Validation mode: require only the first 5 eyes so hits are common
cargo run --release -- scan --start 0 --count 4 --eyes 5
```

The scan assumes each stronghold sits at its ring position. Every candidate is then checked in-process against the game's biome search (`biome::StrongholdFinder`): candidates at their real start chunk are appended to `candidates.txt`, moved ones go to `candidates.shifted.txt` with their real start. The check reads worldgen data from the local 1.21.11 jar (`MC_JAR`, default the loom cache; `--skip-biome-check` turns it off). `scripts/ground-truth/verify_candidates.py` confirms a candidate on a real server.

## Testing

```bash
just test
just test-gpu   # GPU vs CPU, needs CUDA
```

What the tests pin down:

- RNG primitives and `WorldgenRandom` against vectors from the real 1.21.11 classes (`tests/java/WorldgenReference.java`)
- The stronghold generator against 30 real strongholds: every piece, bounding box and orientation
- Predicted eye rolls against the recorded frames of those strongholds
- Start chunks after the biome search against all 30 recorded strongholds, exactly
- The known 12-eye seed `-4009611042014201934` is recovered from its layout

## Performance

- Probability a given portal has 12 eyes: 1 in 10^12. Only strongholds left at their ring position (about 12%, measured over 200 seeds) are reachable, and the draw offset is exact only when no earlier piece crosses the portal chunk (an upper bound otherwise), so expect roughly 10^13 portal checks per hit.
- CPU: about 200M portal checks/s on 16 threads
- GPU (GTX 1080 Ti): about 16.5G portal checks/s, bounded by the kernel, which filters on 30 bits of the first eye roll before the exact check; layout generation needs a little over 2 CPU cores

### Why shifted strongholds are not scanned

A shifted stronghold's start chunk depends on which quarts around its ring position are in a preferred biome, and that depends on all 64 seed bits. The ring position and the random stream that picks among those quarts come from the low 48 bits only, so the start chunk is one of the roughly 15x15 chunks around the ring position, and which one cannot be known per layout.

Covering them would mean generating a layout for every chunk in that window and scanning each against all 65,536 upper-bit values: about 225 times the work per stronghold, to cover the remaining 88% instead of 12%. That is about 30 times fewer hits per GPU-second than scanning more low-48-bit seeds at ring positions, and the 2^48 low seeds will not run out, so the scan stays on unshifted strongholds. Candidates whose stronghold turns out to be shifted go to `candidates.shifted.txt`; their predicted layout is not the real one.

## References

- [Cubiomes](https://github.com/Cubitect/cubiomes) - C library for MC structure finding
- [SeedCrackerX](https://github.com/19MisterX98/SeedCrackerX) - Reverse-engineer seeds
- [Minecraft Wiki: End Portal Frame](https://minecraft.wiki/w/End_Portal_Frame#Natural_generation)
