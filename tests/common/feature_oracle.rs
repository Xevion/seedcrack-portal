//! Reads the draw oracle's decoration dump (`FeatureHooks`) and replays it through the port.
//!
//! Shared by `tests/feature_oracle.rs` (a few recorded decorations) and
//! `examples/feature_compare.rs` (a whole dump). Each record holds one chunk's decoration: the
//! blocks of its 3x3 region right before it, and every structure or feature call with the blocks
//! it wrote. A ported feature is run on the state the game held at that call and its writes are
//! compared one by one; the game's own writes are then applied, so a mismatch never spreads.

#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "shared test support: fail loudly on bad fixtures"
)]

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, VecDeque};

use seedcrack::features::order::{Verdict, analyze};
use seedcrack::features::{Block, Decorator, FeatureTerrain, Planned, Region, XFlags};
use seedcrack::stronghold::ChunkPos;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
pub struct PaletteEntry {
    pub n: String,
    pub s: String,
    pub f: u64,
}

#[derive(Debug, Deserialize)]
pub struct ChunkRec {
    pub cx: i32,
    pub cz: i32,
    pub rle: Vec<u32>,
    /// Six 16x16 heightmaps, `z` then `x`: world surface and ocean floor (worldgen), motion
    /// blocking (with and without leaves), world surface and ocean floor.
    pub heights: Vec<i32>,
}

#[derive(Debug, Deserialize)]
pub struct RegionRec {
    pub y_lo: i32,
    pub y_hi: i32,
    pub chunks: Vec<ChunkRec>,
}

#[derive(Debug, Deserialize)]
pub struct CallRec {
    pub kind: String,
    pub name: String,
    pub step: i32,
    pub index: i32,
    pub placed: bool,
    /// x, y, z, new palette id and old palette id of every write.
    pub writes: Vec<i32>,
}

#[derive(Debug, Deserialize)]
pub struct Deco {
    pub seed: i64,
    pub cx: i32,
    pub cz: i32,
    pub begin: i64,
    pub end: i64,
    pub region: RegionRec,
    pub calls: Vec<CallRec>,
    pub palette: Vec<PaletteEntry>,
}

/// Java's `BlockState.toString` as a table state string.
pub fn normalized(state: &str) -> String {
    let inner = state.strip_prefix("Block{").unwrap_or(state);
    match inner.split_once('}') {
        Some((name, rest)) => format!("{name}{rest}"),
        None => inner.to_owned(),
    }
}

/// The region as recorded: palette-indexed cells over a y window, and the heightmaps.
pub struct Snapshot {
    y_lo: i32,
    y_hi: i32,
    center: ChunkPos,
    /// Chunks the snapshot covers on each side of the center.
    radius: i32,
    /// Per chunk (dx-major, then dz), cells column by column (z, then x), bottom up.
    cells: Vec<Vec<u16>>,
    heights: Vec<Vec<i32>>,
    flags: Vec<XFlags>,
    stone: XFlags,
    /// Reads outside the recorded window, answered as stone.
    pub outside: Cell<u32>,
}

impl Snapshot {
    pub fn new(deco: &Deco) -> Self {
        let h = (deco.region.y_hi - deco.region.y_lo + 1) as usize;
        let center = ChunkPos::new(deco.cx, deco.cz);
        let radius = deco
            .region
            .chunks
            .iter()
            .map(|c| (c.cx - center.x).abs().max((c.cz - center.z).abs()))
            .max()
            .unwrap_or(1);
        let side = (2 * radius + 1) as usize;
        let mut cells = vec![Vec::new(); side * side];
        let mut heights = vec![Vec::new(); side * side];
        for chunk in &deco.region.chunks {
            let slot = ((chunk.cx - center.x + radius) * (2 * radius + 1)
                + (chunk.cz - center.z + radius)) as usize;
            let mut out = Vec::with_capacity(256 * h);
            for run in chunk.rle.as_chunks::<2>().0 {
                out.extend(std::iter::repeat_n(run[0] as u16, run[1] as usize));
            }
            assert!(out.len() == 256 * h, "run lengths cover the window");
            cells[slot] = out;
            heights[slot].clone_from(&chunk.heights);
        }
        let flags: Vec<XFlags> = deco.palette.iter().map(|e| XFlags(e.f)).collect();
        let stone = deco
            .palette
            .iter()
            .find(|e| e.n == "minecraft:stone")
            .map_or(XFlags(0), |e| XFlags(e.f));
        Self {
            y_lo: deco.region.y_lo,
            y_hi: deco.region.y_hi,
            center,
            radius,
            cells,
            heights,
            flags,
            stone,
            outside: Cell::new(0),
        }
    }

