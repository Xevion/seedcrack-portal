# Query Minecraft source JAR
# Usage:
#   just mcjar list net/minecraft/world/level/levelgen/        # List classes in package
#   just mcjar cat net/minecraft/world/level/chunk/ChunkGenerator.java    # Read entire class
#   just mcjar grep "RandomSource" net/minecraft/util/RandomSource.java  # Search in class
#   just mcjar grep-all "nextFloat" 'net/minecraft/util/*.java'  # Search multiple files
mcjar *args:
    bun scripts/mcjar.ts {{args}}

# Generate Minecraft sources (run this first!)
setup:
    ./gradlew genSources

# Build the project
build:
    ./gradlew build

# Clean build artifacts
clean:
    ./gradlew clean
