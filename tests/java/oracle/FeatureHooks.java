package oracle;

import com.google.gson.Gson;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import java.io.PrintWriter;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.Supplier;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.server.level.WorldGenRegion;
import net.minecraft.tags.BlockTags;
import net.minecraft.tags.FluidTags;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.WorldGenLevel;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.placement.PlacedFeature;

/**
 * Records what chunk decoration does around the watched portal chunks. Observes only.
 *
 * <p>Two outputs, both opt-in:
 *
 * <ul>
 *   <li>{@code census}: every write that flips a watched stronghold cell between air and non-air
 *       before the stronghold of that chunk starts, with the placed feature (or structure) that made
 *       it and the chunk whose decoration ran it. Attached to the stronghold records.
 *   <li>{@code detail}: one JSON line per decoration of a watched chunk, holding the 3x3 region's
 *       blocks right before it (in a y window), the heightmaps, and every structure or feature call
 *       with the blocks it wrote.
 * </ul>
 *
 * <p>Options of {@code StrongholdDrawOracle} that switch these on: {@code --census} (with
 * {@code --air-cells} so no piece's cell list is capped), {@code --feature-out FILE} (detail),
 * {@code --feature-all} (every decorated chunk, not only the watched ones),
 * {@code --feature-structs} (records of every decorated chunk holding only its structure writes), {@code --feature-margin N}
 * (rows around the watched cells), {@code --feature-snap N} (chunks around the decorated one; above 1
 * the extra chunks are generated to the carvers status first, in {@code --order iso} runs),
 * {@code --feature-only A,B} and {@code --feature-keep N} (keep only decorations where one of the
 * named placed features acted, plus one in N others), {@code --dump-feature-index FILE} (the game's
 * per-step feature order, with the block states the ports write in {@code FILE.blocks.json}).
 */
public final class FeatureHooks {
    private FeatureHooks() {}

    private static final Gson GSON = new Gson();

    public static volatile boolean census;
    public static volatile boolean detail;
    /** Decoration records of all chunks that reach decoration, not only the watched ones. */
    public static volatile boolean detailAll;
    /** Where detail records go. */
    public static volatile PrintWriter out;
    /** Extra rows above and below the watched cells that region snapshots cover. */
    public static volatile int margin = 40;
    /** Chunks around the decorated one that a region snapshot covers (1 is the game's own region). */
    public static volatile int snapRadius = 1;
    /** Detail records hold only each chunk's structure writes: no region snapshot, no feature calls. */
    public static volatile boolean structOnly;
    /** When set, only decorations in which one of these placed features acted are written (plus a sample). */
    public static volatile java.util.Set<String> only;
    /** With {@code only}: also keep one in this many other decorations. */
    public static volatile int keepEvery;
    private static final AtomicLong OTHERS = new AtomicLong();

    private static final AtomicLong SEQ = new AtomicLong();
    private static final ConcurrentHashMap<Long, JsonArray> EVENTS = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<Long, Long> STARTED = new ConcurrentHashMap<>();
    private static final ConcurrentHashMap<Long, long[]> DECO = new ConcurrentHashMap<>();
    private static final ThreadLocal<Deco> DECORATING = new ThreadLocal<>();

    private static final ConcurrentHashMap<Long, ChunkAccess> PINNED = new ConcurrentHashMap<>();

    /** Keeps a chunk reachable for snapshots beyond the region the game hands the decoration. */
    public static void pin(ChunkAccess chunk) {
        PINNED.put(chunk.getPos().toLong(), chunk);
    }

    public static void reset() {
        PINNED.clear();
        EVENTS.clear();
        STARTED.clear();
        DECO.clear();
    }

