package oracle;

import com.google.gson.Gson;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import java.io.PrintWriter;
import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.tags.BlockTags;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.WorldGenLevel;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.FallingBlock;
import net.minecraft.world.level.block.SupportType;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.Xoroshiro128PlusPlus;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.levelgen.structure.PoolElementStructurePiece;
import net.minecraft.world.level.levelgen.structure.StructurePiece;
import net.minecraft.world.level.levelgen.structure.StructureStart;
import net.minecraft.world.level.levelgen.structure.pools.JigsawJunction;
import net.minecraft.world.level.levelgen.structure.structures.JigsawStructure;
import net.minecraft.world.level.levelgen.structure.structures.MineshaftStructure;

/**
 * Records, for each mineshaft start that decorates a chunk, the chunk's blocks in a window around
 * the start's pieces just before and after the placement. Observes only.
 *
 * <p>Output is one JSON object per line: {@code "kind":"start"} (once per start: every piece) and
 * {@code "kind":"place"} (once per start and chunk: palette, run-length coded pre-state, the
 * OCEAN_FLOOR_WG heightmap before and after, and every changed cell).
 */
public final class MineshaftHooks {
    private MineshaftHooks() {}

    private static final Gson GSON = new Gson();

    /** Where events go; unset means nothing is recorded. */
    public static volatile PrintWriter out;

    /** Record placements in the stronghold watch chunks (the portal chunks). */
    public static volatile boolean portalMode;

    /** Record every mineshaft placement in every chunk. */
    public static volatile boolean survey;

    /**
     * Record jigsaw structures (trial chambers placements, ancient city starts) and each generated
     * chunk's beardifier input instead of mineshafts.
     */
    public static volatile boolean jigsaw;

    private static final ConcurrentHashMap<String, Boolean> STARTS_SEEN = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<Long, AtomicInteger> ORDER = new ConcurrentHashMap<>();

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

    private static final Palette CARVED_PALETTE = new Palette();
    private static final java.util.concurrent.ConcurrentHashMap<String, int[]> CARVED = new java.util.concurrent.ConcurrentHashMap<>();
    private static final int CARVED_CAP = 8000;

    private static String carvedKey(ChunkPos cp) {
        return Hooks.levelSeed + "/" + cp.toLong();
    }

    /** Remembers a chunk right after its carvers as runs of (palette id, length) packed per column. */
    public static void carversDone(net.minecraft.server.level.ServerLevel level, ChunkAccess chunk) {
        if (out == null || Hooks.level != level || (!survey && !portalMode)) {
            return;
        }
        if (CARVED.size() > CARVED_CAP) {
            var it = CARVED.keySet().iterator();
            for (int i = 0; i < CARVED_CAP / 4 && it.hasNext(); i++) {
                it.next();
                it.remove();
            }
        }
        int lo = chunk.getMinY() + 1;
        int hi = chunk.getMaxY();
        int h = hi - lo + 1;
        int[] cells = new int[256 * h];
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        int bx = chunk.getPos().getMinBlockX();
        int bz = chunk.getPos().getMinBlockZ();
        int i = 0;
        synchronized (CARVED_PALETTE) {
            for (int z = 0; z < 16; z++) {
                for (int x = 0; x < 16; x++) {
                    for (int y = lo; y <= hi; y++) {
                        cells[i++] = CARVED_PALETTE.id(chunk.getBlockState(pos.set(bx + x, y, bz + z)));
                    }
                }
            }
        }
        int[] runs = new int[cells.length];
        int n = 0;
        i = 0;
        while (i < cells.length) {
            int colEnd = (i / h + 1) * h;
            int j = i;
            while (j < colEnd && cells[j] == cells[i]) {
                j++;
            }
            runs[n++] = (cells[i] << 16) | (j - i);
            i = j;
        }
        CARVED.put(carvedKey(chunk.getPos()), java.util.Arrays.copyOf(runs, n));
    }

    public static void reset() {
        CARVED.clear();
        BEARD.clear();
        STARTS_SEEN.clear();
        ORDER.clear();
    }

