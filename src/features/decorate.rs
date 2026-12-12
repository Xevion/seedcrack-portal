//! `ChunkGenerator.applyBiomeDecoration`: which placed features a chunk attempts and in what
//! order, and the runner for the features that are ported.

use std::collections::{BTreeSet, HashMap};

use super::data::FeatureData;
use super::geode::GeodeConfig;
use super::lake::LakeConfig;
use super::large_dripstone::LargeDripstoneConfig;
use super::monster_room;
use super::placement::{self, Heightmap, Modifier, PlacementEnv};
use super::random::FeatureRandom;
use super::region::{FeatureTerrain, Region};
use crate::biome::{ClimateSampler, DataError, OverworldBiomes};
use crate::stronghold::ChunkPos;
use crate::structures::zoom::Biomes;

/// What a placed feature does once its position is chosen.
#[derive(Debug, Clone)]
pub enum Kind {
    Geode(Box<GeodeConfig>),
    Lake(Box<LakeConfig>),
    LargeDripstone(Box<LargeDripstoneConfig>),
    MonsterRoom,
    /// Not ported: its configured feature type, or the modifier that is not understood.
    Unsupported(String),
}

#[derive(Debug, Clone)]
struct Placed {
    modifiers: Vec<Modifier>,
    kind: Kind,
}

/// One feature a chunk attempts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub step: usize,
    pub index: usize,
    pub name: String,
}

/// Decoration of one world seed.
pub struct Decorator {
    world_seed: i64,
    data: &'static FeatureData,
    biomes: Biomes,
    placed: HashMap<String, Option<Placed>>,
    plans: HashMap<(i32, i32), Vec<Planned>>,
}

/// What a chunk's structures write before the features of each step run.
pub trait StructureHook<T: FeatureTerrain> {
    /// Called before each run over a fresh region, so state a structure keeps between the chunks
    /// of one run starts over.
    fn reset(&mut self) {}

    fn before_step(&mut self, chunk: ChunkPos, step: usize, region: &mut Region<'_, T>);

    /// Boxes (`[min, max]`, inclusive) whose cells the chunk's structures may rewrite without
    /// `before_step` writing them. The order analysis treats them as writes of unknown value.
    fn opaque_writes(&mut self, _chunk: ChunkPos) -> Vec<([i32; 3], [i32; 3])> {
        Vec::new()
    }
}

/// A hook that places no structures.
pub struct NoStructures;

impl<T: FeatureTerrain> StructureHook<T> for NoStructures {
    fn before_step(&mut self, _: ChunkPos, _: usize, _: &mut Region<'_, T>) {}
}

/// The features of a decorated chunk the port did not run.
#[derive(Debug, Default)]
pub struct ChunkRun {
    pub unported: Vec<Planned>,
}

struct Env<'a> {
    biomes: &'a mut Biomes,
    data: &'static FeatureData,
    feature: &'a str,
}

impl PlacementEnv for Env<'_> {
    fn biome_has_feature(&mut self, [x, y, z]: [i32; 3]) -> bool {
        let biome = self.biomes.biome_at(x, y, z);
        self.data.biome_has_feature(biome, self.feature)
    }
}

