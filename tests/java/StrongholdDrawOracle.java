import com.google.gson.Gson;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.mojang.authlib.yggdrasil.YggdrasilAuthenticationService;
import com.mojang.serialization.Lifecycle;
import java.io.File;
import java.io.IOException;
import java.io.PrintWriter;
import java.net.Proxy;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Random;
import java.util.TreeSet;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.locks.LockSupport;
import java.util.stream.Stream;
import net.minecraft.SharedConstants;
import net.minecraft.commands.Commands;
import net.minecraft.core.Registry;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.Services;
import net.minecraft.server.WorldLoader;
import net.minecraft.server.WorldStem;
import net.minecraft.server.dedicated.DedicatedServer;
import net.minecraft.server.dedicated.DedicatedServerProperties;
import net.minecraft.server.dedicated.DedicatedServerSettings;
import net.minecraft.server.level.ServerChunkCache;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.RandomSource;
import net.minecraft.util.Util;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.RandomSequences;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.CustomSpawner;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.block.EndPortalFrameBlock;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGeneratorStructureState;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.dimension.LevelStem;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.levelgen.structure.BuiltinStructures;
import net.minecraft.world.level.levelgen.structure.Structure;
import net.minecraft.world.level.levelgen.structure.StructurePiece;
import net.minecraft.world.level.levelgen.structure.StructureSet;
import net.minecraft.world.level.levelgen.structure.StructureStart;
import net.minecraft.world.level.levelgen.structure.placement.ConcentricRingsStructurePlacement;
import net.minecraft.world.level.levelgen.structure.structures.StrongholdPieces;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.level.storage.PrimaryLevelData;
import net.minecraft.world.level.storage.ServerLevelData;
import oracle.FeatureHooks;
import oracle.Hooks;
import oracle.MineshaftHooks;

/**
 * Drives the game's own world generation in one JVM and reports, per stronghold portal chunk, the
 * exact number of decoration-stream draws consumed before the portal room's eye rolls.
 *
 * <p>Run through scripts/ground-truth/run_oracle.sh, which builds the instrumented game classes.
 *
 * <p>With {@code --carve-detail} each portal chunk also records which carve call claimed every
 * watched cell and the block before and after it (add {@code --carve-only} to stop at the carvers
 * status, {@code --full-masks} to keep the whole chunk's carving mask). {@code --noise-detail}
 * records the watched cells right after the noise stage, plus the structure pieces the chunk's
 * beardifier used.
 */
public class StrongholdDrawOracle {
    private static final Gson GSON = new Gson();

    /** Drive the portal chunks only to the carvers status (no features, no neighbors). */
    private static boolean carveOnly;

    /** A level whose seed is chosen per instance instead of by the server's world data. */
    static final class SeededLevel extends ServerLevel {
        static volatile long pending;
        private final long seed;
        private boolean ready;

        SeededLevel(
                MinecraftServer server,
                Executor executor,
                LevelStorageSource.LevelStorageAccess access,
                ServerLevelData data,
                ResourceKey<Level> key,
                LevelStem stem,
                long zoomSeed,
                List<CustomSpawner> spawners,
                RandomSequences sequences,
                long seed) {
            super(server, executor, access, data, key, stem, false, zoomSeed, spawners, false, sequences);
            this.seed = seed;
            this.ready = true;
        }

        @Override
        public long getSeed() {
            return ready ? seed : pending;
        }
    }

    private enum Order { ISO, NBR }

    private final DedicatedServer server;
    private final LevelStorageSource storageSource;
    private final Path universe;
    private final Order order;
    private final int radius;
    private final int timeoutSeconds;

    private StrongholdDrawOracle(DedicatedServer server, LevelStorageSource lss, Path universe, Order order, int radius, int timeoutSeconds) {
        this.server = server;
        this.storageSource = lss;
        this.universe = universe;
        this.order = order;
        this.radius = radius;
        this.timeoutSeconds = timeoutSeconds;
    }

    private record Selection(int index, boolean shifted) {}

    /** Picks which strongholds of a world to measure, given the game's real and the ring positions. */
    private interface Selector {
        List<Selection> pick(long seed, List<ChunkPos> real, List<ChunkPos> ring);
    }

    public static void main(String[] args) {
        try {
            run(args);
            System.exit(0);
        } catch (Throwable t) {
            t.printStackTrace();
            System.exit(1);
        }
    }

