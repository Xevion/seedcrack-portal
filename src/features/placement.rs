//! Placed features: the placement modifiers, run lazily so every position's draws interleave with
//! the feature's own, as the game's stream pipeline does.

use serde_json::Value;

use super::blocks::XFlags;
use super::random::FeatureRandom;
use super::region::{FeatureTerrain, MAX_Y, MIN_Y, Region};

/// An `IntProvider`, for the shapes the modifiers use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntProvider {
    Constant(i32),
    Uniform(i32, i32),
}

impl IntProvider {
    pub fn parse(value: &Value) -> Option<Self> {
        if let Some(constant) = value.as_i64() {
            return Some(Self::Constant(i32::try_from(constant).ok()?));
        }
        match value["type"].as_str()?.trim_start_matches("minecraft:") {
            "constant" => Some(Self::Constant(
                i32::try_from(value["value"].as_i64()?).ok()?,
            )),
            "uniform" => Some(Self::Uniform(
                i32::try_from(value["min_inclusive"].as_i64()?).ok()?,
                i32::try_from(value["max_inclusive"].as_i64()?).ok()?,
            )),
            _ => None,
        }
    }

    pub fn sample(&self, random: &mut FeatureRandom) -> i32 {
        match *self {
            Self::Constant(value) => value,
            Self::Uniform(min, max) => random.between_inclusive(min, max),
        }
    }

    pub const fn max_value(&self) -> i32 {
        match *self {
            Self::Constant(value) => value,
            Self::Uniform(_, max) => max,
        }
    }
}

/// `VerticalAnchor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
}

impl Anchor {
    fn parse(value: &Value) -> Option<Self> {
        let int = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
        };
        int("absolute")
            .map(Self::Absolute)
            .or_else(|| int("above_bottom").map(Self::AboveBottom))
            .or_else(|| int("below_top").map(Self::BelowTop))
    }

    /// `resolveY` over the overworld's generation bounds.
    const fn resolve(self) -> i32 {
        match self {
            Self::Absolute(y) => y,
            Self::AboveBottom(offset) => MIN_Y + offset,
            Self::BelowTop(offset) => MAX_Y - offset,
        }
    }
}

/// `HeightProvider`, for the uniform shape the underground features use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeightProvider {
    Uniform(Anchor, Anchor),
}

impl HeightProvider {
    fn parse(value: &Value) -> Option<Self> {
        match value["type"].as_str()?.trim_start_matches("minecraft:") {
            "uniform" => Some(Self::Uniform(
                Anchor::parse(&value["min_inclusive"])?,
                Anchor::parse(&value["max_inclusive"])?,
            )),
            _ => None,
        }
    }

    fn sample(self, random: &mut FeatureRandom) -> i32 {
        match self {
            Self::Uniform(min, max) => {
                let (low, high) = (min.resolve(), max.resolve());
                if low > high {
                    low
                } else {
                    random.between_inclusive(low, high)
                }
            }
        }
    }
}

/// The heightmaps placement reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heightmap {
    WorldSurfaceWg,
    OceanFloorWg,
    /// A heightmap the region does not model (the live ones).
    Other,
}

impl Heightmap {
    fn parse(name: &str) -> Self {
        match name {
            "WORLD_SURFACE_WG" => Self::WorldSurfaceWg,
            "OCEAN_FLOOR_WG" => Self::OceanFloorWg,
            _ => Self::Other,
        }
    }
}

/// A `BlockPredicate`, for the shapes `environment_scan` uses.
#[derive(Debug, Clone, PartialEq)]
pub enum Predicate {
    AllOf(Vec<Self>),
    Not(Box<Self>),
    /// `matching_blocks` of exactly `minecraft:air`.
    MatchesPlainAir,
    InsideWorldBounds([i32; 3]),
    AlwaysTrue,
}