    fn slot(&self, x: i32, z: i32) -> usize {
        let (dx, dz) = ((x >> 4) - self.center.x, (z >> 4) - self.center.z);
        assert!(
            dx.abs() <= self.radius && dz.abs() <= self.radius,
            "read outside the region: {x}, {z}"
        );
        ((dx + self.radius) * (2 * self.radius + 1) + (dz + self.radius)) as usize
    }

    fn height(&self, kind: usize, x: i32, z: i32) -> i32 {
        self.heights[self.slot(x, z)][kind * 256 + ((z & 15) * 16 + (x & 15)) as usize]
    }
}

impl FeatureTerrain for Snapshot {
    fn block(&self, x: i32, y: i32, z: i32) -> XFlags {
        if y < self.y_lo || y > self.y_hi {
            self.outside.set(self.outside.get() + 1);
            return self.stone;
        }
        let h = (self.y_hi - self.y_lo + 1) as usize;
        let cell = ((z & 15) * 16 + (x & 15)) as usize * h + (y - self.y_lo) as usize;
        self.flags[usize::from(self.cells[self.slot(x, z)][cell])]
    }

    fn world_surface_wg(&self, x: i32, z: i32) -> i32 {
        self.height(0, x, z)
    }

    fn ocean_floor_wg(&self, x: i32, z: i32) -> i32 {
        self.height(1, x, z)
    }
}

/// The outcome of one ported feature call.
#[derive(Debug, Clone)]
pub struct CallReport {
    pub name: String,
    pub step: usize,
    pub index: usize,
    pub exact: bool,
    pub placed_port: bool,
    pub placed_game: bool,
    pub port_writes: usize,
    pub game_writes: usize,
    pub outside_reads: u32,
    pub first_diff: Option<String>,
}

#[derive(Debug, Default)]
pub struct DecoReport {
    pub cx: i32,
    pub cz: i32,
    pub calls: Vec<CallReport>,
    /// Planned features the port does not run, by name.
    pub unsupported: Vec<String>,
    /// Recorded feature calls the plan does not contain.
    pub unplanned: Vec<(i32, i32, String)>,
}

fn interned(state: String) -> &'static str {
    thread_local! {
        static NAMES: std::cell::RefCell<HashMap<String, &'static str>> =
            std::cell::RefCell::new(HashMap::new());
    }
    NAMES.with_borrow_mut(|names| {
        *names
            .entry(state)
            .or_insert_with_key(|key| Box::leak(key.clone().into_boxed_str()))
    })
}

fn game_block(palette: &[PaletteEntry], id: i32) -> Block {
    let entry = &palette[id as usize];
    let state = interned(normalized(&entry.s));
    Block {
        state,
        flags: XFlags(entry.f),
    }
}

fn force(region: &mut Region<'_, Snapshot>, call: &CallRec, palette: &[PaletteEntry]) {
    for write in call.writes.as_chunks::<5>().0 {
        region.set_block(write[0], write[1], write[2], game_block(palette, write[3]));
    }
}