    private static void run(String[] args) throws Exception {
        String out = "oracle.jsonl";
        String truthDir = null;
        String candidates = null;
        String seedsFile = null;
        int sample = 0;
        long sampleSeed = 1;
        int unshifted = 12;
        int shifted = 2;
        Order order = Order.NBR;
        int radius = 1;
        double minutes = 1e6;
        int timeout = 600;
        String mineshaftOut = null;
        boolean mineshaftDetail = false;
        int surveyStarts = 0;
        int jigsawStarts = 0;
        boolean carveDetail = false;
        boolean fullMasks = false;
        boolean noiseDetail = false;
        String featureOut = null;
        String featureIndexOut = null;
        for (int i = 0; i < args.length; i++) {
            switch (args[i]) {
                case "--out" -> out = args[++i];
                case "--truth" -> truthDir = args[++i];
                case "--candidates" -> candidates = args[++i];
                case "--seeds-file" -> seedsFile = args[++i];
                case "--sample" -> sample = Integer.parseInt(args[++i]);
                case "--sample-seed" -> sampleSeed = Long.parseLong(args[++i]);
                case "--unshifted" -> unshifted = Integer.parseInt(args[++i]);
                case "--shifted" -> shifted = Integer.parseInt(args[++i]);
                case "--order" -> order = Order.valueOf(args[++i].toUpperCase());
                case "--radius" -> radius = Integer.parseInt(args[++i]);
                case "--minutes" -> minutes = Double.parseDouble(args[++i]);
                case "--timeout" -> timeout = Integer.parseInt(args[++i]);
                case "--carve-detail" -> carveDetail = true;
                case "--carve-only" -> carveOnly = true;
                case "--full-masks" -> fullMasks = true;
                case "--noise-detail" -> noiseDetail = true;
                case "--census" -> FeatureHooks.census = true;
                case "--air-cells" -> Hooks.maxCells = Integer.MAX_VALUE;
                case "--feature-out" -> featureOut = args[++i];
                case "--dump-feature-index" -> featureIndexOut = args[++i];
                case "--feature-all" -> FeatureHooks.detailAll = true;
                case "--feature-structs" -> FeatureHooks.structOnly = true;
                case "--feature-snap" -> FeatureHooks.snapRadius = Integer.parseInt(args[++i]);
                case "--feature-only" -> FeatureHooks.only = new java.util.HashSet<>(java.util.Arrays.asList(args[++i].split(",")));
                case "--feature-keep" -> FeatureHooks.keepEvery = Integer.parseInt(args[++i]);
                case "--feature-margin" -> FeatureHooks.margin = Integer.parseInt(args[++i]);
                case "--mineshaft-out" -> mineshaftOut = args[++i];
                case "--mineshaft-detail" -> mineshaftDetail = true;
                case "--mineshaft-survey" -> surveyStarts = Integer.parseInt(args[++i]);
                case "--survey-radius" -> surveyRadius = Integer.parseInt(args[++i]);
                case "--survey-mesa" -> surveyMesaOnly = true;
                case "--jigsaw-survey" -> jigsawStarts = Integer.parseInt(args[++i]);
                case "--jigsaw-structure" -> jigsawStructure = args[++i];
                case "--jigsaw-near" -> jigsawNear = Integer.parseInt(args[++i]);
                default -> throw new IllegalArgumentException("unknown option " + args[i]);
            }
        }

        Hooks.carveDetail = carveDetail;
        Hooks.fullMasks = fullMasks;
        Hooks.noiseDetail = noiseDetail;
        if (featureOut != null) {
            FeatureHooks.detail = true;
            FeatureHooks.out = new PrintWriter(Files.newBufferedWriter(Paths.get(featureOut)));
        }
        Path run = Paths.get("").toAbsolutePath();
        StrongholdDrawOracle oracle = boot(run, order, radius, timeout);
        long deadline = System.nanoTime() + (long) (minutes * 60e9);
        if (featureIndexOut != null) {
            dumpFeatureIndex(oracle.server, featureIndexOut);
            oracle.server.halt(true);
            return;
        }
        if (mineshaftOut != null) {
            MineshaftHooks.out = new PrintWriter(Files.newBufferedWriter(Paths.get(mineshaftOut)));
            MineshaftHooks.portalMode = mineshaftDetail;
            MineshaftHooks.survey = surveyStarts > 0;
        }
        if (jigsawStarts > 0) {
            MineshaftHooks.jigsaw = true;
            MineshaftHooks.survey = true;
            surveyWantedStarts = jigsawStarts;
            Random sr = new Random(sampleSeed);
            for (int i = 0; i < Math.max(sample, 1) && System.nanoTime() < deadline; i++) {
                long seed = sr.nextLong();
                oracle.runWorld(seed, null);
                System.err.println("jigsaw survey world " + (i + 1) + " seed " + seed);
            }
            MineshaftHooks.out.close();
            oracle.server.halt(true);
            return;
        }
        if (surveyStarts > 0) {
            surveyWantedStarts = surveyStarts;
            Random sr = new Random(sampleSeed);
            for (int i = 0; i < Math.max(sample, 1) && System.nanoTime() < deadline; i++) {
                long seed = sr.nextLong();
                oracle.runWorld(seed, null);
                System.err.println("survey world " + (i + 1) + " seed " + seed);
            }
            MineshaftHooks.out.close();
            oracle.server.halt(true);
            return;
        }
        int worlds = 0;
        int targets = 0;
        try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(Paths.get(out)))) {
            if (truthDir != null) {
                List<Path> files;
                try (Stream<Path> s = Files.list(Paths.get(truthDir))) {
                    files = s.filter(p -> p.toString().endsWith(".json")).sorted().toList();
                }
                for (Path f : files) {
                    JsonObject doc = JsonParser.parseString(Files.readString(f)).getAsJsonObject();
                    long seed = doc.get("seed").getAsLong();
                    List<int[]> starts = new ArrayList<>();
                    for (JsonElement e : doc.getAsJsonArray("strongholds")) {
                        JsonArray c = e.getAsJsonObject().getAsJsonArray("start_chunk");
                        starts.add(new int[] {c.get(0).getAsInt(), c.get(1).getAsInt()});
                    }
                    List<JsonObject> res = oracle.runWorld(seed, (s, real, ring) -> {
                        List<Selection> sel = new ArrayList<>();
                        for (int[] st : starts) {
                            for (int i = 0; i < real.size(); i++) {
                                if (real.get(i).x == st[0] && real.get(i).z == st[1]) {
                                    sel.add(new Selection(i, !real.get(i).equals(ring.get(i))));
                                }
                            }
                        }
                        return sel;
                    });
                    emit(w, res);
                    worlds++;
                    targets += res.size();
                }
            } else if (candidates != null) {
                for (String c : candidates.split(",")) {
                    String[] p = c.split(":");
                    long seed = Long.parseLong(p[0]);
                    int idx = Integer.parseInt(p[1]);
                    List<JsonObject> res = oracle.runWorld(seed, (s, real, ring) -> List.of(new Selection(idx, !real.get(idx).equals(ring.get(idx)))));
                    emit(w, res);
                    worlds++;
                    targets += res.size();
                }
            } else {
                List<Long> seeds = new ArrayList<>();
                if (seedsFile != null) {
                    for (String l : Files.readAllLines(Paths.get(seedsFile))) {
                        if (!l.isBlank()) {
                            seeds.add(Long.parseLong(l.trim()));
                        }
                    }
                } else {
                    Random r = new Random(sampleSeed);
                    for (int i = 0; i < sample; i++) {
                        seeds.add(r.nextLong());
                    }
                }
                int nUnshifted = unshifted;
                int nShifted = shifted;
                for (long seed : seeds) {
                    if (System.nanoTime() > deadline) {
                        System.err.println("time limit reached after " + worlds + " worlds");
                        break;
                    }
                    List<JsonObject> res = oracle.runWorld(seed, (s, real, ring) -> {
                        Random rnd = new Random(s ^ 0x5DEECE66DL);
                        List<Integer> un = new ArrayList<>();
                        List<Integer> sh = new ArrayList<>();
                        for (int i = 0; i < real.size(); i++) {
                            (real.get(i).equals(ring.get(i)) ? un : sh).add(i);
                        }
                        java.util.Collections.shuffle(un, rnd);
                        java.util.Collections.shuffle(sh, rnd);
                        List<Selection> sel = new ArrayList<>();
                        un.stream().limit(nUnshifted).forEach(i -> sel.add(new Selection(i, false)));
                        sh.stream().limit(nShifted).forEach(i -> sel.add(new Selection(i, true)));
                        return sel;
                    });
                    emit(w, res);
                    worlds++;
                    targets += res.size();
                    System.err.println("world " + worlds + " seed " + seed + ": " + res.size() + " strongholds, total " + targets);
                }
            }
        }
        System.err.println("done: " + worlds + " worlds, " + targets + " strongholds");
        oracle.server.halt(true);
    }

    /** Writes the game's per-step placed feature order (the index that seeds each feature's random). */
    private static void dumpFeatureIndex(DedicatedServer server, String file) throws Exception {
        var gen = server.overworld().getChunkSource().getGenerator();
        var field = net.minecraft.world.level.chunk.ChunkGenerator.class.getDeclaredField("featuresPerStep");
        field.setAccessible(true);
        @SuppressWarnings("unchecked")
        var supplier = (java.util.function.Supplier<List<net.minecraft.world.level.biome.FeatureSorter.StepFeatureData>>) field.get(gen);
        var registry = server.registryAccess().lookupOrThrow(Registries.PLACED_FEATURE);
        JsonArray steps = new JsonArray();
        for (var step : supplier.get()) {
            JsonArray names = new JsonArray();
            for (var f : step.features()) {
                names.add(registry.getResourceKey(f).map(k -> k.identifier().toString()).orElse("?"));
            }
            steps.add(names);
        }
        Files.writeString(Paths.get(file), GSON.toJson(steps));

        // Every state of the blocks the feature ports write, with the flags the ports read.
        JsonArray states = new JsonArray();
        for (String name : new String[] {
            "air", "cave_air", "void_air", "stone", "deepslate", "cobblestone", "mossy_cobblestone", "chest", "spawner",
            "lava", "water", "calcite", "smooth_basalt", "budding_amethyst", "amethyst_block", "small_amethyst_bud",
            "medium_amethyst_bud", "large_amethyst_bud", "amethyst_cluster", "bedrock"
        }) {
            var block = BuiltInRegistries.BLOCK.getValue(net.minecraft.resources.Identifier.withDefaultNamespace(name));
            for (var state : block.getStateDefinition().getPossibleStates()) {
                JsonArray e = new JsonArray();
                e.add(state.toString());
                e.add(FeatureHooks.flagsOf(state));
                states.add(e);
            }
        }
        Files.writeString(Paths.get(file + ".blocks.json"), GSON.toJson(states));
    }

    private static void emit(PrintWriter w, List<JsonObject> res) {
        for (JsonObject o : res) {
            w.println(GSON.toJson(o));
        }
        w.flush();
    }

    private static StrongholdDrawOracle boot(Path run, Order order, int radius, int timeout) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        Bootstrap.validate();
        Util.startTimerHackThread();
        DedicatedServerSettings settings = new DedicatedServerSettings(Paths.get("server.properties"));
        settings.forceSave();
        File universe = run.toFile();
        Services services = Services.create(new YggdrasilAuthenticationService(Proxy.NO_PROXY), universe);
        LevelStorageSource lss = LevelStorageSource.createDefault(universe.toPath());
        LevelStorageSource.LevelStorageAccess access = lss.validateAndCreateAccess("base");
        PackRepository packs = ServerPacksSource.createPackRepository(access);
        DedicatedServerProperties props = settings.getProperties();
        WorldLoader.PackConfig pc = new WorldLoader.PackConfig(
                packs, new WorldDataConfiguration(props.initialDataPackConfiguration, FeatureFlags.DEFAULT_FLAGS), false, true);
        WorldLoader.InitConfig ic = new WorldLoader.InitConfig(pc, Commands.CommandSelection.DEDICATED, props.functionPermissions);
        WorldStem stem = Util.blockUntilDone(ex -> WorldLoader.load(ic, ctx -> {
            Registry<LevelStem> reg = ctx.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM);
            LevelSettings ls = new LevelSettings(props.levelName, props.gameMode.get(), props.hardcore, props.difficulty.get(), false,
                    new GameRules(ctx.dataConfiguration().enabledFeatures()), ctx.dataConfiguration());
            var complete = props.createDimensions(ctx.datapackWorldgen()).bake(reg);
            Lifecycle lc = complete.lifecycle().add(ctx.datapackWorldgen().allRegistriesLifecycle());
            return new WorldLoader.DataLoadOutput<>(
                    new PrimaryLevelData(ls, props.worldOptions, complete.specialWorldProperty(), lc), complete.dimensionsRegistryAccess());
        }, WorldStem::new, Util.backgroundExecutor(), ex)).get();
        DedicatedServer server = MinecraftServer.spin(
                th -> new DedicatedServer(th, access, packs, stem, settings, DataFixers.getDataFixer(), services));
        while (!server.isRunning() || server.overworld() == null) {
            Thread.sleep(100);
        }
        return new StrongholdDrawOracle(server, lss, run, order, radius, timeout);
    }

    /** The unshifted ring chunks, replicating ChunkGeneratorStructureState.generateRingPositions. */
    private static List<ChunkPos> ringChunks(long seed, ConcentricRingsStructurePlacement p) {
        int distance = p.distance();
        int count = p.count();
        int spread = p.spread();
        RandomSource rs = RandomSource.create();
        rs.setSeed(seed);
        double angle = rs.nextDouble() * Math.PI * 2.0;
        int inRing = 0;
        int ring = 0;
        List<ChunkPos> out = new ArrayList<>();
        for (int n = 0; n < count; n++) {
            double e = 4 * distance + distance * ring * 6 + (rs.nextDouble() - 0.5) * (distance * 2.5);
            out.add(new ChunkPos((int) Math.round(Math.cos(angle) * e), (int) Math.round(Math.sin(angle) * e)));
            rs.fork();
            angle += (Math.PI * 2) / spread;
            if (++inRing == spread) {
                ring++;
                inRing = 0;
                spread += 2 * spread / (ring + 1);
                spread = Math.min(spread, count - n);
                angle += rs.nextDouble() * Math.PI * 2.0;
            }
        }
        return out;
    }

    private List<JsonObject> runWorld(long seed, Selector selector) throws Exception {
        String name = "w" + Long.toUnsignedString(seed);
        CompletableFuture<SeededLevel> created = new CompletableFuture<>();
        AtomicBoolean done = new AtomicBoolean();
        var holder = new LevelStorageSource.LevelStorageAccess[1];
        CompletableFuture<Void> serverTask = server.submit(() -> {
            SeededLevel lvl = null;
            try {
                holder[0] = storageSource.validateAndCreateAccess(name);
                Registry<LevelStem> stems = server.registryAccess().lookupOrThrow(Registries.LEVEL_STEM);
                SeededLevel.pending = seed;
                lvl = new SeededLevel(server, Util.backgroundExecutor(), holder[0], server.getWorldData().overworldData(), Level.OVERWORLD,
                        stems.getValue(LevelStem.OVERWORLD), BiomeManager.obfuscateSeed(seed), List.of(), null, seed);
                created.complete(lvl);
                ServerChunkCache cc = lvl.getChunkSource();
                while (!done.get()) {
                    if (!cc.pollTask()) {
                        LockSupport.parkNanos(100_000L);
                    }
                }
            } catch (Throwable t) {
                created.completeExceptionally(t);
            } finally {
                Hooks.clear();
                try {
                    if (lvl != null) {
                        lvl.close();
                    }
                    if (holder[0] != null) {
                        holder[0].close();
                    }
                } catch (Exception e) {
                    e.printStackTrace();
                }
            }
        });
        List<JsonObject> results;
        try {
            SeededLevel lvl = created.get();
            Hooks.reset(lvl, seed);
            FeatureHooks.reset();
            results = selector != null ? measure(lvl, seed, selector) : MineshaftHooks.jigsaw ? jigsawSurveyMeasure(lvl, seed) : surveyMeasure(lvl, seed);
        } finally {
            done.set(true);
            serverTask.join();
            deleteTree(universe.resolve(name));
        }
        return results;
    }

    /** Jigsaw survey: the structure (registry name without namespace) and, if above 0, the chunk radius around stronghold rings. */
    private static String jigsawStructure = "trial_chambers";
    private static int jigsawNear;

    /**
     * Decorates every chunk of randomly chosen valid jigsaw starts so each placement is recorded. With
     * {@code --jigsaw-near R} only starts whose bounds reach within 6 chunks of a stronghold ring
     * position are taken, and candidates are searched only within R chunks of the ring positions.
     */
    private List<JsonObject> jigsawSurveyMeasure(SeededLevel lvl, long seed) throws Exception {
        MineshaftHooks.reset();
        ChunkGeneratorStructureState gs = lvl.getChunkSource().getGeneratorState();
        var structures = lvl.registryAccess().lookupOrThrow(Registries.STRUCTURE);
        Structure target = structures.getValue(
                net.minecraft.resources.ResourceKey.create(Registries.STRUCTURE, net.minecraft.resources.Identifier.withDefaultNamespace(jigsawStructure)));
        Structure stronghold = structures.getValue(BuiltinStructures.STRONGHOLD);
        StructureSet set = null;
        List<ChunkPos> rings = new ArrayList<>();
        for (var h : gs.possibleStructureSets()) {
            if (h.value().structures().stream().anyMatch(e -> e.structure().value() == target)) {
                set = h.value();
            }
            if (h.value().placement() instanceof ConcentricRingsStructurePlacement p
                    && h.value().structures().stream().anyMatch(e -> e.structure().value() == stronghold)) {
                rings = gs.getRingPositionsFor(p);
            }
        }
        if (set == null) {
            throw new IllegalStateException("no structure set for " + jigsawStructure);
        }
        java.util.LinkedHashSet<ChunkPos> candidates = new java.util.LinkedHashSet<>();
        if (jigsawNear > 0) {
            for (ChunkPos r : rings) {
                for (int x = r.x - jigsawNear; x <= r.x + jigsawNear; x++) {
                    for (int z = r.z - jigsawNear; z <= r.z + jigsawNear; z++) {
                        if (set.placement().isStructureChunk(gs, x, z)) {
                            candidates.add(new ChunkPos(x, z));
                        }
                    }
                }
            }
        } else {
            for (int x = -surveyRadius; x <= surveyRadius; x++) {
                for (int z = -surveyRadius; z <= surveyRadius; z++) {
                    if (set.placement().isStructureChunk(gs, x, z)) {
                        candidates.add(new ChunkPos(x, z));
                    }
                }
            }
        }
        List<ChunkPos> order = new ArrayList<>(candidates);
        java.util.Collections.shuffle(order, new Random(seed ^ 0xA5A5A5L));
        int done = 0;
        int chunksDecorated = 0;
        for (ChunkPos c : order) {
            if (done >= surveyWantedStarts) {
                break;
            }
            ChunkAccess ca = chunk(lvl, c.x, c.z, ChunkStatus.STRUCTURE_STARTS).get(timeoutSeconds, TimeUnit.SECONDS);
            StructureStart ss = ca.getStartForStructure(target);
            boolean valid = ss != null && ss.isValid();
            MineshaftHooks.jigsawCandidate(seed, "minecraft:" + jigsawStructure, c, valid);
            if (!valid) {
                continue;
            }
            if (jigsawNear > 0) {
                BoundingBox bb = ss.getBoundingBox();
                boolean near = false;
                for (ChunkPos r : rings) {
                    if (r.x >= (bb.minX() >> 4) - 6 && r.x <= (bb.maxX() >> 4) + 6 && r.z >= (bb.minZ() >> 4) - 6 && r.z <= (bb.maxZ() >> 4) + 6) {
                        near = true;
                        break;
                    }
                }
                if (!near) {
                    continue;
                }
            }
            TreeSet<long[]> targets = new TreeSet<>(Comparator.<long[]>comparingLong(a -> a[0]).thenComparingLong(a -> a[1]));
            for (StructurePiece p : ss.getPieces()) {
                BoundingBox bb = p.getBoundingBox();
                for (int cx = bb.minX() >> 4; cx <= bb.maxX() >> 4; cx++) {
                    for (int cz = bb.minZ() >> 4; cz <= bb.maxZ() >> 4; cz++) {
                        targets.add(new long[] {cx, cz});
                    }
                }
            }
            List<CompletableFuture<ChunkAccess>> futs = new ArrayList<>();
            for (long[] t : targets) {
                futs.add(chunk(lvl, (int) t[0], (int) t[1], ChunkStatus.FEATURES));
            }
            for (CompletableFuture<ChunkAccess> f : futs) {
                f.get(timeoutSeconds, TimeUnit.SECONDS);
            }
            chunksDecorated += targets.size();
            done++;
            System.err.println("seed " + seed + ": " + jigsawStructure + " " + done + "/" + surveyWantedStarts + " at " + c + ", " + targets.size() + " chunks, total " + chunksDecorated);
        }
        return List.of();
    }

    /** Mineshaft survey: starts wanted per world and the chunk radius scanned for their placement. */
    private static int surveyWantedStarts;
    private static int surveyRadius = 100;
    private static boolean surveyMesaOnly;

    /** Decorates every chunk of randomly chosen valid mineshafts so each placement is recorded. */
    private List<JsonObject> surveyMeasure(SeededLevel lvl, long seed) throws Exception {
        MineshaftHooks.reset();
        ChunkGeneratorStructureState gs = lvl.getChunkSource().getGeneratorState();
        var structures = lvl.registryAccess().lookupOrThrow(Registries.STRUCTURE);
        Structure normal = structures.getValue(BuiltinStructures.MINESHAFT);
        Structure mesa = structures.getValue(BuiltinStructures.MINESHAFT_MESA);
        StructureSet set = null;
        for (var h : gs.possibleStructureSets()) {
            if (h.value().structures().stream().anyMatch(e -> e.structure().value() == normal)) {
                set = h.value();
            }
        }
        if (set == null) {
            throw new IllegalStateException("no mineshaft structure set");
        }
        List<ChunkPos> candidates = new ArrayList<>();
        for (int x = -surveyRadius; x <= surveyRadius; x++) {
            for (int z = -surveyRadius; z <= surveyRadius; z++) {
                if (set.placement().isStructureChunk(gs, x, z)) {
                    candidates.add(new ChunkPos(x, z));
                }
            }
        }
        java.util.Collections.shuffle(candidates, new Random(seed ^ 0xA5A5A5L));
        int done = 0;
        int chunksDecorated = 0;
        for (ChunkPos c : candidates) {
            if (done >= surveyWantedStarts) {
                break;
            }
            ChunkAccess ca = chunk(lvl, c.x, c.z, ChunkStatus.STRUCTURE_STARTS).get(timeoutSeconds, TimeUnit.SECONDS);
            StructureStart ssNormal = ca.getStartForStructure(normal);
            StructureStart ssMesa = ca.getStartForStructure(mesa);
            boolean validNormal = ssNormal != null && ssNormal.isValid();
            boolean validMesa = ssMesa != null && ssMesa.isValid();
            MineshaftHooks.candidate(seed, c, validNormal, validMesa);
            StructureStart ss = validNormal && !surveyMesaOnly ? ssNormal : validMesa ? ssMesa : null;
            if (ss == null) {
                continue;
            }
            TreeSet<long[]> targets = new TreeSet<>(Comparator.<long[]>comparingLong(a -> a[0]).thenComparingLong(a -> a[1]));
            for (StructurePiece p : ss.getPieces()) {
                BoundingBox bb = p.getBoundingBox();
                for (int cx = bb.minX() >> 4; cx <= bb.maxX() >> 4; cx++) {
                    for (int cz = bb.minZ() >> 4; cz <= bb.maxZ() >> 4; cz++) {
                        targets.add(new long[] {cx, cz});
                    }
                }
            }
            List<CompletableFuture<ChunkAccess>> futs = new ArrayList<>();
            for (long[] t : targets) {
                futs.add(chunk(lvl, (int) t[0], (int) t[1], ChunkStatus.FEATURES));
            }
            for (CompletableFuture<ChunkAccess> f : futs) {
                f.get(timeoutSeconds, TimeUnit.SECONDS);
            }
            chunksDecorated += targets.size();
            done++;
            System.err.println("seed " + seed + ": mineshaft " + done + "/" + surveyWantedStarts + " at " + c + ", " + targets.size() + " chunks, total " + chunksDecorated);
        }
        return List.of();
    }

    private List<JsonObject> measure(SeededLevel lvl, long seed, Selector selector) throws Exception {
        long t0 = System.nanoTime();
        ChunkGeneratorStructureState gs = lvl.getChunkSource().getGeneratorState();
        Structure stronghold = lvl.registryAccess().lookupOrThrow(Registries.STRUCTURE).getValue(BuiltinStructures.STRONGHOLD);
        ConcentricRingsStructurePlacement placement = null;
        for (var h : gs.possibleStructureSets()) {
            StructureSet set = h.value();
            if (set.placement() instanceof ConcentricRingsStructurePlacement p && set.structures().stream().anyMatch(e -> e.structure().value() == stronghold)) {
                placement = p;
            }
        }
        if (placement == null) {
            throw new IllegalStateException("no stronghold placement");
        }
        List<ChunkPos> real = gs.getRingPositionsFor(placement);
        List<ChunkPos> ring = ringChunks(seed, placement);
        long tRings = System.nanoTime();

        List<Selection> sel = selector.pick(seed, real, ring);
        List<CompletableFuture<JsonObject>> futs = new ArrayList<>();
        for (Selection s : sel) {
            futs.add(measureOne(lvl, seed, s, real.get(s.index), ring.get(s.index), stronghold));
        }
        List<JsonObject> out = new ArrayList<>();
        for (CompletableFuture<JsonObject> f : futs) {
            out.add(f.get(timeoutSeconds, TimeUnit.SECONDS));
        }
        long t1 = System.nanoTime();
        for (JsonObject o : out) {
            o.addProperty("world_ms", (t1 - t0) / 1_000_000);
        }
        System.err.printf("seed %d: rings %.1fs, %d strongholds %.1fs%n", seed, (tRings - t0) / 1e9, sel.size(), (t1 - tRings) / 1e9);
        return out;
    }

    private static CompletableFuture<ChunkAccess> chunk(ServerLevel lvl, int x, int z, ChunkStatus status) {
        return lvl.getChunkSource().getChunkFuture(x, z, status, true).thenApply(r -> {
            ChunkAccess c = r.orElse(null);
            if (c == null) {
                throw new IllegalStateException("chunk " + x + "," + z + " " + status + ": " + r.getError());
            }
            return c;
        });
    }

    private CompletableFuture<JsonObject> measureOne(
            SeededLevel lvl, long seed, Selection sel, ChunkPos start, ChunkPos ring, Structure stronghold) {
        JsonObject res = new JsonObject();
        res.addProperty("seed", seed);
        res.addProperty("index", sel.index);
        res.addProperty("shifted", !start.equals(ring));
        res.add("ring", pair(ring.x, ring.z));
        res.add("start", pair(start.x, start.z));
        res.addProperty("order", order.name().toLowerCase());
        res.addProperty("radius", radius);
        return chunk(lvl, start.x, start.z, ChunkStatus.STRUCTURE_STARTS).thenCompose(c -> {
            StructureStart ss = c.getStartForStructure(stronghold);
            if (ss == null || !ss.isValid()) {
                res.addProperty("error", "no stronghold start");
                return CompletableFuture.completedFuture(res);
            }
            List<StructurePiece> pieces = ss.getPieces();
            int portal = -1;
            JsonArray pj = new JsonArray();
            List<BoundingBox> boxes = new ArrayList<>();
            for (int i = 0; i < pieces.size(); i++) {
                StructurePiece p = pieces.get(i);
                if (p instanceof StrongholdPieces.PortalRoom) {
                    portal = i;
                }
                BoundingBox bb = p.getBoundingBox();
                boxes.add(bb);
                JsonObject o = new JsonObject();
                o.addProperty("id", String.valueOf(BuiltInRegistries.STRUCTURE_PIECE.getKey(p.getType())));
                JsonArray b = new JsonArray();
                for (int v : new int[] {bb.minX(), bb.minY(), bb.minZ(), bb.maxX(), bb.maxY(), bb.maxZ()}) {
                    b.add(v);
                }
                o.add("bb", b);
                o.addProperty("o", p.getOrientation() == null ? "none" : p.getOrientation().getName());
                pj.add(o);
            }
            res.add("pieces", pj);
            res.addProperty("portal", portal);
            if (portal < 0) {
                res.addProperty("error", "no portal room");
                return CompletableFuture.completedFuture(res);
            }
            BoundingBox room = pieces.get(portal).getBoundingBox();
            TreeSet<long[]> portalChunks = new TreeSet<>(Comparator.<long[]>comparingLong(a -> a[0]).thenComparingLong(a -> a[1]));
            for (int cx = room.minX() >> 4; cx <= room.maxX() >> 4; cx++) {
                for (int cz = room.minZ() >> 4; cz <= room.maxZ() >> 4; cz++) {
                    portalChunks.add(new long[] {cx, cz});
                }
            }
            int minY = lvl.getMinY() + 1;
            int maxY = lvl.getMaxY();
            for (long[] pc : portalChunks) {
                ChunkPos cp = new ChunkPos((int) pc[0], (int) pc[1]);
                List<BoundingBox> inChunk = boxes.stream().filter(b -> b.intersects(cp.getMinBlockX(), cp.getMinBlockZ(), cp.getMaxBlockX(), cp.getMaxBlockZ())).toList();
                Hooks.watch(cp, inChunk, minY, maxY);
            }

            CompletableFuture<Void> chain = CompletableFuture.completedFuture(null);
            ChunkStatus target = carveOnly ? ChunkStatus.CARVERS : ChunkStatus.FEATURES;
            if (order == Order.NBR && !carveOnly) {
                List<CompletableFuture<ChunkAccess>> nbrs = new ArrayList<>();
                int x0 = (room.minX() >> 4) - radius;
                int x1 = (room.maxX() >> 4) + radius;
                int z0 = (room.minZ() >> 4) - radius;
                int z1 = (room.maxZ() >> 4) + radius;
                for (int x = x0; x <= x1; x++) {
                    for (int z = z0; z <= z1; z++) {
                        final int fx = x;
                        final int fz = z;
                        if (portalChunks.stream().noneMatch(a -> a[0] == fx && a[1] == fz)) {
                            nbrs.add(chunk(lvl, x, z, ChunkStatus.FEATURES));
                        }
                    }
                }
                chain = CompletableFuture.allOf(nbrs.toArray(new CompletableFuture[0]));
            }
            if (order == Order.ISO && FeatureHooks.snapRadius > 1) {
                List<CompletableFuture<ChunkAccess>> snapRing = new ArrayList<>();
                for (long[] pc : portalChunks) {
                    for (int x = (int) pc[0] - FeatureHooks.snapRadius; x <= (int) pc[0] + FeatureHooks.snapRadius; x++) {
                        for (int z = (int) pc[1] - FeatureHooks.snapRadius; z <= (int) pc[1] + FeatureHooks.snapRadius; z++) {
                            snapRing.add(chunk(lvl, x, z, ChunkStatus.CARVERS).thenApply(ca -> {
                                FeatureHooks.pin(ca);
                                return ca;
                            }));
                        }
                    }
                }
                chain = chain.thenCompose(v -> CompletableFuture.allOf(snapRing.toArray(new CompletableFuture[0])));
            }
            for (long[] pc : portalChunks) {
                chain = chain.thenCompose(v -> chunk(lvl, (int) pc[0], (int) pc[1], target)).<Void>thenApply(c2 -> {
                    Hooks.captureMask(c2);
                    return null;
                });
            }
            final int portalIdx = portal;
            return chain.thenApply(v -> finish(lvl, res, start, portalIdx, pieces, portalChunks));
        }).exceptionally(t -> {
            res.addProperty("error", String.valueOf(t));
            return res;
        });
    }

    private JsonObject finish(SeededLevel lvl, JsonObject res, ChunkPos start, int portalIdx, List<StructurePiece> pieces, TreeSet<long[]> portalChunks) {
        JsonArray chunks = new JsonArray();
        JsonArray frames = null;
        for (long[] pc : portalChunks) {
            ChunkPos cp = new ChunkPos((int) pc[0], (int) pc[1]);
            JsonObject cj = new JsonObject();
            cj.addProperty("cx", cp.x);
            cj.addProperty("cz", cp.z);
            JsonArray occs = new JsonArray();
            for (JsonObject o : Hooks.occurrences(start.toLong(), cp.toLong())) {
                occs.add(o);
                if (frames == null && o.getAsJsonArray("frames").size() == 12) {
                    frames = o.getAsJsonArray("frames");
                }
            }
            cj.add("occurrences", occs);
            Hooks.Watch w = Hooks.watchOf(cp);
            cj.addProperty("watch_carve_seen", w != null && w.carveSeen);
            if (w != null && Hooks.carveDetail) {
                cj.add("carve", w.carveJson());
            }
            if (w != null && Hooks.noiseDetail) {
                cj.add("noise", w.noiseJson());
            }
            if (FeatureHooks.census) {
                cj.add("census", FeatureHooks.censusOf(cp));
                cj.add("deco", FeatureHooks.decorationOf(cp));
            }
            chunks.add(cj);
        }
        res.add("chunks", chunks);
        if (frames != null) {
            // Frames as left in the finished chunks, to confirm the rolled states survived.
            JsonArray finals = new JsonArray();
            for (JsonElement fe : frames) {
                JsonArray f = fe.getAsJsonArray();
                int x = f.get(0).getAsInt();
                int y = f.get(1).getAsInt();
                int z = f.get(2).getAsInt();
                ChunkAccess ca = lvl.getChunkSource().getChunkNow(x >> 4, z >> 4);
                ChunkAccess any = ca != null ? ca : lvl.getChunk(x >> 4, z >> 4, ChunkStatus.FEATURES, false);
                JsonArray g = new JsonArray();
                if (any == null) {
                    g.add("unloaded");
                } else {
                    var st = any.getBlockState(new net.minecraft.core.BlockPos(x, y, z));
                    g.add(st.is(net.minecraft.world.level.block.Blocks.END_PORTAL_FRAME) ? st.getValue(EndPortalFrameBlock.HAS_EYE) : false);
                    g.add(st.is(net.minecraft.world.level.block.Blocks.END_PORTAL_FRAME));
                }
                finals.add(g);
            }
            res.add("frames", frames);
            res.add("final_frames", finals);
        }
        return res;
    }

    private static JsonArray pair(int a, int b) {
        JsonArray j = new JsonArray();
        j.add(a);
        j.add(b);
        return j;
    }

    private static void deleteTree(Path p) throws IOException {
        if (!Files.exists(p)) {
            return;
        }
        try (Stream<Path> s = Files.walk(p)) {
            s.sorted(Comparator.reverseOrder()).forEach(q -> q.toFile().delete());
        }
    }
}
