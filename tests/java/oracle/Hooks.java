package oracle;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.BitSet;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.Supplier;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.WorldGenRegion;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.WorldGenLevel;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.EndPortalFrameBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.CarvingMask;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.levelgen.Beardifier;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.Xoroshiro128PlusPlus;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.carver.ConfiguredWorldCarver;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.levelgen.structure.StructurePiece;
import net.minecraft.world.level.levelgen.structure.StructureStart;
import net.minecraft.world.level.levelgen.structure.pools.JigsawJunction;
import net.minecraft.world.level.levelgen.structure.structures.StrongholdPieces;
import net.minecraft.world.level.levelgen.structure.structures.StrongholdStructure;
import net.minecraft.util.RandomSource;

/**
 * Instrumentation called from patched game classes (see scripts/ground-truth/oracle_patch.py).
 * Observes only; nothing here feeds back into world generation.
 */
public final class Hooks {
    private Hooks() {}

    /** Draw counts above this are treated as "state never reached" (a bug, reported as -1). */
    private static final int STEP_CAP = 2_000_000;
    /** Cells listed per piece in the stronghold records. */
    public static volatile int maxCells = 200;

    /** The one level being observed; writes and decorations elsewhere are ignored. */
    public static volatile ServerLevel level;
    public static volatile long levelSeed;

    /** When set, every watched chunk records which carve call claimed each watched cell. */
    public static volatile boolean carveDetail;

    /** When set (with carveDetail), each watched chunk also records its whole carving mask. */
    public static volatile boolean fullMasks;

    /** When set, every watched chunk records its blocks right after the noise stage and its beardifier. */
    public static volatile boolean noiseDetail;
    private static final ConcurrentHashMap<Long, JsonObject> BEARD = new ConcurrentHashMap<>();

    public static final ConcurrentHashMap<Long, Watch> WATCH = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<String, List<JsonObject>> OCC = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<Long, AtomicInteger> SERIAL = new ConcurrentHashMap<>();
    private static final ThreadLocal<Ctx> CTX = new ThreadLocal<>();

    private static final Field F_RS;
    private static final Field F_RNG;
    private static final Field F_LO;
    private static final Field F_HI;