    private static long[] state(WorldgenRandom r) {
        try {
            Object src = F_RS.get(r);
            Object gen = F_RNG.get(src);
            return new long[] {F_LO.getLong(gen), F_HI.getLong(gen)};
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    /** Bit layout shared with src/structures/mineshaft.rs. */
    static int flags(BlockState s) {
        int f = 0;
        if (s.isAir()) f |= 1;
        if (s.liquid()) f |= 2;
        if (s.is(Blocks.LAVA)) f |= 4;
        if (s.getBlock() instanceof FallingBlock) f |= 8;
        if (s.isSolidRender()) f |= 16;
        if (s.blocksMotion()) f |= 32;
        Direction[] dirs = {Direction.UP, Direction.DOWN, Direction.NORTH, Direction.SOUTH, Direction.EAST, Direction.WEST};
        for (int i = 0; i < dirs.length; i++) {
            if (s.isFaceSturdy(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, dirs[i])) {
                f |= 64 << i;
            }
        }
        if (!s.is(BlockTags.UNSTABLE_BOTTOM_CENTER) && s.isFaceSturdy(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, Direction.DOWN, SupportType.CENTER)) {
            f |= 1 << 12;
        }
        if (s.is(Blocks.GLOW_LICHEN) || s.is(Blocks.SEAGRASS) || s.is(Blocks.TALL_SEAGRASS)) f |= 1 << 13;
        if (s.is(Blocks.OAK_PLANKS)) f |= 1 << 14;
        if (s.is(Blocks.OAK_LOG)) f |= 1 << 15;
        if (s.is(Blocks.OAK_FENCE)) f |= 1 << 16;
        if (s.is(Blocks.DARK_OAK_PLANKS)) f |= 1 << 17;
        if (s.is(Blocks.DARK_OAK_LOG)) f |= 1 << 18;
        if (s.is(Blocks.DARK_OAK_FENCE)) f |= 1 << 19;
        if (s.is(Blocks.IRON_CHAIN)) f |= 1 << 20;
        if (s.is(BlockTags.FEATURES_CANNOT_REPLACE)) f |= 1 << 21;
        return f;
    }

    private static final class Palette {
        final List<BlockState> states = new ArrayList<>();
        final Map<BlockState, Integer> index = new HashMap<>();

        int id(BlockState s) {
            Integer i = index.get(s);
            if (i == null) {
                i = states.size();
                states.add(s);
                index.put(s, i);
            }
            return i;
        }

        JsonArray json() {
            JsonArray a = new JsonArray();
            for (BlockState s : states) {
                JsonObject o = new JsonObject();
                o.addProperty("n", String.valueOf(BuiltInRegistries.BLOCK.getKey(s.getBlock())));
                o.addProperty("s", s.toString());
                o.addProperty("f", flags(s));
                a.add(o);
            }
            return a;
        }
    }

    private static final class Ctx {
        ChunkAccess chunk;
        ChunkPos cp;
        StructureStart start;
        int lo;
        int hi;
        int[] before;
        int[] hmBefore;
        Palette palette = new Palette();
        long[] rng;
        WorldgenRandom random;
        JsonArray spidersPlaced;
        JsonArray checked = new JsonArray();
        int index;
        int step;
        int order;
    }

    private static int[] snapshot(ChunkAccess chunk, int lo, int hi, Palette pal) {
        int h = hi - lo + 1;
        int[] out = new int[256 * h];
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        int bx = chunk.getPos().getMinBlockX();
        int bz = chunk.getPos().getMinBlockZ();
        int i = 0;
        for (int z = 0; z < 16; z++) {
            for (int x = 0; x < 16; x++) {
                for (int y = lo; y <= hi; y++) {
                    out[i++] = pal.id(chunk.getBlockState(pos.set(bx + x, y, bz + z)));
                }
            }
        }
        return out;
    }

    private static int[] heights(ChunkAccess chunk) {
        int[] h = new int[256];
        for (int z = 0; z < 16; z++) {
            for (int x = 0; x < 16; x++) {
                h[z * 16 + x] = chunk.getHeight(Heightmap.Types.OCEAN_FLOOR_WG, x, z) + 1;
            }
        }
        return h;
    }

    public static Object begin(StructureStart s, WorldGenLevel g, ChunkAccess chunk, WorldgenRandom rnd, int index, int step, ChunkPos cp) {
        PrintWriter w = out;
        if (w == null) {
            return null;
        }
        if (Hooks.level == null || g.getLevel() != Hooks.level) {
            return null;
        }
        if (jigsaw) {
            if (!(s.getStructure() instanceof JigsawStructure)) {
                return null;
            }
            // Ancient cities decorate after the strongholds; only their layout is recorded.
            emitStart(w, s, g);
            if (!"minecraft:trial_chambers".equals(structureName(s))) {
                return null;
            }
        } else if (!(s.getStructure() instanceof MineshaftStructure)) {
            return null;
        }
        if (!survey && !jigsaw && !(portalMode && Hooks.WATCH.containsKey(cp.toLong()))) {
            return null;
        }
        int lo = Integer.MAX_VALUE;
        int hi = Integer.MIN_VALUE;
        for (StructurePiece p : s.getPieces()) {
            BoundingBox bb = p.getBoundingBox();
            if (bb.intersects(cp.getMinBlockX(), cp.getMinBlockZ(), cp.getMaxBlockX(), cp.getMaxBlockZ())) {
                lo = Math.min(lo, bb.minY());
                hi = Math.max(hi, bb.maxY());
            }
        }
        if (lo > hi) {
            return null;
        }
        Ctx c = new Ctx();
        c.chunk = chunk;
        c.cp = cp;
        c.start = s;
        c.lo = chunk.getMinY() + 1;
        c.hi = chunk.getMaxY();
        c.index = index;
        c.step = step;
        c.rng = state(rnd);
        c.random = rnd;
        c.order = ORDER.computeIfAbsent(cp.toLong(), k -> new AtomicInteger()).getAndIncrement();
        c.before = snapshot(chunk, c.lo, c.hi, c.palette);
        c.hmBefore = heights(chunk);
        JsonArray placedSpiders = new JsonArray();
        int pieceIndex = 0;
        for (StructurePiece p : s.getPieces()) {
            if (Boolean.TRUE.equals(field(p, "hasPlacedSpider"))) {
                placedSpiders.add(pieceIndex);
            }
            pieceIndex++;
        }
        c.spidersPlaced = placedSpiders;
        CURRENT.set(c);
        if (!jigsaw) {
            emitStart(w, s, g);
        }
        return c;
    }

    private static final ThreadLocal<Ctx> CURRENT = new ThreadLocal<>();

    /** Called by the patched MineShaftPiece.isInInvalidLocation with the verdict it reached. */
    public static void invalid(StructurePiece piece, net.minecraft.world.level.LevelAccessor la, BoundingBox box, boolean result) {
        Ctx c = CURRENT.get();
        if (c == null) {
            return;
        }
        BoundingBox b = piece.getBoundingBox();
        int i = Math.max(b.minX() - 1, box.minX());
        int j = Math.max(b.minY() - 1, box.minY());
        int k = Math.max(b.minZ() - 1, box.minZ());
        int l = Math.min(b.maxX() + 1, box.maxX());
        int m = Math.min(b.maxY() + 1, box.maxY());
        int n = Math.min(b.maxZ() + 1, box.maxZ());
        BlockPos center = new BlockPos((i + l) / 2, (j + m) / 2, (k + n) / 2);
        JsonArray e = new JsonArray();
        e.add(c.start.getPieces().indexOf(piece));
        e.add(result ? 1 : 0);
        e.add(String.valueOf(la.getBiome(center).unwrapKey().map(key -> key.identifier().toString()).orElse("?")));
        e.add(String.valueOf(la.getBiomeManager().getNoiseBiomeAtPosition(center).unwrapKey().map(key -> key.identifier().toString()).orElse("?")));
        e.add(center.getX());
        e.add(center.getY());
        e.add(center.getZ());
        c.checked.add(e);
    }

    private static Object field(Object o, String name) {
        try {
            Field f = o.getClass().getDeclaredField(name);
            f.setAccessible(true);
            return f.get(o);
        } catch (ReflectiveOperationException e) {
            return null;
        }
    }

    private static void emitStart(PrintWriter w, StructureStart s, WorldGenLevel g) {
        String key = Hooks.levelSeed + "/" + s.getChunkPos().toLong() + "/" + s.getStructure();
        if (STARTS_SEEN.putIfAbsent(key, true) != null) {
            return;
        }
        JsonObject o = new JsonObject();
        o.addProperty("kind", "start");
        o.addProperty("seed", Hooks.levelSeed);
        o.addProperty("sx", s.getChunkPos().x);
        o.addProperty("sz", s.getChunkPos().z);
        o.addProperty("structure", String.valueOf(g.registryAccess().lookupOrThrow(net.minecraft.core.registries.Registries.STRUCTURE).getKey(s.getStructure())));
        JsonArray pieces = new JsonArray();
        for (StructurePiece p : s.getPieces()) {
            BoundingBox bb = p.getBoundingBox();
            JsonObject j = new JsonObject();
            j.addProperty("id", String.valueOf(BuiltInRegistries.STRUCTURE_PIECE.getKey(p.getType())));
            JsonArray b = new JsonArray();
            for (int v : new int[] {bb.minX(), bb.minY(), bb.minZ(), bb.maxX(), bb.maxY(), bb.maxZ()}) {
                b.add(v);
            }
            j.add("bb", b);
            j.addProperty("o", p.getOrientation() == null ? "none" : p.getOrientation().getName());
            j.addProperty("gd", p.getGenDepth());
            for (String f : new String[] {"hasRails", "spiderCorridor", "numSections", "isTwoFloored"}) {
                Object v = field(p, f);
                if (v instanceof Boolean bv) {
                    j.addProperty(f, bv);
                } else if (v instanceof Integer iv) {
                    j.addProperty(f, iv);
                }
            }
            if (p instanceof PoolElementStructurePiece pe) {
                JsonArray at = new JsonArray();
                at.add(pe.getPosition().getX());
                at.add(pe.getPosition().getY());
                at.add(pe.getPosition().getZ());
                j.add("pos", at);
                j.addProperty("rot", pe.getRotation().getSerializedName());
                j.addProperty("gld", pe.getGroundLevelDelta());
                j.addProperty("element", String.valueOf(pe.getElement()));
                j.addProperty("projection", pe.getElement().getProjection().getName());
                JsonArray js = new JsonArray();
                for (JigsawJunction jj : pe.getJunctions()) {
                    JsonArray a = new JsonArray();
                    a.add(jj.getSourceX());
                    a.add(jj.getSourceGroundY());
                    a.add(jj.getSourceZ());
                    a.add(jj.getDeltaY());
                    a.add(jj.getDestProjection().getName());
                    js.add(a);
                }
                j.add("junctions", js);
            }
            Object ent = field(p, "childEntranceBoxes");
            if (ent instanceof List<?> l) {
                JsonArray ea = new JsonArray();
                for (Object e : l) {
                    BoundingBox eb = (BoundingBox) e;
                    for (int v : new int[] {eb.minX(), eb.minY(), eb.minZ(), eb.maxX(), eb.maxY(), eb.maxZ()}) {
                        ea.add(v);
                    }
                }
                j.add("entrances", ea);
            }
            pieces.add(j);
        }
        o.add("pieces", pieces);
        if (s.getStructure() instanceof JigsawStructure js) {
            o.addProperty("adaptation", js.terrainAdaptation().name());
        }
        if (s.getStructure() instanceof MineshaftStructure) {
            BlockPos center = s.getBoundingBox().getCenter();
            net.minecraft.server.level.ServerLevel lvl = (net.minecraft.server.level.ServerLevel) Hooks.level;
            o.addProperty(
                    "surface_height",
                    lvl.getChunkSource().getGenerator().getBaseHeight(
                            center.getX(), center.getZ(), Heightmap.Types.WORLD_SURFACE_WG, lvl, lvl.getChunkSource().randomState()));
        }
        synchronized (w) {
            w.println(GSON.toJson(o));
            w.flush();
        }
    }

    public static void end(Object o) {
        if (!(o instanceof Ctx c)) {
            return;
        }
        PrintWriter w = out;
        if (w == null) {
            return;
        }
        int[] after = snapshot(c.chunk, c.lo, c.hi, c.palette);
        int h = c.hi - c.lo + 1;
        JsonArray carvedDiff = null;
        int[] carved = c.order == 0 ? CARVED.get(carvedKey(c.cp)) : null;
        if (carved != null) {
            carvedDiff = new JsonArray();
            int k = 0;
            for (int run : carved) {
                BlockState state;
                synchronized (CARVED_PALETTE) {
                    state = CARVED_PALETTE.states.get(run >>> 16);
                }
                for (int e = 0; e < (run & 0xFFFF); e++, k++) {
                    if (c.palette.states.get(c.before[k]) != state) {
                        int col = k / h;
                        carvedDiff.add(c.cp.getMinBlockX() + (col & 15));
                        carvedDiff.add(c.lo + k % h);
                        carvedDiff.add(c.cp.getMinBlockZ() + (col >> 4));
                        carvedDiff.add(c.palette.id(state));
                    }
                }
            }
        }
        int bx = c.cp.getMinBlockX();
        int bz = c.cp.getMinBlockZ();

        JsonArray rle = new JsonArray();
        int i = 0;
        while (i < c.before.length) {
            int j = i;
            // Runs never cross a column so decoding stays aligned.
            int colEnd = (i / h + 1) * h;
            while (j < colEnd && c.before[j] == c.before[i]) {
                j++;
            }
            rle.add(c.before[i]);
            rle.add(j - i);
            i = j;
        }
        JsonArray diff = new JsonArray();
        for (int k = 0; k < after.length; k++) {
            if (after[k] != c.before[k]) {
                int col = k / h;
                diff.add(bx + (col & 15));
                diff.add(c.lo + k % h);
                diff.add(bz + (col >> 4));
                diff.add(after[k]);
            }
        }
        JsonObject res = new JsonObject();
        res.addProperty("kind", "place");
        res.addProperty("seed", Hooks.levelSeed);
        res.addProperty("cx", c.cp.x);
        res.addProperty("cz", c.cp.z);
        res.addProperty("sx", c.start.getChunkPos().x);
        res.addProperty("sz", c.start.getChunkPos().z);
        res.addProperty("index", c.index);
        res.addProperty("step", c.step);
        res.addProperty("order", c.order);
        JsonArray rngj = new JsonArray();
        rngj.add(c.rng[0]);
        rngj.add(c.rng[1]);
        res.add("rng", rngj);
        long[] endState = state(c.random);
        JsonArray rngEnd = new JsonArray();
        rngEnd.add(endState[0]);
        rngEnd.add(endState[1]);
        res.add("rng_end", rngEnd);
        res.add("spiders_placed", c.spidersPlaced);
        res.add("checked", c.checked);
        CURRENT.remove();
        res.addProperty("y_lo", c.lo);
        res.addProperty("y_hi", c.hi);
        if (carvedDiff != null) {
            res.add("carved_diff", carvedDiff);
        }
        res.add("palette", c.palette.json());
        res.add("pre", rle);
        res.add("diff", diff);
        res.add("hm_pre", GSON.toJsonTree(c.hmBefore));
        res.add("hm_post", GSON.toJsonTree(heights(c.chunk)));

        Hooks.Watch watch = Hooks.WATCH.get(c.cp.toLong());
        if (watch != null) {
            JsonArray changed = new JsonArray();
            int[] n = {0};
            watch.forEachCell((idx, x, y, z) -> {
                n[0]++;
                if (y < c.lo || y > c.hi) {
                    return;
                }
                int k = (((z & 15) << 4) | (x & 15)) * h + (y - c.lo);
                if (after[k] != c.before[k]) {
                    changed.add(x);
                    changed.add(y);
                    changed.add(z);
                    changed.add(c.before[k]);
                    changed.add(after[k]);
                }
            });
            res.add("watched_changed", changed);
            res.addProperty("watched_cells", n[0]);
        }
        synchronized (w) {
            w.println(GSON.toJson(res));
            w.flush();
        }
    }

    /** One survey candidate chunk and whether each mineshaft structure got a valid start there. */
    public static void candidate(long seed, ChunkPos cp, boolean normal, boolean mesa) {
        PrintWriter w = out;
        if (w == null) {
            return;
        }
        JsonObject o = new JsonObject();
        o.addProperty("kind", "candidate");
        o.addProperty("seed", seed);
        o.addProperty("cx", cp.x);
        o.addProperty("cz", cp.z);
        o.addProperty("normal", normal);
        o.addProperty("mesa", mesa);
        synchronized (w) {
            w.println(GSON.toJson(o));
            w.flush();
        }
    }

    private static String structureName(StructureStart s) {
        net.minecraft.server.level.ServerLevel lvl = (net.minecraft.server.level.ServerLevel) Hooks.level;
        return String.valueOf(lvl.registryAccess().lookupOrThrow(net.minecraft.core.registries.Registries.STRUCTURE).getKey(s.getStructure()));
    }

    /** One jigsaw survey candidate chunk and whether the structure got a valid start there. */
    public static void jigsawCandidate(long seed, String structure, ChunkPos cp, boolean valid) {
        PrintWriter w = out;
        if (w == null) {
            return;
        }
        JsonObject o = new JsonObject();
        o.addProperty("kind", "jigsaw_candidate");
        o.addProperty("seed", seed);
        o.addProperty("structure", structure);
        o.addProperty("cx", cp.x);
        o.addProperty("cz", cp.z);
        o.addProperty("valid", valid);
        synchronized (w) {
            w.println(GSON.toJson(o));
            w.flush();
        }
    }

    private static final ThreadLocal<List<String>> BEARD_RIGID_OWNERS = ThreadLocal.withInitial(ArrayList::new);
    private static final ThreadLocal<List<String>> BEARD_JUNCTION_OWNERS = ThreadLocal.withInitial(ArrayList::new);
    private static final ConcurrentHashMap<Long, JsonObject> BEARD = new ConcurrentHashMap<>();

    /** Called by the patched Beardifier.forStructuresInChunk before it collects pieces. */
    public static void beardBegin() {
        BEARD_RIGID_OWNERS.get().clear();
        BEARD_JUNCTION_OWNERS.get().clear();
    }

    /** Called after each rigid piece (kind 0) or junction (kind 1) is added, with its structure. */
    public static void beardOwner(StructureStart s, int kind) {
        if (!jigsaw || Hooks.level == null) {
            return;
        }
        (kind == 0 ? BEARD_RIGID_OWNERS : BEARD_JUNCTION_OWNERS).get().add(structureName(s));
    }

    /** Called with the finished lists; remembers the chunk's beardifier input by structure. */
    public static void beardDone(ChunkPos cp, List<net.minecraft.world.level.levelgen.Beardifier.Rigid> rigids, List<JigsawJunction> junctions) {
        if (!jigsaw || out == null) {
            return;
        }
        List<String> rigidOwners = BEARD_RIGID_OWNERS.get();
        List<String> junctionOwners = BEARD_JUNCTION_OWNERS.get();
        JsonObject o = new JsonObject();
        JsonArray pieces = new JsonArray();
        for (int i = 0; i < rigids.size(); i++) {
            var r = rigids.get(i);
            BoundingBox b = r.box();
            JsonArray a = new JsonArray();
            a.add(r.terrainAdjustment().name());
            for (int v : new int[] {b.minX(), b.minY(), b.minZ(), b.maxX(), b.maxY(), b.maxZ(), r.groundLevelDelta()}) {
                a.add(v);
            }
            a.add(i < rigidOwners.size() ? rigidOwners.get(i) : "?");
            pieces.add(a);
        }
        JsonArray js = new JsonArray();
        for (int i = 0; i < junctions.size(); i++) {
            JigsawJunction j = junctions.get(i);
            JsonArray a = new JsonArray();
            a.add(j.getSourceX());
            a.add(j.getSourceGroundY());
            a.add(j.getSourceZ());
            a.add(i < junctionOwners.size() ? junctionOwners.get(i) : "?");
            js.add(a);
        }
        o.add("pieces", pieces);
        o.add("junctions", js);
        BEARD.put(cp.toLong(), o);
    }

    /** Called when a chunk's noise stage is done: emits what its beardifier was built from. */
    public static void noised(ChunkAccess chunk) {
        PrintWriter w = out;
        if (!jigsaw || w == null || Hooks.level == null) {
            return;
        }
        ChunkPos cp = chunk.getPos();
        JsonObject beard = BEARD.remove(cp.toLong());
        JsonObject o = new JsonObject();
        o.addProperty("kind", "beard");
        o.addProperty("seed", Hooks.levelSeed);
        o.addProperty("cx", cp.x);
        o.addProperty("cz", cp.z);
        o.add("pieces", beard == null ? new JsonArray() : beard.get("pieces"));
        o.add("junctions", beard == null ? new JsonArray() : beard.get("junctions"));
        synchronized (w) {
            w.println(GSON.toJson(o));
            w.flush();
        }
    }
}