impl Predicate {
    fn parse(value: &Value) -> Option<Self> {
        match value["type"].as_str()?.trim_start_matches("minecraft:") {
            "all_of" => Some(Self::AllOf(
                value["predicates"]
                    .as_array()?
                    .iter()
                    .map(Self::parse)
                    .collect::<Option<_>>()?,
            )),
            "not" => Some(Self::Not(Box::new(Self::parse(&value["predicate"])?))),
            "matching_blocks" => {
                (value["blocks"].as_str()? == "minecraft:air").then_some(Self::MatchesPlainAir)
            }
            "inside_world_bounds" => {
                let offset = value["offset"].as_array()?;
                Some(Self::InsideWorldBounds([
                    i32::try_from(offset.first()?.as_i64()?).ok()?,
                    i32::try_from(offset.get(1)?.as_i64()?).ok()?,
                    i32::try_from(offset.get(2)?.as_i64()?).ok()?,
                ]))
            }
            "true" => Some(Self::AlwaysTrue),
            _ => None,
        }
    }

    fn test<T: FeatureTerrain>(&self, region: &Region<'_, T>, [x, y, z]: [i32; 3]) -> bool {
        match self {
            Self::AllOf(all) => all.iter().all(|p| p.test(region, [x, y, z])),
            Self::Not(inner) => !inner.test(region, [x, y, z]),
            Self::MatchesPlainAir => region.block(x, y, z).has(XFlags::PLAIN_AIR),
            Self::InsideWorldBounds([dx, dy, dz]) => {
                let y = y + dy;
                let _ = (dx, dz);
                (MIN_Y..=MAX_Y).contains(&y)
            }
            Self::AlwaysTrue => true,
        }
    }
}

/// One placement modifier.
#[derive(Debug, Clone, PartialEq)]
pub enum Modifier {
    Count(IntProvider),
    Rarity(i32),
    InSquare,
    HeightRange(HeightProvider),
    EnvironmentScan {
        down: bool,
        target: Predicate,
        allowed: Predicate,
        max_steps: i32,
    },
    SurfaceRelativeThreshold {
        heightmap: Heightmap,
        min: i64,
        max: i64,
    },
    Heightmap(Heightmap),
    Biome,
    RandomOffset {
        xz: IntProvider,
        y: IntProvider,
    },
}

impl Modifier {
    pub fn parse(value: &Value) -> Option<Self> {
        let kind = value["type"].as_str()?.trim_start_matches("minecraft:");
        let int = |key: &str| value.get(key).and_then(Value::as_i64);
        Some(match kind {
            "count" => Self::Count(IntProvider::parse(&value["count"])?),
            "rarity_filter" => Self::Rarity(i32::try_from(int("chance")?).ok()?),
            "in_square" => Self::InSquare,
            "height_range" => Self::HeightRange(HeightProvider::parse(&value["height"])?),
            "environment_scan" => Self::EnvironmentScan {
                down: match value["direction_of_search"].as_str()? {
                    "down" => true,
                    "up" => false,
                    _ => return None,
                },
                target: Predicate::parse(&value["target_condition"])?,
                allowed: value
                    .get("allowed_search_condition")
                    .map_or(Some(Predicate::AlwaysTrue), Predicate::parse)?,
                max_steps: i32::try_from(int("max_steps")?).ok()?,
            },
            "surface_relative_threshold_filter" => Self::SurfaceRelativeThreshold {
                heightmap: Heightmap::parse(value["heightmap"].as_str()?),
                min: int("min_inclusive").unwrap_or_else(|| i64::from(i32::MIN)),
                max: int("max_inclusive").unwrap_or_else(|| i64::from(i32::MAX)),
            },
            "heightmap" => Self::Heightmap(Heightmap::parse(value["heightmap"].as_str()?)),
            "biome" => Self::Biome,
            "random_offset" => Self::RandomOffset {
                xz: IntProvider::parse(&value["xz_spread"])?,
                y: IntProvider::parse(&value["y_spread"])?,
            },
            _ => return None,
        })
    }

    /// Whether the modifier's outcome depends on neither terrain nor biome: the positions it
    /// yields come from the random alone.
    pub const fn terrain_free(&self) -> bool {
        matches!(
            self,
            Self::Count(_)
                | Self::Rarity(_)
                | Self::InSquare
                | Self::HeightRange(_)
                | Self::RandomOffset { .. }
        )
    }
}

