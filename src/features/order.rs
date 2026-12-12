//! Whether decoration order can change the cells a stronghold's shell holds when it places.
//!
//! The chunk that holds the portal room, `center`, is decorated after some subset of its eight
//! neighbours, in any order, because chunk generation does not fix one. A neighbour's feature
//! can write into the center's cells (writes reach one chunk past the decorated one) and a
//! neighbour's features read what other neighbours wrote. The analysis decorates the neighbours
//! and the center in one reference order, logging the cells every chunk read and wrote, and
//! builds a conflict graph: two chunks conflict when one wrote a cell the other read or wrote.
//! A chunk's footprint depends on what was decorated before it, so it is the union over the
//! contexts simulated: after every neighbour in either direction, and decorated first, alone.
//! Chunks outside the center's component are taken not to influence it under any order. Within
//! the component every ordered subset of the neighbours is simulated, so the verdict lists the
//! distinct outcomes. That closure holds for conflicts between two chunks, which the contexts
//! cover; a chain that only appears when three chunks are ordered in one particular way can
//! escape it.
//!
//! Only ported features take part. Unported ones are returned in
//! [`Analysis::unported`], and structure writes are whatever the [`StructureHook`] supplies.
//! Chunks two or more away from the center are not decorated: the model is the 3x3 around it.
//!
//! `center` is any chunk that holds frames, not only the first one: a portal room can straddle
//! two chunks, each with its own shell. A chunk that is not decorated first sees what the
//! chunks decorated before it wrote, so [`decorate_after`] takes those as `earlier`.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::decorate::{Decorator, Planned, StructureHook};
use super::region::{FeatureTerrain, Region};
use crate::stronghold::ChunkPos;
use crate::structures::Terrain;
use crate::structures::mineshaft::{Mineshafts, Placed};

/// The last decoration step that runs before a stronghold (structure step 4) places.
const LAST_STEP_BEFORE_STRONGHOLD: usize = 3;
const LAST_STEP: usize = 10;

/// The largest number of conflicting neighbours whose orders are enumerated one by one.
pub const MAX_ENUMERATED: usize = 4;

/// What the center's watched cells hold when its stronghold places.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Outcome {
    /// Whether each watched cell is air, in the order asked for.
    pub air: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Every decoration order leaves the same cells (as far as the ported features and the hook's
    /// structures go).
    Deterministic { outcome: Outcome },
    /// Some order may leave different cells. `outcomes` lists what every order of the neighbours
    /// that conflict through ported features leaves; it is empty when there are too many of them
    /// to enumerate.
    OrderDependent {
        chunks: Vec<ChunkPos>,
        outcomes: Vec<Outcome>,
        /// Some conflicts involve structure writes the hook could not give values for, so the
        /// outcomes listed are not all there is.
        unmodelled: bool,
    },
}

impl Verdict {
    pub const fn is_deterministic(&self) -> bool {
        matches!(self, Self::Deterministic { .. })
    }
}

#[derive(Debug)]
pub struct Analysis {
    pub verdict: Verdict,
    /// Neighbours whose decoration touches the center's cells or the cells it reads, directly or
    /// through other neighbours, counting the structures' unknown writes.
    pub conflicting: Vec<ChunkPos>,
    /// The same, counting only what the ported features and the hook's values write.
    pub feature_conflicts: Vec<ChunkPos>,
    /// Planned features of the 3x3 that the port does not run, by chunk.
    pub unported: Vec<(ChunkPos, Planned)>,
    /// The outcome with no neighbour decorated first.
    pub alone: Outcome,
}

#[derive(Default)]
struct Footprint {
    reads: HashSet<[i32; 3]>,
    writes: HashSet<[i32; 3]>,
    /// Cells structures may rewrite with values the analysis does not know.
    opaque: HashSet<[i32; 3]>,
}

struct Simulation {
    outcome: Outcome,
    writers: Vec<Option<String>>,
    footprints: BTreeMap<(i32, i32), Footprint>,
    unported: Vec<(ChunkPos, Planned)>,
}

