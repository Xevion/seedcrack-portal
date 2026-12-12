alias c := check
alias t := test

# Format, lint and test; the bar for a change
gate: fmt-check check test

# Clippy over every target, warnings as errors
check:
    cargo clippy -q --all-targets -- -D warnings

fmt:
    cargo fmt

fmt-check:
    cargo fmt --check

test *args:
    cargo nextest run {{args}}

# GPU kernel against the CPU reference (needs CUDA)
test-gpu:
    cargo test -q --lib scan_gpu -- --ignored

# Build release binary
build:
    cargo build -q --release

# Run release binary with arguments
run *args:
    cargo run -q --release -- {{args}}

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