/// Replays one decoration. `decorator` must be for the record's seed.
pub fn replay(deco: &Deco, decorator: &mut Decorator) -> DecoReport {
    let terrain = Snapshot::new(deco);
    let center = ChunkPos::new(deco.cx, deco.cz);
    let mut region = Region::new(&terrain, center);
    let plan = decorator.plan(center, 11);
    let mut structures: VecDeque<&CallRec> = deco
        .calls
        .iter()
        .filter(|call| call.kind == "structure")
        .collect();
    let mut features: HashMap<(i32, i32), &CallRec> = deco
        .calls
        .iter()
        .filter(|call| call.kind == "feature")
        .map(|call| ((call.step, call.index), call))
        .collect();
    let mut report = DecoReport {
        cx: deco.cx,
        cz: deco.cz,
        ..DecoReport::default()
    };
    for planned in &plan {
        while structures
            .front()
            .is_some_and(|call| call.step <= planned.step as i32)
        {
            let call = structures.pop_front().unwrap();
            force(&mut region, call, &deco.palette);
        }
        let recorded = features.remove(&(planned.step as i32, planned.index as i32));
        let mark = region.checkpoint();
        let outside0 = terrain.outside.get();
        let outcome = decorator.run_feature(&mut region, center, planned);
        let outside_reads = terrain.outside.get() - outside0;
        match outcome {
            None => report.unsupported.push(planned.name.clone()),
            Some(placed) => report.calls.push(compare(
                &region,
                mark,
                planned,
                placed,
                recorded,
                &deco.palette,
                outside_reads,
            )),
        }
        region.rollback(mark);
        if let Some(call) = recorded {
            force(&mut region, call, &deco.palette);
        }
    }
    for ((step, index), call) in features {
        report.unplanned.push((step, index, call.name.clone()));
    }
    report
}

fn compare(
    region: &Region<'_, Snapshot>,
    mark: usize,
    planned: &Planned,
    placed: bool,
    recorded: Option<&CallRec>,
    palette: &[PaletteEntry],
    outside_reads: u32,
) -> CallReport {
    let ours = &region.writes[mark..];
    let theirs: &[[i32; 5]] = recorded.map_or(&[], |call| call.writes.as_chunks::<5>().0);
    let mut first_diff = None;
    for (i, (a, b)) in ours.iter().zip(theirs).enumerate() {
        let expected = normalized(&palette[b[3] as usize].s);
        if a.pos != [b[0], b[1], b[2]] || a.block.state != expected {
            first_diff = Some(format!(
                "write {i}: port {:?} {} vs game {:?} {expected}",
                a.pos,
                a.block.state,
                [b[0], b[1], b[2]]
            ));
            break;
        }
    }
    if first_diff.is_none() && ours.len() != theirs.len() {
        let extra: Vec<String> = ours
            .iter()
            .skip(theirs.len())
            .take(3)
            .map(|w| format!("{:?} {}", w.pos, w.block.state))
            .collect();
        first_diff = Some(format!(
            "port wrote {} cells, game {}; next port writes {extra:?}",
            ours.len(),
            theirs.len()
        ));
    }
    let placed_game = recorded.is_some_and(|call| call.placed);
    if first_diff.is_none() && placed != placed_game {
        first_diff = Some(format!("placed: port {placed}, game {placed_game}"));
    }
    CallReport {
        name: planned.name.clone(),
        step: planned.step,
        index: planned.index,
        exact: first_diff.is_none(),
        placed_port: placed,
        placed_game,
        port_writes: ours.len(),
        game_writes: theirs.len(),
        outside_reads,
        first_diff,
    }
}

/// Totals for one placed feature over a set of replays.
#[derive(Debug, Default, Clone, Copy)]
pub struct FeatureTotals {
    pub calls: usize,
    pub exact: usize,
    /// Calls where the game placed something or wrote anything.
    pub active: usize,
    /// Calls that read outside the recorded window (answered as stone).
    pub outside: usize,
    /// Calls that stayed inside the window, and how many of them were exact.
    pub clean: usize,
    pub clean_exact: usize,
}

