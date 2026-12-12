"""Extract the decompiled 1.21.11 sources the draw oracle instruments and add its hook calls.

usage: oracle_patch.py SOURCES_JAR OUT_DIR

Nothing Mojang-derived is committed: the patched copies are written to OUT_DIR at build time
and compiled ahead of the game jar. Every edit only inserts a call into `oracle.Hooks`; it never
changes what the game computes. Each anchor must match exactly once or the script fails.
"""
import os
import sys
import zipfile

PREFIX = "net/minecraft/"

PATCHES = {
    # StructureStart.placeInChunk: bracket each piece's postProcess.
    "world/level/levelgen/structure/StructureStart.java": [
        (
            """			BlockPos blockPos2 = new BlockPos(blockPos.getX(), boundingBox2.minY(), blockPos.getZ());

			for (StructurePiece structurePiece : list) {
				if (structurePiece.getBoundingBox().intersects(boundingBox)) {
					structurePiece.postProcess(worldGenLevel, structureManager, chunkGenerator, randomSource, boundingBox, chunkPos, blockPos2);
				}
			}

			this.structure.afterPlace(worldGenLevel, structureManager, chunkGenerator, randomSource, boundingBox, chunkPos, this.pieceContainer);
""",
            """			BlockPos blockPos2 = new BlockPos(blockPos.getX(), boundingBox2.minY(), blockPos.getZ());
			Object oracleCtx = oracle.Hooks.structureBegin(this, worldGenLevel, randomSource, chunkPos);
			int oracleIdx = 0;

			for (StructurePiece structurePiece : list) {
				if (structurePiece.getBoundingBox().intersects(boundingBox)) {
					oracle.Hooks.pieceBegin(oracleCtx, structurePiece, oracleIdx, worldGenLevel, boundingBox);
					structurePiece.postProcess(worldGenLevel, structureManager, chunkGenerator, randomSource, boundingBox, chunkPos, blockPos2);
					oracle.Hooks.pieceEnd(oracleCtx, structurePiece, oracleIdx);
				}

				oracleIdx++;
			}

			this.structure.afterPlace(worldGenLevel, structureManager, chunkGenerator, randomSource, boundingBox, chunkPos, this.pieceContainer);
			oracle.Hooks.structureEnd(oracleCtx);
""",
        ),
    ],
    # StructurePiece.placeBlock: report the end portal frame states (the 12 eye rolls).
    "world/level/levelgen/structure/StructurePiece.java": [
        (
            """	protected void placeBlock(WorldGenLevel worldGenLevel, BlockState blockState, int i, int j, int k, BoundingBox boundingBox) {
		BlockPos blockPos = this.getWorldPos(i, j, k);
""",
            """	protected void placeBlock(WorldGenLevel worldGenLevel, BlockState blockState, int i, int j, int k, BoundingBox boundingBox) {
		BlockPos blockPos = this.getWorldPos(i, j, k);
		oracle.Hooks.placeBlock(this, blockState, blockPos);
""",
        ),
    ],
    # WorldGenRegion.setBlock: report writes that turn a block into air.
    "server/level/WorldGenRegion.java": [
        (
            """			BlockState blockState2 = chunkAccess.setBlockState(blockPos, blockState, i);
""",
            """			BlockState blockState2 = chunkAccess.setBlockState(blockPos, blockState, i);
			oracle.Hooks.regionSet(this, blockPos, blockState2, blockState, this.currentlyGenerating);
				oracle.FeatureHooks.regionSet(this, blockPos, blockState2, blockState, this.currentlyGenerating);
""",
        ),
    ],
    # Beardifier.forStructuresInChunk: report the pieces and junctions that bend a chunk's terrain.
    "world/level/levelgen/Beardifier.java": [
        (
            """				return new Beardifier(List.copyOf(list2), List.copyOf(list3), boundingBox3);
""",
            """				oracle.Hooks.beardifier(chunkPos, list2, list3);
				oracle.MineshaftHooks.beardDone(chunkPos, list2, list3);
				return new Beardifier(List.copyOf(list2), List.copyOf(list3), boundingBox3);
""",
        ),
        (
            """			List<Beardifier.Rigid> list2 = new ArrayList();
""",
            """			List<Beardifier.Rigid> list2 = new ArrayList();
			oracle.MineshaftHooks.beardBegin();
""",
        ),
        (
            """								list2.add(new Beardifier.Rigid(poolElementStructurePiece.getBoundingBox(), terrainAdjustment, poolElementStructurePiece.getGroundLevelDelta()));
""",
            """								list2.add(new Beardifier.Rigid(poolElementStructurePiece.getBoundingBox(), terrainAdjustment, poolElementStructurePiece.getGroundLevelDelta()));
								oracle.MineshaftHooks.beardOwner(structureStart, 0);
""",
        ),
        (
            """									list3.add(jigsawJunction);
""",
            """									list3.add(jigsawJunction);
									oracle.MineshaftHooks.beardOwner(structureStart, 1);
""",
        ),
        (
            """							list2.add(new Beardifier.Rigid(structurePiece.getBoundingBox(), terrainAdjustment, 0));
""",
            """							list2.add(new Beardifier.Rigid(structurePiece.getBoundingBox(), terrainAdjustment, 0));
							oracle.MineshaftHooks.beardOwner(structureStart, 0);
""",
        ),
    ],
    # NoiseBasedChunkGenerator: the end of the noise fill, and applyCarvers' pre-carver state and carve calls.
    "world/level/levelgen/NoiseBasedChunkGenerator.java": [
        (
            """		noiseChunk.stopInterpolation();
		return chunkAccess;
""",
            """		noiseChunk.stopInterpolation();
		oracle.Hooks.noised(chunkAccess);
		oracle.MineshaftHooks.noised(chunkAccess);
		return chunkAccess;
""",
        ),
        (
            """			CarvingMask carvingMask = ((ProtoChunk)chunkAccess).getOrCreateCarvingMask();
""",
            """			CarvingMask carvingMask = ((ProtoChunk)chunkAccess).getOrCreateCarvingMask();
			oracle.Hooks.carveBegin(chunkAccess);
""",
        ),
        (
            """							configuredWorldCarver.carve(carvingContext, chunkAccess, biomeManager2::getBiome, worldgenRandom, aquifer, chunkPos2, carvingMask);
""",
            """							configuredWorldCarver.carve(carvingContext, chunkAccess, biomeManager2::getBiome, worldgenRandom, aquifer, chunkPos2, carvingMask);
							oracle.Hooks.carved(chunkAccess, holder, chunkPos2);
""",
        ),
    ],
    # ChunkStatusTasks: the chunk as the carvers leave it, the baseline for what decoration changes.
    "world/level/chunk/status/ChunkStatusTasks.java": [
        (
            """				serverLevel.structureManager().forWorldGenRegion(worldGenRegion),
				chunkAccess
			);
		return CompletableFuture.completedFuture(chunkAccess);
""",
            """				serverLevel.structureManager().forWorldGenRegion(worldGenRegion),
				chunkAccess
			);
		oracle.MineshaftHooks.carversDone(serverLevel, chunkAccess);
		return CompletableFuture.completedFuture(chunkAccess);
""",
        ),
    ],
    # MineshaftPieces: report each piece's invalid-location verdict and the biome it looked at.
    "world/level/levelgen/structure/structures/MineshaftPieces.java": [
        (
            """	@Nullable
	private static MineshaftPieces.MineShaftPiece createRandomShaftPiece(""",
            """	private static MineshaftPieces.@Nullable MineShaftPiece createRandomShaftPiece(""",
        ),
        (
            """	@Nullable
	static MineshaftPieces.MineShaftPiece generateAndAddPiece(""",
            """	static MineshaftPieces.@Nullable MineShaftPiece generateAndAddPiece(""",
        ),
        (
            """		protected boolean isInInvalidLocation(LevelAccessor levelAccessor, BoundingBox boundingBox) {
""",
            """		protected boolean isInInvalidLocation(LevelAccessor levelAccessor, BoundingBox boundingBox) {
			boolean oracleResult = this.isInInvalidLocation0(levelAccessor, boundingBox);
			oracle.MineshaftHooks.invalid(this, levelAccessor, boundingBox, oracleResult);
			return oracleResult;
		}

		protected boolean isInInvalidLocation0(LevelAccessor levelAccessor, BoundingBox boundingBox) {
""",
        ),
    ],
    # ChunkGenerator.applyBiomeDecoration: bracket each structure start's placement in the chunk.
    "world/level/chunk/ChunkGenerator.java": [
        (
            """for (Structure structure : (List)map.getOrDefault(k, Collections.emptyList())) {""",
            """for (Structure structure : (List<Structure>)map.getOrDefault(k, Collections.emptyList())) {""",
        ),
        (
            """							worldgenRandom.setFeatureSeed(l, m, k);
""",
            """							worldgenRandom.setFeatureSeed(l, m, k);
							final int oracleIndex = m;
							final int oracleStep = k;
""",
        ),
        (
            """									.forEach(structureStart -> structureStart.placeInChunk(worldGenLevel, structureManager, this, worldgenRandom, getWritableArea(chunkAccess), chunkPos));
""",
            """									.forEach(structureStart -> {
										oracle.FeatureHooks.structureContext(oracleStep, oracleIndex);
										Object oracleMine = oracle.MineshaftHooks.begin(structureStart, worldGenLevel, chunkAccess, worldgenRandom, oracleIndex, oracleStep, chunkPos);
										structureStart.placeInChunk(worldGenLevel, structureManager, this, worldgenRandom, getWritableArea(chunkAccess), chunkPos);
										oracle.MineshaftHooks.end(oracleMine);
									});
""",
        ),
        (
            """		if (!SharedConstants.debugVoidTerrain(chunkPos)) {
""",
            """		if (!SharedConstants.debugVoidTerrain(chunkPos)) {
			oracle.FeatureHooks.decorateBegin(worldGenLevel, chunkAccess);
""",
        ),
        (
            """								placedFeature.placeWithBiomeCheck(worldGenLevel, this, worldgenRandom, blockPos);
""",
            """								oracle.FeatureHooks.featureBegin(worldGenLevel, chunkPos, k, p, placedFeature);
								boolean oraclePlaced = placedFeature.placeWithBiomeCheck(worldGenLevel, this, worldgenRandom, blockPos);
								oracle.FeatureHooks.featureEnd(worldGenLevel, oraclePlaced);
""",
        ),
        (
            """				worldGenLevel.setCurrentlyGenerating(null);
				if (SharedConstants.DEBUG_FEATURE_COUNT) {
""",
            """				worldGenLevel.setCurrentlyGenerating(null);
				oracle.FeatureHooks.decorateEnd(worldGenLevel, chunkAccess);
				if (SharedConstants.DEBUG_FEATURE_COUNT) {
""",
        ),
    ],
}


def main():
    jar, out = sys.argv[1], sys.argv[2]
    with zipfile.ZipFile(jar) as z:
        for rel, edits in PATCHES.items():
            src = z.read(PREFIX + rel).decode("utf-8")
            for old, new in edits:
                n = src.count(old)
                if n != 1:
                    sys.exit(f"{rel}: anchor matched {n} times:\n{old}")
                src = src.replace(old, new)
            path = os.path.join(out, PREFIX + rel)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w", encoding="utf-8") as f:
                f.write(src)
            print("patched", rel)


if __name__ == "__main__":
    main()
