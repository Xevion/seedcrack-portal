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

1. A stronghold's start chunk is a ring position moved by a biome search, which needs the full 64-bit world seed. Ring positions and the random draws of that search come from the low 48 bits only.
2. The piece layout (which rooms exist, where the portal room is) is generated from `setLargeFeatureSeed(seed, startChunk)` on a Legacy 48-bit random. It depends only on the low 48 bits of the world seed and the start chunk.
3. Each chunk is later decorated with a Xoroshiro `WorldgenRandom`: `setDecorationSeed(worldSeed, chunkMinX, chunkMinZ)`, then `setFeatureSeed(.., 19, 4)` for strongholds. Pieces intersecting the chunk run `postProcess` in list order, sharing that one stream. The portal room's 12 eye rolls are the 12 draws after whatever the earlier pieces consumed (`draw_offset`).

Because the layout (and therefore `draw_offset`) is independent of the upper 16 bits of the world seed, one layout is evaluated once and its eye requirement is then checked against all 65,536 values of the upper bits, using a GF(2) jump-ahead matrix instead of stepping the generator.

The start chunk is the one input of a layout that the low 48 bits do not fix. The scan predicts it from the search's random draws (see [Predicting the start chunk](#predicting-the-start-chunk)) and confirms every candidate with the full biome search.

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
│   ├── stronghold.rs      # Ring positions, biome search seeds, setLargeFeatureSeed
│   ├── biome/             # Overworld climate sampler, the stronghold biome search and its prediction
│   ├── stronghold_gen.rs  # Stronghold layout and per-chunk draw offsets
│   ├── eye_scan.rs        # Jump-ahead eye check over the upper 16 seed bits (CPU)
│   ├── scan_gpu.rs        # Same check as a CUDA kernel
│   ├── carver/            # Terrain, aquifers and carvers: which stronghold walls are air
│   ├── structures/        # Mineshafts, trial chambers and ancient cities that cut terrain first
│   ├── features/          # Geodes, dungeons, lava lakes, large dripstone, and whether decoration order matters
│   ├── certify/           # The three above chained from a world seed: which shell cells are air when a stronghold places
│   ├── portal_scan.rs     # Ties layout and eye check together
│   └── scan_runner.rs     # `scan` command: ranges, checkpoints, output
├── tests/data/stronghold_truth/   # Real strongholds recorded from a 1.21.11 server
├── scripts/ground-truth/  # Server, in-process oracle, region-file and candidate verification tooling
└── scripts/mcjar.ts       # MC source inspection tool
```

## Usage

```bash
# Scan low-48-bit seeds 0..100000 (each covers 65,536 world seeds; about 8 of its 128 strongholds are scanned)
cargo run --release -- scan --start 0 --count 100000

# Resume a scan with its saved --eyes, --max-pick and --output; --cpu forces the CPU backend
cargo run --release -- scan --resume

# Validation mode: require only the first 7 eyes so hits are common
cargo run --release -- scan --start 0 --count 20000 --eyes 7
```

Each stronghold is generated at its predicted start chunk, and only strongholds whose prediction is likely to be real are scanned (`--max-pick`, see [Predicting the start chunk](#predicting-the-start-chunk)). Every candidate is then checked in-process against the game's biome search (`biome::StrongholdFinder`): candidates whose real start chunk is the one scanned are appended to `candidates.txt`, the others go to `candidates.shifted.txt` with their real start, because their layout is not the real one. The check reads worldgen data from the local 1.21.11 jar (`MC_JAR`, default the loom cache; `--skip-biome-check` turns it off). `scripts/ground-truth/verify_candidates.py` confirms a candidate on a real server.

A checkpoint written by a scan of ring positions, from before start chunks were predicted, cannot be resumed; start a new scan.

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
- The predicted start chunk against the biome search, for about 2,000 strongholds and the 30 recorded ones, wherever the prediction is certain
- The certifier chain (`certify/`) against the game's shell air for 29 strongholds, from the world seed alone (`tests/chain_oracle.rs`); `examples/chain_compare.rs` runs it over a whole oracle dump
- The known 12-eye seed `-4009611042014201934` is recovered from its predicted start chunk, on the CPU and the GPU

## Performance

- Probability a given portal has 12 eyes: 1 in 10^12. About 38% of the scanned layouts sit at the stronghold's real start chunk (15,057 of 39,743 seven-eye candidates), and the draw offset is exact only when no earlier piece crosses the portal chunk (an upper bound otherwise), so expect roughly 3 x 10^12 portal checks per hit.
- CPU: about 200M portal checks/s on 16 threads
- GPU (GTX 1080 Ti): about 17G portal checks/s at the default `--max-pick`, bounded by the kernel, which filters on 30 bits of the first eye roll before the exact check. About 9% of GPU time goes to the per-seed tables of decoration multipliers, which about 8 layouts share instead of 128. Selecting strongholds and generating layouts needs about 4 CPU cores to keep up.

### Predicting the start chunk

The game moves each stronghold from its ring position with `findBiomeHorizontal`: it scans the 57x57 quarts around the ring position and keeps one of those in a preferred biome by reservoir sampling, replacing its choice at the k-th preferred quart when `nextInt(k + 1)` is 0. Which quarts are preferred depends on all 64 seed bits, and only about 12% of strongholds end up in their ring chunk.

The draws come from a random seeded by the low 48 bits alone, so those bits fix the last k whose draw is 0, called the pick here. The search keeps the preferred quart number pick whenever there are that many. If every quart scanned up to the pick is preferred, that is simply quart number pick of the square, and its chunk is known without looking at any biome. The scan generates the layout at that chunk.

An early pick needs fewer preferred quarts in a row, so the prediction is real more often. `--max-pick` sets the latest pick that is still scanned:

| `--max-pick` | Strongholds scanned | Predicted start is real | Portal checks/s | Real 12-eye portals per GPU-second, relative |
| --- | --- | --- | --- | --- |
| ring chunk, no prediction | all | 12.3% | 19.3G | 1.0 |
| 3248 (every stronghold) | all | 21.8% | 19.3G | 1.8 |
| 1023 | 32% | 29.9% | 18.9G | 2.4 |
| 511 | 16% | 33.2% | 18.4G | 2.6 |
| 316 | 9.8% | 35.3% | 17.9G | 2.7 |
| 200 (default) | 6.2% | 37.9% | 17.1G | 2.7 |
| 100 | 3.1% | 41.7% | 15.4G | 2.7 |
| 63 | 2.0% | 45.9% | 13.9G | 2.7 |
| 31 | 1.0% | 53.6% | 12.3G | 2.8 |
| 15 | 0.5% | 58.8% | 10.9G | 2.7 |

The share of real predictions is measured on about 39,000 seven-eye candidates per row, each confirmed with the full biome search (the 3248 row on 61,440 placements, the 63, 31 and 15 rows on every stronghold they select in 40,000 seeds). The ring row's rate is the 3248 row's, since both scan 128 layouts per seed. The rate falls with the limit because fewer layouts of a low-48-bit seed share that seed's tables on the GPU. The two effects cancel from about 15 to 300, within the 3% the rates vary between runs, and the default sits in that range.

## References

- [Cubiomes](https://github.com/Cubitect/cubiomes) - C library for MC structure finding
- [SeedCrackerX](https://github.com/19MisterX98/SeedCrackerX) - Reverse-engineer seeds
- [Minecraft Wiki: End Portal Frame](https://minecraft.wiki/w/End_Portal_Frame#Natural_generation)