/// Per placed feature: calls compared, exact, and how many of them wrote anything.
pub fn summarize(reports: &[DecoReport]) -> BTreeMap<String, FeatureTotals> {
    let mut out: BTreeMap<String, FeatureTotals> = BTreeMap::new();
    for call in reports.iter().flat_map(|r| &r.calls) {
        let entry = out.entry(call.name.clone()).or_default();
        entry.calls += 1;
        entry.exact += usize::from(call.exact);
        entry.active += usize::from(call.game_writes > 0 || call.placed_game);
        entry.outside += usize::from(call.outside_reads > 0);
        if call.outside_reads == 0 {
            entry.clean += 1;
            entry.clean_exact += usize::from(call.exact);
        }
    }
    out
}

/// One chunk's structure writes as the game recorded them (`--feature-structs`).
#[derive(Debug, Deserialize)]
pub struct StructsRec {
    pub seed: i64,
    pub cx: i32,
    pub cz: i32,
    pub calls: Vec<CallRec>,
    pub palette: Vec<PaletteEntry>,
}

#[derive(Deserialize)]
struct ChunkKey {
    seed: i64,
    cx: i32,
    cz: i32,
}

/// A file of [`StructsRec`] lines, read on demand by position.
pub struct StructIndex {
    path: std::path::PathBuf,
    offsets: HashMap<(i64, i32, i32), u64>,
}

impl StructIndex {
    pub fn open(path: &str) -> Self {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(std::fs::File::open(path).expect("structs file"));
        let (mut offsets, mut position, mut line) = (HashMap::new(), 0_u64, String::new());
        loop {
            line.clear();
            let read = reader.read_line(&mut line).expect("line");
            if read == 0 {
                break;
            }
            if let Ok(key) = serde_json::from_str::<ChunkKey>(&line) {
                offsets.insert((key.seed, key.cx, key.cz), position);
            }
            position += read as u64;
        }
        Self {
            path: path.into(),
            offsets,
        }
    }

    pub fn get(&self, seed: i64, cx: i32, cz: i32) -> Option<StructsRec> {
        use std::io::{BufRead, Seek, SeekFrom};
        let offset = *self.offsets.get(&(seed, cx, cz))?;
        let mut file = std::io::BufReader::new(std::fs::File::open(&self.path).ok()?);
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut line = String::new();
        file.read_line(&mut line).ok()?;
        serde_json::from_str(&line).ok()
    }
}

/// Plays the game's recorded structure writes before each step's features.
pub struct ForcedStructures<'d> {
    pub center: ChunkPos,
    pub calls: Vec<&'d CallRec>,
    pub palette: &'d [PaletteEntry],
    /// Recorded structure writes of the neighbouring chunks, played in full.
    pub neighbours: HashMap<(i32, i32), &'d StructsRec>,
    /// Bounding boxes of the stronghold's pieces, as `[min, max]`: they rewrite the cells of the
    /// chunks they cross at step 4. Used for neighbours without a record.
    pub stronghold: Vec<([i32; 3], [i32; 3])>,
}

impl<'d> ForcedStructures<'d> {
    /// The structure calls of `deco` that run before the stronghold (every structure but it).
    pub fn new(deco: &'d Deco) -> Self {
        Self {
            center: ChunkPos::new(deco.cx, deco.cz),
            calls: deco
                .calls
                .iter()
                .filter(|call| call.kind == "structure" && call.name != "minecraft:stronghold")
                .collect(),
            palette: &deco.palette,
            neighbours: HashMap::new(),
            stronghold: Vec::new(),
        }
    }
}