    static {
        try {
            F_RS = WorldgenRandom.class.getDeclaredField("randomSource");
            F_RNG = XoroshiroRandomSource.class.getDeclaredField("randomNumberGenerator");
            F_LO = Xoroshiro128PlusPlus.class.getDeclaredField("seedLo");
            F_HI = Xoroshiro128PlusPlus.class.getDeclaredField("seedHi");
            for (Field f : new Field[] {F_RS, F_RNG, F_LO, F_HI}) {
                f.setAccessible(true);
            }
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    public static void reset(ServerLevel lvl, long seed) {
        BEARD.clear();
        WATCH.clear();
        OCC.clear();
        SERIAL.clear();
        levelSeed = seed;
        level = lvl;
    }

    public static void clear() {
        level = null;
        BEARD.clear();
        WATCH.clear();
        OCC.clear();
        SERIAL.clear();
    }

    public static List<JsonObject> occurrences(long startChunk, long chunk) {
        List<JsonObject> l = OCC.get(startChunk + "/" + chunk);
        return l == null ? List.of() : l;
    }

    /** Xoroshiro state of the decoration random: {seedLo, seedHi}. */
    private static long[] state(WorldgenRandom r) {
        try {
            Object src = F_RS.get(r);
            if (!(src instanceof XoroshiroRandomSource)) {
                return null;
            }
            Object gen = F_RNG.get(src);
            return new long[] {F_LO.getLong(gen), F_HI.getLong(gen)};
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    /** Draws needed to step the generator from state {@code a} to state {@code b}, or -1. */
    private static int steps(long[] a, long[] b) {
        long lo = a[0];
        long hi = a[1];
        for (int n = 0; n <= STEP_CAP; n++) {
            if (lo == b[0] && hi == b[1]) {
                return n;
            }
            long m = hi;
            long nextLo = Long.rotateLeft(lo, 49) ^ (m ^ lo) ^ ((m ^ lo) << 21);
            long nextHi = Long.rotateLeft(m ^ lo, 28);
            lo = nextLo;
            hi = nextHi;
        }
        return -1;
    }

    /** Cells of the stronghold pieces inside one chunk, with the latest action that made each one air. */
    public static final class Watch {
        public final long chunk;
        public final int cx;
        public final int cz;
        final int minY;
        final int maxY;
        final BitSet inW = new BitSet();
        final short[] cause;
        final List<String> names = new ArrayList<>(List.of("none"));
        final Map<String, Integer> nameIdx = new HashMap<>();
        final int[] top = new int[256];
        public volatile boolean carveSeen;
        // Carve detail (only with carveDetail): block ids before the carvers, the claiming carve call
        // (index + 1 into claimers, 0 = unclaimed) and the block id right after that call.
        public volatile long[] fullMask;
        volatile short[] noisePost;
        short[] pre;
        short[] post;
        int[] claim;
        final List<String> blockNames = new ArrayList<>();
        final Map<String, Integer> blockIdx = new HashMap<>();
        final List<Object[]> claimers = new ArrayList<>();

        Watch(ChunkPos cp, List<BoundingBox> boxes, int worldMinY, int worldMaxY) {
            this.chunk = cp.toLong();
            this.cx = cp.x;
            this.cz = cp.z;
            int lo = Integer.MAX_VALUE;
            int hi = Integer.MIN_VALUE;
            for (BoundingBox b : boxes) {
                lo = Math.min(lo, Math.max(b.minY(), worldMinY));
                hi = Math.max(hi, Math.min(b.maxY(), worldMaxY));
            }
            this.minY = lo;
            this.maxY = hi;
            this.cause = new short[Math.max(0, (hi - lo + 1)) << 8];
            for (BoundingBox b : boxes) {
                int x0 = Math.max(b.minX(), cp.getMinBlockX());
                int x1 = Math.min(b.maxX(), cp.getMaxBlockX());
                int z0 = Math.max(b.minZ(), cp.getMinBlockZ());
                int z1 = Math.min(b.maxZ(), cp.getMaxBlockZ());
                int y0 = Math.max(b.minY(), lo);
                int y1 = Math.min(b.maxY(), hi);
                for (int y = y0; y <= y1; y++) {
                    for (int z = z0; z <= z1; z++) {
                        for (int x = x0; x <= x1; x++) {
                            inW.set(index(x, y, z));
                        }
                    }
                }
            }
        }

        int index(int x, int y, int z) {
            if (y < minY || y > maxY) {
                return -1;
            }
            return ((y - minY) << 8) | ((z & 15) << 4) | (x & 15);
        }

        synchronized void set(int idx, String name) {
            Integer i = nameIdx.get(name);
            if (i == null) {
                i = names.size();
                names.add(name);
                nameIdx.put(name, i);
            }
            cause[idx] = i.shortValue();
        }

        synchronized String causeAt(int x, int y, int z) {
            int idx = index(x, y, z);
            if (idx < 0 || !inW.get(idx)) {
                return "unwatched";
            }
            return cause[idx] == 0 ? "unknown" : names.get(cause[idx]);
        }

        int topSolid(int x, int z) {
            return top[((z & 15) << 4) | (x & 15)];
        }

        synchronized short blockId(String name) {
            Integer i = blockIdx.get(name);
            if (i == null) {
                i = blockNames.size();
                blockNames.add(name);
                blockIdx.put(name, i);
            }
            return i.shortValue();
        }

        /** The carve results as JSON: a flat list of watched cells claimed by a carve call. */
        public JsonObject carveJson() {
            JsonObject o = new JsonObject();
            JsonArray names = new JsonArray();
            blockNames.forEach(names::add);
            o.add("blocks", names);
            JsonArray cl = new JsonArray();
            for (Object[] c : claimers) {
                JsonArray a = new JsonArray();
                a.add((String) c[0]);
                a.add((Integer) c[1]);
                a.add((Integer) c[2]);
                cl.add(a);
            }
            o.add("claimers", cl);
            JsonObject preCounts = new JsonObject();
            JsonArray cells = new JsonArray();
            JsonArray odd = new JsonArray();
            int[] counts = new int[blockNames.size()];
            short stone = blockIdx.getOrDefault("minecraft:stone", (int) -1).shortValue();
            short deepslate = blockIdx.getOrDefault("minecraft:deepslate", (int) -1).shortValue();
            forEachCell((idx, x, y, z) -> {
                counts[pre[idx]]++;
                if (pre[idx] != stone && pre[idx] != deepslate) {
                    odd.add(x);
                    odd.add(y);
                    odd.add(z);
                    odd.add((int) pre[idx]);
                }
                if (claim[idx] != 0) {
                    cells.add(x);
                    cells.add(y);
                    cells.add(z);
                    cells.add(claim[idx] - 1);
                    cells.add((int) pre[idx]);
                    cells.add((int) post[idx]);
                }
            });
            for (int i = 0; i < counts.length; i++) {
                if (counts[i] > 0) {
                    preCounts.addProperty(blockNames.get(i), counts[i]);
                }
            }
            o.add("pre_counts", preCounts);
            o.add("cells", cells);
            o.add("odd_pre", odd);
            if (fullMask != null) {
                JsonArray words = new JsonArray();
                for (long word : fullMask) {
                    words.add(word);
                }
                o.add("full_mask", words);
            }
            return o;
        }

        /** The blocks right after the noise stage: every watched cell that is not plain stone. */
        public JsonObject noiseJson() {
            JsonObject o = new JsonObject();
            short[] post = noisePost;
            JsonArray cells = new JsonArray();
            if (post != null) {
                short stone = blockId("minecraft:stone");
                forEachCell((idx, x, y, z) -> {
                    if (post[idx] != stone) {
                        cells.add(x);
                        cells.add(y);
                        cells.add(z);
                        cells.add((int) post[idx]);
                    }
                });
            }
            JsonArray names = new JsonArray();
            synchronized (this) {
                blockNames.forEach(names::add);
            }
            o.add("blocks", names);
            o.add("cells", cells);
            JsonObject beard = BEARD.get(chunk);
            o.add("beard", beard == null ? new JsonObject() : beard);
            return o;
        }

        /** Calls {@code f(idx, x, y, z)} for each watched cell. */
        void forEachCell(CellVisitor f) {
            int bx = cx << 4;
            int bz = cz << 4;
            for (int i = inW.nextSetBit(0); i >= 0; i = inW.nextSetBit(i + 1)) {
                f.visit(i, bx + (i & 15), minY + (i >> 8), bz + ((i >> 4) & 15));
            }
        }
    }

    interface CellVisitor {
        void visit(int idx, int x, int y, int z);
    }

    public static void watch(ChunkPos cp, List<BoundingBox> boxes, int worldMinY, int worldMaxY) {
        WATCH.put(cp.toLong(), new Watch(cp, boxes, worldMinY, worldMaxY));
    }

    public static Watch watchOf(ChunkPos cp) {
        return WATCH.get(cp.toLong());
    }

    private static final class Ctx {
        WorldgenRandom rnd;
        long[] entry;
        int count0;
        ChunkPos chunk;
        ChunkPos start;
        Watch watch;
        StructurePiece piece;
        int idx;
        String pieceId;
        long[] pieceBegin;
        int pieceBeginCount;
        JsonObject pj;
        boolean frameSeen;
        final JsonObject occ = new JsonObject();
        final JsonArray pieces = new JsonArray();
        final JsonArray frames = new JsonArray();
    }

    private static boolean observing(WorldGenLevel g) {
        return level != null && g.getLevel() == level;
    }

    public static Object structureBegin(StructureStart s, WorldGenLevel g, RandomSource rs, ChunkPos cp) {
        if (!observing(g) || !(s.getStructure() instanceof StrongholdStructure) || !(rs instanceof WorldgenRandom wr)) {
            return null;
        }
        long[] st = state(wr);
        if (st == null) {
            return null;
        }
        FeatureHooks.strongholdBegin(cp);
        Ctx c = new Ctx();
        c.rnd = wr;
        c.entry = st;
        c.count0 = wr.getCount();
        c.chunk = cp;
        c.start = s.getChunkPos();
        c.watch = WATCH.get(cp.toLong());

        WorldgenRandom fresh = new WorldgenRandom(new XoroshiroRandomSource(0L));
        long d = fresh.setDecorationSeed(levelSeed, cp.getMinBlockX(), cp.getMinBlockZ());
        fresh.setFeatureSeed(d, 19, 4);
        c.occ.addProperty("entry_ok", Arrays.equals(state(fresh), st));
        c.occ.addProperty("serial", SERIAL.computeIfAbsent(cp.toLong(), k -> new AtomicInteger()).getAndIncrement());
        CTX.set(c);
        return c;
    }

    public static void pieceBegin(Object o, StructurePiece p, int idx, WorldGenLevel g, BoundingBox box) {
        if (!(o instanceof Ctx c)) {
            return;
        }
        BoundingBox bb = p.getBoundingBox();
        c.piece = p;
        c.idx = idx;
        c.frameSeen = false;
        c.pieceId = String.valueOf(BuiltInRegistries.STRUCTURE_PIECE.getKey(p.getType()));
        c.pieceBegin = state(c.rnd);
        c.pieceBeginCount = c.rnd.getCount();

        JsonObject pj = new JsonObject();
        pj.addProperty("idx", idx);
        pj.addProperty("id", c.pieceId);
        JsonArray bbj = new JsonArray();
        for (int v : new int[] {bb.minX(), bb.minY(), bb.minZ(), bb.maxX(), bb.maxY(), bb.maxZ()}) {
            bbj.add(v);
        }
        pj.add("bb", bbj);
        pj.addProperty("portal", p instanceof StrongholdPieces.PortalRoom);

        // The skipAir outer box is each piece's first generateBox, so its drawn blocks are the
        // bounding box surface cells inside the chunk box that are not air right now.
        int x0 = Math.max(bb.minX(), box.minX());
        int x1 = Math.min(bb.maxX(), box.maxX());
        int y0 = Math.max(bb.minY(), box.minY());
        int y1 = Math.min(bb.maxY(), box.maxY());
        int z0 = Math.max(bb.minZ(), box.minZ());
        int z1 = Math.min(bb.maxZ(), box.maxZ());
        int edgeCells = 0;
        int airEdge = 0;
        JsonObject byCause = new JsonObject();
        JsonArray cells = new JsonArray();
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        for (int y = y0; y <= y1; y++) {
            for (int z = z0; z <= z1; z++) {
                for (int x = x0; x <= x1; x++) {
                    boolean edge = x == bb.minX() || x == bb.maxX() || y == bb.minY() || y == bb.maxY()
                            || z == bb.minZ() || z == bb.maxZ();
                    if (!edge) {
                        continue;
                    }
                    edgeCells++;
                    if (!g.getBlockState(pos.set(x, y, z)).isAir()) {
                        continue;
                    }
                    airEdge++;
                    String cause = c.watch == null ? "unwatched" : c.watch.causeAt(x, y, z);
                    byCause.addProperty(cause, byCause.has(cause) ? byCause.get(cause).getAsInt() + 1 : 1);
                    if (cells.size() < maxCells) {
                        JsonObject cell = new JsonObject();
                        cell.addProperty("x", x);
                        cell.addProperty("y", y);
                        cell.addProperty("z", z);
                        cell.addProperty("dy", y - bb.minY());
                        if (c.watch != null && c.watch.carveSeen) {
                            cell.addProperty("ds", y - c.watch.topSolid(x, z));
                        }
                        cell.addProperty("cause", cause);
                        cells.add(cell);
                    }
                }
            }
        }
        pj.addProperty("edge_cells", edgeCells);
        pj.addProperty("air_edge", airEdge);
        pj.add("air_by_cause", byCause);
        pj.add("air_cells", cells);
        c.pj = pj;
    }

    public static void pieceEnd(Object o, StructurePiece p, int idx) {
        if (!(o instanceof Ctx c) || c.piece != p) {
            return;
        }
        long[] end = state(c.rnd);
        c.pj.addProperty("draws", steps(c.pieceBegin, end));
        c.pj.addProperty("draws_count", c.rnd.getCount() - c.pieceBeginCount);
        c.pj.addProperty("begin", steps(c.entry, c.pieceBegin));
        c.pieces.add(c.pj);
        c.piece = null;
        c.pj = null;
    }

    public static void structureEnd(Object o) {
        if (!(o instanceof Ctx c)) {
            return;
        }
        CTX.remove();
        c.occ.addProperty("cx", c.chunk.x);
        c.occ.addProperty("cz", c.chunk.z);
        c.occ.addProperty("sx", c.start.x);
        c.occ.addProperty("sz", c.start.z);
        c.occ.addProperty("watch_carve_seen", c.watch != null && c.watch.carveSeen);
        c.occ.add("pieces", c.pieces);
        c.occ.add("frames", c.frames);
        OCC.computeIfAbsent(c.start.toLong() + "/" + c.chunk.toLong(), k -> new ArrayList<>()).add(c.occ);
    }

    /** Called for every placeBlock; only the portal room's frames matter. */
    public static void placeBlock(StructurePiece p, BlockState st, BlockPos pos) {
        if (!st.is(Blocks.END_PORTAL_FRAME)) {
            return;
        }
        Ctx c = CTX.get();
        if (c == null || c.piece != p) {
            return;
        }
        if (!c.frameSeen) {
            // All 12 eye rolls precede the first frame placement.
            c.frameSeen = true;
            long[] now = state(c.rnd);
            int fromEntry = steps(c.entry, now);
            int fromPiece = steps(c.pieceBegin, now);
            c.pj.addProperty("eye_start", fromEntry < 0 ? -1 : fromEntry - 12);
            c.pj.addProperty("eye_from_piece", fromPiece < 0 ? -1 : fromPiece - 12);
            c.pj.addProperty("eye_start_count", c.rnd.getCount() - c.count0 - 12);
        }
        JsonArray f = new JsonArray();
        f.add(pos.getX());
        f.add(pos.getY());
        f.add(pos.getZ());
        f.add(st.getValue(EndPortalFrameBlock.HAS_EYE));
        c.frames.add(f);
    }

    /** Called for every WorldGenRegion.setBlock; records writes that turn a watched cell into air. */
    public static void regionSet(WorldGenRegion r, BlockPos pos, BlockState old, BlockState neu, Supplier<String> generating) {
        if (!neu.isAir() || old == null || old.isAir() || level == null || r.getLevel() != level) {
            return;
        }
        Watch w = WATCH.get(ChunkPos.asLong(pos.getX() >> 4, pos.getZ() >> 4));
        if (w == null) {
            return;
        }
        int idx = w.index(pos.getX(), pos.getY(), pos.getZ());
        if (idx < 0 || !w.inW.get(idx)) {
            return;
        }
        Ctx c = CTX.get();
        String who;
        if (c != null && c.piece != null) {
            who = "stronghold_self:" + c.pieceId;
        } else {
            who = generating == null ? "unknown_writer" : generating.get();
        }
        boolean cross = r.getCenter().toLong() != w.chunk;
        w.set(idx, "feature:" + who + (cross ? "@neighbor" : ""));
    }

    public static void carveBegin(ChunkAccess chunk) {
        Watch w = WATCH.get(chunk.getPos().toLong());
        if (w == null) {
            return;
        }
        for (int i = 0; i < 256; i++) {
            w.top[i] = chunk.getHeight(Heightmap.Types.WORLD_SURFACE_WG, i & 15, i >> 4);
        }
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        w.forEachCell((idx, x, y, z) -> {
            if (chunk.getBlockState(pos.set(x, y, z)).isAir()) {
                w.set(idx, y > w.topSolid(x, z) ? "noise:above_surface" : "noise:underground");
            }
        });
        w.carveSeen = true;
        if (carveDetail) {
            w.pre = new short[w.cause.length];
            w.post = new short[w.cause.length];
            w.claim = new int[w.cause.length];
            w.forEachCell((idx, x, y, z) -> w.pre[idx] = w.blockId(blockName(chunk.getBlockState(pos.set(x, y, z)))));
        }
    }

    private static String blockName(BlockState st) {
        return String.valueOf(BuiltInRegistries.BLOCK.getKey(st.getBlock()));
    }

    /** Called at the end of the noise fill: snapshots the watched cells before the surface stage. */
    public static void noised(ChunkAccess chunk) {
        if (!noiseDetail) {
            return;
        }
        Watch w = WATCH.get(chunk.getPos().toLong());
        if (w == null) {
            return;
        }
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        short[] post = new short[w.cause.length];
        w.forEachCell((idx, x, y, z) -> post[idx] = w.blockId(blockName(chunk.getBlockState(pos.set(x, y, z)))));
        w.noisePost = post;
    }

    /** Called with the pieces and junctions the chunk's beardifier was built from. */
    public static void beardifier(ChunkPos cp, List<Beardifier.Rigid> rigids, List<JigsawJunction> junctions) {
        if (!noiseDetail || !WATCH.containsKey(cp.toLong())) {
            return;
        }
        JsonObject o = new JsonObject();
        JsonArray pieces = new JsonArray();
        for (Beardifier.Rigid r : rigids) {
            BoundingBox b = r.box();
            JsonArray a = new JsonArray();
            a.add(r.terrainAdjustment().name());
            for (int v : new int[] {b.minX(), b.minY(), b.minZ(), b.maxX(), b.maxY(), b.maxZ(), r.groundLevelDelta()}) {
                a.add(v);
            }
            pieces.add(a);
        }
        JsonArray js = new JsonArray();
        for (JigsawJunction j : junctions) {
            JsonArray a = new JsonArray();
            a.add(j.getSourceX());
            a.add(j.getSourceGroundY());
            a.add(j.getSourceZ());
            js.add(a);
        }
        o.add("pieces", pieces);
        o.add("junctions", js);
        BEARD.put(cp.toLong(), o);
    }

    /** Records the finished carving mask of a watched chunk (the chunk must be a ProtoChunk). */
    public static void captureMask(ChunkAccess chunk) {
        Watch w = WATCH.get(chunk.getPos().toLong());
        if (w != null && fullMasks && chunk instanceof ProtoChunk pc) {
            w.fullMask = pc.getOrCreateCarvingMask().toArray();
        }
    }

    public static void carved(ChunkAccess chunk, Holder<ConfiguredWorldCarver<?>> carver, ChunkPos source) {
        Watch w = WATCH.get(chunk.getPos().toLong());
        if (w == null) {
            return;
        }
        String name = carver.unwrapKey().map(k -> k.identifier().toString()).orElse("unnamed_carver");
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        if (carveDetail && w.claim != null && chunk instanceof ProtoChunk pc) {
            CarvingMask mask = pc.getOrCreateCarvingMask();
            int[] claimer = {-1};
            w.forEachCell((idx, x, y, z) -> {
                if (w.claim[idx] == 0 && mask.get(x, y, z)) {
                    if (claimer[0] < 0) {
                        claimer[0] = w.claimers.size();
                        w.claimers.add(new Object[] {name, source.x, source.z});
                    }
                    w.claim[idx] = claimer[0] + 1;
                    w.post[idx] = w.blockId(blockName(chunk.getBlockState(pos.set(x, y, z))));
                }
            });
        }
        w.forEachCell((idx, x, y, z) -> {
            if (w.cause[idx] == 0 && chunk.getBlockState(pos.set(x, y, z)).isAir()) {
                w.set(idx, "carver:" + name);
            }
        });
    }

    public static Level levelOf(WorldGenLevel g) {
        return g.getLevel();
    }
}