fn simulate<T: FeatureTerrain, H: StructureHook<T>>(
    decorator: &mut Decorator,
    terrain: &T,
    order: &[ChunkPos],
    center: ChunkPos,
    watch: &[[i32; 3]],
    hook: &mut H,
) -> Simulation {
    hook.reset();
    let mut region = Region::new(terrain, center);
    let mut footprints = BTreeMap::new();
    let mut unported = Vec::new();
    let mut outcome = Outcome { air: Vec::new() };
    let mut writers = Vec::new();
    for &chunk in order.iter().chain(std::iter::once(&center)) {
        let is_center = chunk == center;
        let mark = region.writes.len();
        region.track_reads(true);
        let last = if is_center {
            LAST_STEP_BEFORE_STRONGHOLD
        } else {
            LAST_STEP
        };
        let run = decorator.decorate_chunk(&mut region, chunk, last, hook);
        unported.extend(run.unported.into_iter().map(|planned| (chunk, planned)));
        if is_center {
            outcome = Outcome {
                air: watch
                    .iter()
                    .map(|&[x, y, z]| region.block(x, y, z).is_air())
                    .collect(),
            };
            writers = last_writers(&region, watch);
        }
        let mut footprint = Footprint {
            reads: region.take_reads(),
            writes: region.writes[mark..]
                .iter()
                .filter(|write| write.changed)
                .map(|write| write.pos)
                .collect(),
            opaque: HashSet::new(),
        };
        if is_center {
            footprint.reads.extend(watch.iter().copied());
        }
        region.track_reads(false);
        if !is_center {
            footprint.opaque = opaque_cells(&hook.opaque_writes(chunk), chunk);
        }
        footprints.insert((chunk.x, chunk.z), footprint);
    }
    Simulation {
        outcome,
        writers,
        footprints,
        unported,
    }
}

/// The feature or structure that last changed each cell of `watch`, if any did.
fn last_writers<T: FeatureTerrain>(
    region: &Region<'_, T>,
    watch: &[[i32; 3]],
) -> Vec<Option<String>> {
    let last: HashMap<[i32; 3], usize> = region
        .writes
        .iter()
        .filter(|write| write.changed)
        .map(|write| (write.pos, write.call))
        .collect();
    watch
        .iter()
        .map(|pos| last.get(pos).map(|&call| region.calls[call].name.clone()))
        .collect()
}

/// The cells of the boxes that lie in the chunk's columns, where structures are clipped to.
fn opaque_cells(boxes: &[([i32; 3], [i32; 3])], chunk: ChunkPos) -> HashSet<[i32; 3]> {
    let (x0, z0) = (chunk.x * 16, chunk.z * 16);
    let mut cells = HashSet::new();
    for &(min, max) in boxes {
        for x in min[0].max(x0)..=max[0].min(x0 + 15) {
            for z in min[2].max(z0)..=max[2].min(z0 + 15) {
                for y in min[1]..=max[1] {
                    cells.insert([x, y, z]);
                }
            }
        }
    }
    cells
}

fn intersects(a: &HashSet<[i32; 3]>, b: &HashSet<[i32; 3]>) -> bool {
    let (small, large) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    small.iter().any(|cell| large.contains(cell))
}

/// Whether unknown structure writes of one chunk touch what the other reads or writes.
fn opaque_conflict(a: &Footprint, b: &Footprint) -> bool {
    intersects(&a.opaque, &b.reads)
        || intersects(&a.opaque, &b.writes)
        || intersects(&b.opaque, &a.reads)
        || intersects(&b.opaque, &a.writes)
}

/// The center decorated after some chunks, each decorated completely first.
#[derive(Debug)]
pub struct Decorated {
    pub outcome: Outcome,
    /// For each watched cell, the name of the feature or structure that last changed it.
    pub writers: Vec<Option<String>>,
    /// Planned features of the decorated chunks that the port does not run.
    pub unported: Vec<(ChunkPos, Planned)>,
}