    /** Extra block properties the feature ports read; the low 32 bits are MineshaftHooks.flags. */
    static long extra(BlockState s) {
        long f = 0;
        if (s.isSolid()) f |= 1L << 32;
        if (s.is(BlockTags.GEODE_INVALID_BLOCKS)) f |= 1L << 33;
        if (s.is(BlockTags.LAVA_POOL_STONE_CANNOT_REPLACE)) f |= 1L << 34;
        if (s.getFluidState().is(FluidTags.WATER)) f |= 1L << 35;
        if (s.getFluidState().isSource()) f |= 1L << 36;
        if (s.is(BlockTags.BASE_STONE_OVERWORLD)) f |= 1L << 37;
        if (s.is(BlockTags.STONE_ORE_REPLACEABLES)) f |= 1L << 38;
        if (s.is(BlockTags.DEEPSLATE_ORE_REPLACEABLES)) f |= 1L << 39;
        if (s.is(Blocks.CHEST)) f |= 1L << 40;
        if (s.is(Blocks.SPAWNER)) f |= 1L << 41;
        if (s.is(Blocks.WATER)) f |= 1L << 42;
        if (s.is(Blocks.BEDROCK)) f |= 1L << 43;
        if (s.getFluidState().is(FluidTags.LAVA)) f |= 1L << 44;
        if (s.getFluidState().is(FluidTags.LAVA) && s.getFluidState().isSource()) f |= 1L << 45;
        if (!s.getFluidState().isEmpty()) f |= 1L << 46;
        if (s.is(Blocks.AIR)) f |= 1L << 47;
        if (net.minecraft.world.level.block.BuddingAmethystBlock.canClusterGrowAtState(s)) f |= 1L << 48;
        if (s.is(Blocks.DRIPSTONE_BLOCK)) f |= 1L << 49;
        return f;
    }

    public static long flagsOf(BlockState s) {
        return flags(s);
    }

    static long flags(BlockState s) {
        return (MineshaftHooks.flags(s) & 0xFFFFFFFFL) | extra(s);
    }

    /** Block states seen by one decoration record, as a palette. */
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

    private static final class Call {
        String kind;
        String name;
        int step;
        int index;
        boolean placed;
        long seq;
        final JsonArray writes = new JsonArray();
    }

    private static final class Deco {
        ChunkPos cp;
        long begin;
        Palette palette = new Palette();
        JsonObject region;
        final List<Call> calls = new ArrayList<>();
        Call current;
    }

    private static String shortName(String generating) {
        int slash = generating.lastIndexOf(" / ");
        if (slash >= 0) {
            return generating.substring(slash + 3, generating.length() - 1);
        }
        return generating;
    }

    public static void strongholdBegin(ChunkPos cp) {
        STARTED.putIfAbsent(cp.toLong(), SEQ.incrementAndGet());
    }

    /** Called with the thread's current decoration at every WorldGenRegion.setBlock. */
    public static void regionSet(WorldGenRegion r, BlockPos pos, BlockState old, BlockState neu, Supplier<String> generating) {
        if (Hooks.level == null || r.getLevel() != Hooks.level || old == null) {
            return;
        }
        Deco d = DECORATING.get();
        long seq = SEQ.incrementAndGet();
        if (d != null) {
            Call c = d.current;
            if (c == null) {
                String who = generating == null ? "unknown" : shortName(generating.get());
                Call last = d.calls.isEmpty() ? null : d.calls.get(d.calls.size() - 1);
                if (last == null || !last.kind.equals("structure") || !last.name.equals(who)) {
                    Call sc = new Call();
                    sc.kind = "structure";
                    sc.name = who;
                    int[] ctx = STRUCTURE_STEP.get();
                    sc.step = ctx == null ? -1 : ctx[0];
                    sc.index = ctx == null ? -1 : ctx[1];
                    sc.seq = seq;
                    sc.placed = true;
                    d.calls.add(sc);
                }
                c = d.calls.get(d.calls.size() - 1);
            }
            if (pos.getY() >= r.getMinY() && pos.getY() <= r.getMaxY()) {
                c.writes.add(pos.getX());
                c.writes.add(pos.getY());
                c.writes.add(pos.getZ());
                c.writes.add(d.palette.id(neu));
                c.writes.add(d.palette.id(old));
            }
        }
        if (!census) {
            return;
        }
        if (old.isAir() == neu.isAir()) {
            return;
        }
        long chunk = ChunkPos.asLong(pos.getX() >> 4, pos.getZ() >> 4);
        Hooks.Watch w = Hooks.WATCH.get(chunk);
        if (w == null || STARTED.containsKey(chunk)) {
            return;
        }
        int idx = w.index(pos.getX(), pos.getY(), pos.getZ());
        if (idx < 0 || !w.inW.get(idx)) {
            return;
        }
        JsonArray e = new JsonArray();
        e.add(pos.getX());
        e.add(pos.getY());
        e.add(pos.getZ());
        e.add(old.isAir() ? 1 : 0);
        e.add(neu.isAir() ? 1 : 0);
        e.add(generating == null ? "unknown" : shortName(generating.get()));
        e.add(FEATURE_STEP.get() == null ? -1 : FEATURE_STEP.get()[0]);
        e.add(FEATURE_STEP.get() == null ? -1 : FEATURE_STEP.get()[1]);
        e.add(r.getCenter().x);
        e.add(r.getCenter().z);
        e.add(seq);
        e.add(String.valueOf(BuiltInRegistries.BLOCK.getKey(old.getBlock())));
        e.add(String.valueOf(BuiltInRegistries.BLOCK.getKey(neu.getBlock())));
        EVENTS.computeIfAbsent(chunk, k -> new JsonArray()).add(e);
    }