/// What the placement pipeline needs from the world besides the region.
pub trait PlacementEnv {
    /// `BiomeFilter`: whether the biome at the position lists the feature.
    fn biome_has_feature(&mut self, pos: [i32; 3]) -> bool;
}

/// What happens at each position the modifiers produce.
pub type Place<'a, T> = dyn FnMut(&mut Region<'_, T>, &mut FeatureRandom, [i32; 3]) -> bool + 'a;

/// Runs `modifiers` from `pos`, calling `place` for each position that comes out, in the order
/// the game's lazy stream visits them.
pub fn run<T: FeatureTerrain, E: PlacementEnv>(
    modifiers: &[Modifier],
    pos: [i32; 3],
    random: &mut FeatureRandom,
    region: &mut Region<'_, T>,
    env: &mut E,
    place: &mut Place<'_, T>,
) -> bool {
    let Some((first, rest)) = modifiers.split_first() else {
        return place(region, random, pos);
    };
    let [x, y, z] = pos;
    let mut placed = false;
    match first {
        Modifier::Count(count) => {
            for _ in 0..count.sample(random) {
                placed |= run(rest, pos, random, region, env, place);
            }
        }
        Modifier::Rarity(chance) => {
            if random.next_float() < 1.0 / *chance as f32 {
                placed |= run(rest, pos, random, region, env, place);
            }
        }
        Modifier::InSquare => {
            let nx = random.next_int(16) + x;
            let nz = random.next_int(16) + z;
            placed |= run(rest, [nx, y, nz], random, region, env, place);
        }
        Modifier::HeightRange(height) => {
            let ny = height.sample(random);
            placed |= run(rest, [x, ny, z], random, region, env, place);
        }
        Modifier::RandomOffset { xz, y: y_spread } => {
            let nx = x + xz.sample(random);
            let ny = y + y_spread.sample(random);
            let nz = z + xz.sample(random);
            placed |= run(rest, [nx, ny, nz], random, region, env, place);
        }
        Modifier::EnvironmentScan {
            down,
            target,
            allowed,
            max_steps,
        } => {
            if let Some(found) = scan(region, [x, y, z], *down, target, allowed, *max_steps) {
                placed |= run(rest, found, random, region, env, place);
            }
        }
        Modifier::SurfaceRelativeThreshold {
            heightmap,
            min,
            max,
        } => {
            let height = i64::from(match heightmap {
                Heightmap::WorldSurfaceWg => region.world_surface_wg(x, z),
                Heightmap::OceanFloorWg => region.ocean_floor_wg(x, z),
                Heightmap::Other => return false,
            });
            if height + min <= i64::from(y) && i64::from(y) <= height + max {
                placed |= run(rest, pos, random, region, env, place);
            }
        }
        Modifier::Heightmap(heightmap) => {
            let height = match heightmap {
                Heightmap::WorldSurfaceWg => region.world_surface_wg(x, z),
                Heightmap::OceanFloorWg => region.ocean_floor_wg(x, z),
                Heightmap::Other => return false,
            };
            if height > MIN_Y {
                placed |= run(rest, [x, height, z], random, region, env, place);
            }
        }
        Modifier::Biome => {
            if env.biome_has_feature(pos) {
                placed |= run(rest, pos, random, region, env, place);
            }
        }
    }
    placed
}

/// `EnvironmentScanPlacement.getPositions`.
fn scan<T: FeatureTerrain>(
    region: &Region<'_, T>,
    start: [i32; 3],
    down: bool,
    target: &Predicate,
    allowed: &Predicate,
    max_steps: i32,
) -> Option<[i32; 3]> {
    let mut pos = start;
    if !allowed.test(region, pos) {
        return None;
    }
    for _ in 0..max_steps {
        if target.test(region, pos) {
            return Some(pos);
        }
        pos[1] += if down { -1 } else { 1 };
        if !(MIN_Y..=MAX_Y).contains(&pos[1]) {
            return None;
        }
        if !allowed.test(region, pos) {
            break;
        }
    }
    target.test(region, pos).then_some(pos)
}