/// What `watch` holds when `center` is decorated after the chunks of `earlier`, in that order.
///
/// `earlier` empty is the center decorated alone, as the first chunk of its region.
pub fn decorate_after<T: FeatureTerrain, H: StructureHook<T>>(
    decorator: &mut Decorator,
    terrain: &T,
    earlier: &[ChunkPos],
    center: ChunkPos,
    watch: &[[i32; 3]],
    hook: &mut H,
) -> Decorated {
    let run = simulate(decorator, terrain, earlier, center, watch, hook);
    Decorated {
        outcome: run.outcome,
        writers: run.writers,
        unported: run.unported,
    }
}

/// The eight neighbours of a chunk, row by row.
pub fn neighbours(center: ChunkPos) -> Vec<ChunkPos> {
    (-1..=1)
        .flat_map(|dx| (-1..=1).map(move |dz| (dx, dz)))
        .filter(|&delta| delta != (0, 0))
        .map(|(dx, dz)| ChunkPos::new(center.x + dx, center.z + dz))
        .collect()
}

fn ordered_subsets(items: &[ChunkPos]) -> Vec<Vec<ChunkPos>> {
    fn extend(items: &[ChunkPos], used: &mut Vec<usize>, out: &mut Vec<Vec<ChunkPos>>) {
        out.push(used.iter().map(|&i| items[i]).collect());
        for i in 0..items.len() {
            if !used.contains(&i) {
                used.push(i);
                extend(items, used, out);
                used.pop();
            }
        }
    }
    let mut out = Vec::new();
    extend(items, &mut Vec::new(), &mut out);
    out
}

/// Decides whether the order the 3x3 around `center` is decorated in changes the airness of
/// `watch` when the stronghold places, and by how much.
///
/// `terrain` is the carved terrain of the 5x5 chunks around the center, before any decoration.
pub fn analyze<T: FeatureTerrain, H: StructureHook<T>>(
    decorator: &mut Decorator,
    terrain: &T,
    center: ChunkPos,
    watch: &[[i32; 3]],
    hook: &mut H,
) -> Analysis {
    let around = neighbours(center);
    let mut reference = simulate(decorator, terrain, &around, center, watch, hook);
    let alone = simulate(decorator, terrain, &[], center, watch, hook).outcome;

    // A chunk behaves differently with and without another's writes in front of it, so its
    // footprint is the union over its context: after all of them in either direction, and first.
    let mut reversed = around.clone();
    reversed.reverse();
    let mut contexts = vec![reversed];
    contexts.extend(around.iter().map(|&chunk| vec![chunk]));
    for order in contexts {
        let other = simulate(decorator, terrain, &order, center, watch, hook);
        for (key, footprint) in other.footprints {
            let merged = reference.footprints.entry(key).or_default();
            merged.reads.extend(footprint.reads);
            merged.writes.extend(footprint.writes);
            merged.opaque.extend(footprint.opaque);
        }
    }

    let component_of = |with_opaque: bool| {
        let mut component = vec![center];
        let mut frontier = vec![center];
        while let Some(next) = frontier.pop() {
            let footprint = &reference.footprints[&(next.x, next.z)];
            for &other in &around {
                if component.contains(&other) {
                    continue;
                }
                let theirs = &reference.footprints[&(other.x, other.z)];
                let linked = if next == center {
                    intersects(&theirs.writes, &footprint.reads)
                        || (with_opaque && intersects(&theirs.opaque, &footprint.reads))
                } else {
                    intersects(&footprint.writes, &theirs.reads)
                        || intersects(&theirs.writes, &footprint.reads)
                        || intersects(&footprint.writes, &theirs.writes)
                        || (with_opaque && opaque_conflict(footprint, theirs))
                };
                if linked {
                    component.push(other);
                    frontier.push(other);
                }
            }
        }
        component
    };
    let component = component_of(true);
    let feature_conflicts: Vec<ChunkPos> = component_of(false)
        .into_iter()
        .filter(|&c| c != center)
        .collect();
    let conflicting: Vec<ChunkPos> = component.iter().copied().filter(|&c| c != center).collect();

    let unmodelled = component.iter().enumerate().any(|(i, &a)| {
        component[i + 1..].iter().any(|&b| {
            opaque_conflict(
                &reference.footprints[&(a.x, a.z)],
                &reference.footprints[&(b.x, b.z)],
            )
        })
    });
    let verdict = if conflicting.is_empty() {
        Verdict::Deterministic {
            outcome: alone.clone(),
        }
    } else {
        let mut outcomes: Vec<Outcome> = Vec::new();
        if feature_conflicts.len() <= MAX_ENUMERATED {
            for order in ordered_subsets(&feature_conflicts) {
                let outcome = simulate(decorator, terrain, &order, center, watch, hook).outcome;
                if !outcomes.contains(&outcome) {
                    outcomes.push(outcome);
                }
            }
        }
        if outcomes.len() == 1 && !unmodelled {
            Verdict::Deterministic {
                outcome: outcomes.remove(0),
            }
        } else {
            Verdict::OrderDependent {
                chunks: conflicting.clone(),
                outcomes,
                unmodelled,
            }
        }
    };
    Analysis {
        verdict,
        conflicting,
        feature_conflicts,
        unported: reference.unported,
        alone,
    }
}