    private static final ThreadLocal<int[]> FEATURE_STEP = new ThreadLocal<>();
    private static final ThreadLocal<int[]> STRUCTURE_STEP = new ThreadLocal<>();

    /** The decoration step and in-step index of the structure about to place. */
    public static void structureContext(int step, int index) {
        STRUCTURE_STEP.set(new int[] {step, index});
    }

    /** The census of one watched chunk, as recorded before its stronghold started. */
    public static JsonArray censusOf(ChunkPos cp) {
        JsonArray a = EVENTS.get(cp.toLong());
        return a == null ? new JsonArray() : a;
    }

    public static JsonObject decorationOf(ChunkPos cp) {
        long[] d = DECO.get(cp.toLong());
        JsonObject o = new JsonObject();
        if (d != null) {
            o.addProperty("begin", d[0]);
            o.addProperty("end", d[1]);
        }
        Long s = STARTED.get(cp.toLong());
        if (s != null) {
            o.addProperty("stronghold", s);
        }
        return o;
    }

    public static void decorateBegin(WorldGenLevel g, ChunkAccess chunk) {
        if (Hooks.level == null || g.getLevel() != Hooks.level) {
            return;
        }
        ChunkPos cp = chunk.getPos();
        long seq = SEQ.incrementAndGet();
        DECO.put(cp.toLong(), new long[] {seq, -1});
        Hooks.Watch w = Hooks.WATCH.get(cp.toLong());
        if (!detail || out == null || (w == null && !detailAll && !structOnly)) {
            return;
        }
        Deco d = new Deco();
        d.cp = cp;
        d.begin = seq;
        if (structOnly) {
            DECORATING.set(d);
            return;
        }
        int lo = w == null ? -64 : Math.max(-64, w.minY - margin);
        int hi = w == null ? 319 : Math.min(319, w.maxY + margin);
        JsonObject region = new JsonObject();
        region.addProperty("y_lo", lo);
        region.addProperty("y_hi", hi);
        JsonArray chunks = new JsonArray();
        JsonArray heights = new JsonArray();
        Heightmap.Types[] types = {
            Heightmap.Types.WORLD_SURFACE_WG, Heightmap.Types.OCEAN_FLOOR_WG, Heightmap.Types.MOTION_BLOCKING,
            Heightmap.Types.MOTION_BLOCKING_NO_LEAVES, Heightmap.Types.WORLD_SURFACE, Heightmap.Types.OCEAN_FLOOR
        };
        BlockPos.MutableBlockPos pos = new BlockPos.MutableBlockPos();
        for (int dx = -snapRadius; dx <= snapRadius; dx++) {
            for (int dz = -snapRadius; dz <= snapRadius; dz++) {
                ChunkAccess ca = Math.abs(dx) <= 1 && Math.abs(dz) <= 1
                    ? g.getChunk(cp.x + dx, cp.z + dz)
                    : PINNED.get(ChunkPos.asLong(cp.x + dx, cp.z + dz));
                if (ca == null) {
                    throw new IllegalStateException("snapshot chunk not loaded: " + (cp.x + dx) + "," + (cp.z + dz));
                }
                JsonObject cj = new JsonObject();
                cj.addProperty("cx", cp.x + dx);
                cj.addProperty("cz", cp.z + dz);
                int h = hi - lo + 1;
                int[] cells = new int[256 * h];
                int n = 0;
                for (int z = 0; z < 16; z++) {
                    for (int x = 0; x < 16; x++) {
                        for (int y = lo; y <= hi; y++) {
                            cells[n++] = d.palette.id(ca.getBlockState(pos.set((ca.getPos().x << 4) + x, y, (ca.getPos().z << 4) + z)));
                        }
                    }
                }
                JsonArray rle = new JsonArray();
                int i = 0;
                while (i < cells.length) {
                    int colEnd = (i / h + 1) * h;
                    int j = i;
                    while (j < colEnd && cells[j] == cells[i]) {
                        j++;
                    }
                    rle.add(cells[i]);
                    rle.add(j - i);
                    i = j;
                }
                cj.add("rle", rle);
                JsonArray hm = new JsonArray();
                for (Heightmap.Types t : types) {
                    for (int z = 0; z < 16; z++) {
                        for (int x = 0; x < 16; x++) {
                            hm.add(ca.getHeight(t, x, z) + 1);
                        }
                    }
                }
                cj.add("heights", hm);
                chunks.add(cj);
            }
        }
        region.add("chunks", chunks);
        d.region = region;
        DECORATING.set(d);
    }