impl seedcrack::features::StructureHook<Snapshot> for ForcedStructures<'_> {
    fn opaque_writes(&mut self, chunk: ChunkPos) -> Vec<([i32; 3], [i32; 3])> {
        if chunk == self.center || self.neighbours.contains_key(&(chunk.x, chunk.z)) {
            return Vec::new();
        }
        self.stronghold.clone()
    }

    fn before_step(&mut self, chunk: ChunkPos, step: usize, region: &mut Region<'_, Snapshot>) {
        if chunk == self.center {
            for call in self.calls.iter().filter(|call| call.step == step as i32) {
                force(region, call, self.palette);
            }
        } else if let Some(record) = self.neighbours.get(&(chunk.x, chunk.z)) {
            for call in record.calls.iter().filter(|call| call.step == step as i32) {
                force(region, call, &record.palette);
            }
        }
    }
}

fn bounds(piece: &Value) -> [i32; 6] {
    let b = piece["bb"].as_array().expect("bb");
    std::array::from_fn(|i| b[i].as_i64().expect("coordinate") as i32)
}

/// The cells on the surface of the pieces before the portal room that lie in the chunk.
pub fn shell(pieces: &[Value], portal: usize, chunk: ChunkPos) -> Vec<[i32; 3]> {
    let mut cells = Vec::new();
    for piece in &pieces[..portal] {
        let b = bounds(piece);
        let (x0, x1) = (b[0].max(chunk.x * 16), b[3].min(chunk.x * 16 + 15));
        let (z0, z1) = (b[2].max(chunk.z * 16), b[5].min(chunk.z * 16 + 15));
        let (y0, y1) = (b[1].max(-63), b[4].min(319));
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let surface =
                        x == b[0] || x == b[3] || y == b[1] || y == b[4] || z == b[2] || z == b[5];
                    if surface && !cells.contains(&[x, y, z]) {
                        cells.push([x, y, z]);
                    }
                }
            }
        }
    }
    cells
}

/// Whether each watched cell is air when the stronghold places, as the game left it: the
/// carved terrain, then every recorded air/non-air flip in order.
pub fn game_air(
    base: &Snapshot,
    chunk: &Value,
    watch: &[[i32; 3]],
) -> (Vec<bool>, Vec<Option<String>>) {
    let mut air: Vec<bool> = watch
        .iter()
        .map(|&[x, y, z]| base.block(x, y, z).is_air())
        .collect();
    let mut writers: Vec<Option<String>> = vec![None; watch.len()];
    let mut events: Vec<&Value> = chunk["census"].as_array().expect("census").iter().collect();
    events.sort_by_key(|e| e[10].as_i64().expect("sequence"));
    let index: HashMap<[i32; 3], usize> = watch.iter().copied().zip(0..).collect();
    for e in events {
        let at = |i: usize| e[i].as_i64().expect("coordinate") as i32;
        if let Some(&i) = index.get(&[at(0), at(1), at(2)]) {
            air[i] = e[4].as_i64() == Some(1);
            writers[i] = Some(format!(
                "{}@{}/{} from ({},{})",
                e[5].as_str().unwrap_or("?"),
                e[6],
                e[7],
                e[8],
                e[9]
            ));
        }
    }
    (air, writers)
}

/// How the order analysis fared on one stronghold's portal chunk.
#[derive(Debug)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per reported fact")]
pub struct OrderCase {
    pub chunk: ChunkPos,
    pub watch: usize,
    /// The port's prediction with no neighbour decorated first equals the game's iso result.
    pub iso_exact: bool,
    pub iso_mismatch: Vec<String>,
    pub flagged: bool,
    /// Flagged through ported features or forced structure writes, not only the stronghold's
    /// own pieces in neighbouring chunks.
    pub flagged_by_features: bool,
    /// The game's shell air differs between the iso and nbr runs.
    pub differs: bool,
    pub why_differs: Vec<String>,
    /// The game's nbr result is among the enumerated outcomes, when they are complete.
    pub nbr_in_set: Option<bool>,
    /// The same when the stronghold's pieces were unmodelled conflicts.
    pub nbr_in_set_unmodelled: Option<bool>,
    pub conflicting: Vec<ChunkPos>,
    pub unported: Vec<String>,
}