/// What the mineshafts decorating a chunk leave at some cells, for each way earlier chunks could
/// have given their spider spawners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpiderOrder {
    /// The spider corridors (start chunk, piece index) the chunk's mineshafts place.
    pub corridors: Vec<(ChunkPos, usize)>,
    /// The distinct states of the watched cells: for each, whether it is air and what the
    /// mineshafts wrote there.
    pub outcomes: Vec<Vec<(bool, Option<Placed>)>>,
    /// More corridors than are enumerated: only none-placed and all-placed were tried.
    pub truncated: bool,
}

impl SpiderOrder {
    /// Whether the generation order of the neighbouring chunks changes the watched cells.
    pub fn is_order_dependent(&self) -> bool {
        self.outcomes.len() > 1
    }
}

/// The largest number of spider corridors whose placed-or-not combinations are enumerated.
pub const MAX_SPIDER_CORRIDORS: usize = 6;

/// Decorates `chunk` with mineshafts under every combination of spider corridors an earlier chunk
/// might already have given their spawner, and returns what `watch` holds in each.
///
/// A corridor places its spawner in the first chunk decorated that has room for it and skips the
/// spawner draw afterwards, so the rest of the chunk's mineshaft draws shift too.
pub fn spider_order<T: Terrain>(
    mineshafts: &mut Mineshafts,
    chunk: ChunkPos,
    terrain: &T,
    surface: &mut dyn FnMut(i32, i32) -> i32,
    watch: &[[i32; 3]],
) -> SpiderOrder {
    let none = HashSet::new();
    let base = mineshafts.decorate(chunk, terrain, surface, &none);
    let mut corridors = base.spider_corridors;
    corridors.sort_by_key(|&(start, index)| (start.x, start.z, index));
    let truncated = corridors.len() > MAX_SPIDER_CORRIDORS;
    let mut sets: Vec<HashSet<(ChunkPos, usize)>> = Vec::new();
    if truncated {
        sets.push(HashSet::new());
        sets.push(corridors.iter().copied().collect());
    } else {
        for mask in 0..1_usize << corridors.len() {
            sets.push(
                corridors
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask >> i & 1 == 1)
                    .map(|(_, &corridor)| corridor)
                    .collect(),
            );
        }
    }
    let mut outcomes: Vec<Vec<(bool, Option<Placed>)>> = Vec::new();
    for placed in sets {
        let writes = mineshafts.decorate(chunk, terrain, surface, &placed);
        let outcome: Vec<(bool, Option<Placed>)> = watch
            .iter()
            .map(|&pos| (writes.is_air(terrain, pos), writes.get(pos)))
            .collect();
        if !outcomes.contains(&outcome) {
            outcomes.push(outcome);
        }
    }
    SpiderOrder {
        corridors,
        outcomes,
        truncated,
    }
}