impl Decorator {
    pub fn try_new(world_seed: i64) -> Result<Self, &'static DataError> {
        let data = FeatureData::global()?;
        let sampler = ClimateSampler::try_new(world_seed)?;
        let list = OverworldBiomes::global()?;
        Ok(Self {
            world_seed,
            data,
            biomes: Biomes::new(world_seed, sampler, list),
            placed: HashMap::new(),
            plans: HashMap::new(),
        })
    }

    pub fn data(&self) -> &'static FeatureData {
        self.data
    }

    pub fn biomes(&mut self) -> &mut Biomes {
        &mut self.biomes
    }

    /// The distinct biomes stored in the 3x3 chunks around `chunk`, in any section.
    pub fn nearby_biomes(&mut self, chunk: ChunkPos) -> BTreeSet<&'static str> {
        let mut set = BTreeSet::new();
        for qx in (chunk.x - 1) * 4..(chunk.x + 2) * 4 {
            for qz in (chunk.z - 1) * 4..(chunk.z + 2) * 4 {
                for qy in -16..=79 {
                    set.insert(self.biomes.stored_biome(qx, qy, qz));
                }
            }
        }
        set
    }

    /// The features the chunk attempts, in the game's order, over the first `steps` steps.
    pub fn plan(&mut self, chunk: ChunkPos, steps: usize) -> Vec<Planned> {
        let key = (chunk.x, chunk.z);
        if !self.plans.contains_key(&key) {
            let biomes = self.nearby_biomes(chunk);
            let data = self.data;
            let mut plan = Vec::new();
            for step in 0..data.steps.len() {
                for index in data.step_indices(biomes.iter().copied(), step) {
                    plan.push(Planned {
                        step,
                        index,
                        name: data.steps[step].features[index].clone(),
                    });
                }
            }
            self.plans.insert(key, plan);
        }
        self.plans[&key]
            .iter()
            .filter(|planned| planned.step < steps)
            .cloned()
            .collect()
    }

    /// Decorates `chunk` through step `last_step` (inclusive): the hook's structures before each
    /// step, then the ported features of that step in the game's order.
    pub fn decorate_chunk<T: FeatureTerrain, H: StructureHook<T>>(
        &mut self,
        region: &mut Region<'_, T>,
        chunk: ChunkPos,
        last_step: usize,
        hook: &mut H,
    ) -> ChunkRun {
        let plan = self.plan(chunk, last_step + 1);
        let mut run = ChunkRun::default();
        region.set_center(chunk);
        for step in 0..=last_step {
            region.set_center(chunk);
            hook.before_step(chunk, step, region);
            for planned in plan.iter().filter(|planned| planned.step == step) {
                if self.run_feature(region, chunk, planned).is_none() {
                    run.unported.push(planned.clone());
                }
            }
        }
        run
    }

    /// `FeatureRandom` seeding for the chunk: the decoration seed.
    pub fn decoration_seed(&self, chunk: ChunkPos) -> i64 {
        FeatureRandom::decoration_seed(self.world_seed, chunk.x * 16, chunk.z * 16)
    }

    fn placed(&mut self, name: &str) -> Option<&Placed> {
        if !self.placed.contains_key(name) {
            let parsed = parse_placed(self.data, name);
            self.placed.insert(name.to_owned(), parsed);
        }
        self.placed[name].as_ref()
    }

    /// Whether the port runs this placed feature.
    pub fn supports(&mut self, name: &str) -> bool {
        self.placed(name)
            .is_some_and(|placed| !matches!(placed.kind, Kind::Unsupported(_)))
    }

    /// Runs one placed feature of `chunk` over the region; `None` when it is not ported.
    ///
    /// The call is opened on the region, so writes carry its step, index and name.
    pub fn run_feature<T: FeatureTerrain>(
        &mut self,
        region: &mut Region<'_, T>,
        chunk: ChunkPos,
        planned: &Planned,
    ) -> Option<bool> {
        let placed = self.placed(&planned.name)?.clone();
        if matches!(placed.kind, Kind::Unsupported(_)) {
            return None;
        }
        let decoration_seed = self.decoration_seed(chunk);
        let mut random =
            FeatureRandom::for_feature(decoration_seed, planned.index as i32, planned.step as i32);
        region.set_center(chunk);
        region.begin_call(planned.step as i32, planned.index as i32, &planned.name);
        let world_seed = self.world_seed;
        let mut env = Env {
            biomes: &mut self.biomes,
            data: self.data,
            feature: &planned.name,
        };
        let origin = [chunk.x * 16, -64, chunk.z * 16];
        let kind = placed.kind;
        let mut place =
            |region: &mut Region<'_, T>, random: &mut FeatureRandom, pos: [i32; 3]| match &kind {
                Kind::Geode(config) => config.place(region, random, pos, world_seed),
                Kind::Lake(config) => config.place(region, random, pos),
                Kind::LargeDripstone(config) => config.place(region, random, pos),
                Kind::MonsterRoom => monster_room::place(region, random, pos),
                Kind::Unsupported(_) => false,
            };
        Some(placement::run(
            &placed.modifiers,
            origin,
            &mut random,
            region,
            &mut env,
            &mut place,
        ))
    }
}

/// Reads a placed feature's definition; `None` when the jar lacks it.
fn parse_placed(data: &FeatureData, name: &str) -> Option<Placed> {
    let json = data.placed(name)?;
    let mut modifiers = Vec::new();
    let mut unsupported = None;
    for modifier in json["placement"].as_array()? {
        match Modifier::parse(modifier) {
            Some(Modifier::Heightmap(Heightmap::Other)) => {
                unsupported = Some("live heightmap".to_owned());
            }
            Some(Modifier::SurfaceRelativeThreshold {
                heightmap: Heightmap::Other,
                ..
            }) => unsupported = Some("live heightmap".to_owned()),
            Some(parsed) => modifiers.push(parsed),
            None => {
                unsupported = Some(format!(
                    "modifier {}",
                    modifier["type"].as_str().unwrap_or("?")
                ));
            }
        }
    }
    let configured_name = json["feature"].as_str()?;
    let configured = data.configured(configured_name)?;
    let kind = match configured["type"]
        .as_str()?
        .trim_start_matches("minecraft:")
    {
        "geode" => GeodeConfig::parse(&configured["config"]).map(|c| Kind::Geode(Box::new(c))),
        "lake" => LakeConfig::parse(&configured["config"]).map(|c| Kind::Lake(Box::new(c))),
        "large_dripstone" => LargeDripstoneConfig::parse(&configured["config"])
            .map(|c| Kind::LargeDripstone(Box::new(c))),
        "monster_room" => Some(Kind::MonsterRoom),
        _ => None,
    };
    let kind = match (kind, unsupported) {
        (Some(kind), None) => kind,
        (_, Some(why)) => Kind::Unsupported(why),
        (None, None) => Kind::Unsupported(configured["type"].as_str()?.to_owned()),
    };
    Some(Placed { modifiers, kind })
}