/// Runs the analysis on the first portal chunk of one stronghold and compares it with the
/// game's two runs. `None` when the chunk has no shell cells or the runs lack it.
pub fn order_case(
    decorator: &mut Decorator,
    deco: &Deco,
    iso: &Value,
    nbr: &Value,
    structs: Option<&StructIndex>,
) -> Option<OrderCase> {
    if iso.get("error").is_some() || nbr.get("error").is_some() {
        return None;
    }
    let first = &iso["chunks"][0];
    let chunk = ChunkPos::new(first["cx"].as_i64()? as i32, first["cz"].as_i64()? as i32);
    let nbr_chunk = nbr["chunks"]
        .as_array()?
        .iter()
        .find(|c| c["cx"] == first["cx"] && c["cz"] == first["cz"])?;
    let pieces = iso["pieces"].as_array()?;
    let watch = shell(pieces, iso["portal"].as_u64()? as usize, chunk);
    if watch.is_empty() {
        return None;
    }
    let terrain = Snapshot::new(deco);
    let (iso_air, _) = game_air(&terrain, first, &watch);
    let (nbr_air, writers) = game_air(&terrain, nbr_chunk, &watch);
    let records: Vec<StructsRec> = structs.map_or_else(Vec::new, |index| {
        seedcrack::features::order::neighbours(chunk)
            .into_iter()
            .filter_map(|n| index.get(deco.seed, n.x, n.z))
            .collect()
    });
    let mut hook = ForcedStructures::new(deco);
    hook.neighbours = records.iter().map(|r| ((r.cx, r.cz), r)).collect();
    hook.stronghold = pieces
        .iter()
        .map(bounds)
        .map(|b| ([b[0], b[1], b[2]], [b[3], b[4], b[5]]))
        .collect();
    let analysis = analyze(decorator, &terrain, chunk, &watch, &mut hook);

    let iso_mismatch = if analysis.alone.air == iso_air {
        Vec::new()
    } else {
        watch
            .iter()
            .zip(analysis.alone.air.iter().zip(&iso_air))
            .filter(|(_, (port, game))| port != game)
            .map(|(cell, (port, game))| format!("{cell:?} port {port} game {game}"))
            .take(3)
            .collect()
    };
    let diff_cells: Vec<usize> = (0..watch.len())
        .filter(|&i| iso_air[i] != nbr_air[i])
        .collect();
    let (mut nbr_in_set, mut nbr_in_set_unmodelled) = (None, None);
    match &analysis.verdict {
        Verdict::Deterministic { outcome } => nbr_in_set = Some(outcome.air == nbr_air),
        Verdict::OrderDependent {
            outcomes,
            unmodelled,
            ..
        } if !outcomes.is_empty() => {
            let found = outcomes.iter().any(|o| o.air == nbr_air);
            if *unmodelled {
                nbr_in_set_unmodelled = Some(found);
            } else {
                nbr_in_set = Some(found);
            }
        }
        Verdict::OrderDependent { .. } => {}
    }
    Some(OrderCase {
        chunk,
        watch: watch.len(),
        iso_exact: iso_mismatch.is_empty(),
        iso_mismatch,
        flagged: !analysis.verdict.is_deterministic(),
        flagged_by_features: !analysis.feature_conflicts.is_empty(),
        differs: !diff_cells.is_empty(),
        why_differs: diff_cells
            .iter()
            .take(3)
            .map(|&i| format!("{:?} {}", watch[i], writers[i].clone().unwrap_or_default()))
            .collect(),
        nbr_in_set,
        nbr_in_set_unmodelled,
        conflicting: analysis.conflicting,
        unported: analysis
            .unported
            .into_iter()
            .map(|(_, planned)| planned.name)
            .collect(),
    })
}
