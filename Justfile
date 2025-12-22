# Build release binary
build:
    cargo build -q --release

# Run release binary with arguments
run *args:
    cargo run -q --release -- {{args}}

# Run benchmark and save results
# Usage: just bench [name] [backend]
#   just bench           -> bench/latest.json (CPU + GPU if available)
#   just bench base      -> bench/base.json
#   just bench base cpu  -> bench/base.json (CPU only)
#   just bench base gpu  -> bench/base.json (GPU only)
bench name="latest" backend="":
    @cargo build -q --release 2>/dev/null
    @mkdir -p bench
    @target/release/seedcrack-portal bench {{ if backend == "cpu" { "--cpu" } else if backend == "gpu" { "--gpu" } else { "" } }} > bench/{{name}}.json
    @echo "Results saved to bench/{{name}}.json"

# Compare two benchmark results
# Usage: just bench-compare [a] [b]
#   just bench-compare           -> compare latest vs base
#   just bench-compare new old   -> compare new vs old
bench-compare a="latest" b="base":
    bun scripts/bench-compare.ts bench/{{a}}.json bench/{{b}}.json

# Query Minecraft source JAR (reference only - for studying MC internals)
# Usage:
#   just mcjar list net/minecraft/world/level/levelgen/
#   just mcjar cat net/minecraft/world/level/chunk/ChunkGenerator.java
#   just mcjar grep "RandomSource" net/minecraft/util/RandomSource.java
mcjar *args:
    bun scripts/mcjar.ts {{args}}

# Generate Minecraft decompiled sources (one-time setup for reference)
setup:
    ./gradlew genSources