    public static void featureBegin(WorldGenLevel g, ChunkPos cp, int step, int index, PlacedFeature pf) {
        if (Hooks.level == null || g.getLevel() != Hooks.level) {
            return;
        }
        FEATURE_STEP.set(new int[] {step, index});
        Deco d = DECORATING.get();
        if (d == null) {
            return;
        }
        Call c = new Call();
        c.kind = "feature";
        c.step = step;
        c.index = index;
        c.seq = SEQ.incrementAndGet();
        c.name = g.registryAccess().lookupOrThrow(Registries.PLACED_FEATURE).getResourceKey(pf).map(k -> k.identifier().toString()).orElse("?");
        d.current = c;
        d.calls.add(c);
    }

    public static void featureEnd(WorldGenLevel g, boolean placed) {
        FEATURE_STEP.remove();
        Deco d = DECORATING.get();
        if (d == null || d.current == null) {
            return;
        }
        d.current.placed = placed;
        d.current = null;
    }

    public static void decorateEnd(WorldGenLevel g, ChunkAccess chunk) {
        if (Hooks.level == null || g.getLevel() != Hooks.level) {
            return;
        }
        long seq = SEQ.incrementAndGet();
        long[] d0 = DECO.get(chunk.getPos().toLong());
        if (d0 != null) {
            d0[1] = seq;
        }
        Deco d = DECORATING.get();
        if (d == null) {
            return;
        }
        DECORATING.remove();
        JsonObject o = new JsonObject();
        o.addProperty("kind", d.region == null ? "structs" : "deco");
        o.addProperty("seed", Hooks.levelSeed);
        o.addProperty("cx", d.cp.x);
        o.addProperty("cz", d.cp.z);
        o.addProperty("begin", d.begin);
        o.addProperty("end", seq);
        if (d.region != null) {
            o.add("region", d.region);
        }
        JsonArray calls = new JsonArray();
        for (Call c : d.calls) {
            if (c.writes.size() == 0 && !c.placed) {
                continue;
            }
            if (structOnly && !c.kind.equals("structure")) {
                continue;
            }
            JsonObject cj = new JsonObject();
            cj.addProperty("kind", c.kind);
            cj.addProperty("name", c.name);
            cj.addProperty("step", c.step);
            cj.addProperty("index", c.index);
            cj.addProperty("placed", c.placed);
            cj.add("writes", c.writes);
            calls.add(cj);
        }
        o.add("calls", calls);
        if (only != null) {
            boolean interesting = false;
            for (Call c : d.calls) {
                if (c.kind.equals("feature") && only.contains(c.name) && (c.placed || c.writes.size() > 0)) {
                    interesting = true;
                }
            }
            if (!interesting && (keepEvery <= 0 || OTHERS.incrementAndGet() % keepEvery != 0)) {
                return;
            }
        }
        o.add("palette", d.palette.json());
        PrintWriter w = out;
        if (w != null) {
            synchronized (w) {
                w.println(GSON.toJson(o));
                w.flush();
            }
        }
    }
}
