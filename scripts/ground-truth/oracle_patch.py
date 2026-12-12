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
""",
        ),
    ],
    # NoiseBasedChunkGenerator.applyCarvers: report the pre-carver state and each carve call.
    "world/level/levelgen/NoiseBasedChunkGenerator.java": [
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
