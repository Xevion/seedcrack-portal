//! Jigsaw structures: trial chambers and ancient cities (`JigsawStructure`, `JigsawPlacement`).
//!
//! A jigsaw structure's start is placed from the start chunk's large-feature seed alone, so
//! pieces, junctions and bounding boxes do not depend on terrain. Both structures here use only
//! rigid pool elements, so no heightmap is ever read. Template pools, processor lists and
//! structure templates (NBT) are read from the local Minecraft jar at runtime; nothing of them
//! is stored in this repository.
//!
//! The free-space `VoxelShape` of the game is modelled as an outer box minus the boxes placed so
//! far. The game tests a child shrunk by a quarter block against that shape, which for integer
//! boxes is the same as lying inside the outer box and not intersecting a removed one.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use snafu::ResultExt;
use zip::ZipArchive;

use super::data::{RandomSpread, expand_tag, parse_placement, stem};
use super::mineshaft::{LongSet, chunk_from_key, chunk_key, is_structure_chunk};
use super::nbt::{Nbt, parse_gzip};
use super::zoom::Biomes;
use super::{BoundingBox, Direction};
use crate::biome::data::{DataError, candidate_jars, data_error, malformed, strip_namespace};
use crate::biome::{ClimateSampler, OverworldBiomes};
use crate::carver::{Adaptation, TerrainPiece};
use crate::rng::LegacyRandom;
use crate::stronghold::{ChunkPos, calculate_large_feature_seed};

const WORLD_MIN_Y: i32 = -64;
const WORLD_MAX_Y: i32 = 319;
/// Chunks around a chunk whose starts reference it (`createReferences`).
const REFERENCE_RADIUS: i32 = 8;
/// `Beardifier.BEARD_KERNEL_RADIUS`: pieces this close to a chunk shape its terrain.
const BEARD_RADIUS: i32 = 12;

const POOL_DIR: &str = "data/minecraft/worldgen/template_pool/";
const PROCESSOR_DIR: &str = "data/minecraft/worldgen/processor_list/";
const STRUCTURE_DIR: &str = "data/minecraft/worldgen/structure/";
const SET_DIR: &str = "data/minecraft/worldgen/structure_set/";
const TEMPLATE_DIR: &str = "data/minecraft/structure/";
const BIOME_TAG_DIR: &str = "data/minecraft/tags/worldgen/biome/";
const BLOCK_TAG_DIR: &str = "data/minecraft/tags/block/";

/// `GenerationStep.Decoration` names in declaration order.
const STEPS: [&str; 11] = [
    "raw_generation",
    "lakes",
    "local_modifications",
    "underground_structures",
    "surface_structures",
    "strongholds",
    "underground_ores",
    "underground_decoration",
    "fluid_springs",
    "vegetal_decoration",
    "top_layer_modification",
];

/// The pool-based structures this module generates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    TrialChambers,
    AncientCity,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::TrialChambers, Self::AncientCity];

    /// The structure's registry name without namespace.
    pub const fn structure_name(self) -> &'static str {
        match self {
            Self::TrialChambers => "trial_chambers",
            Self::AncientCity => "ancient_city",
        }
    }

    const fn set_name(self) -> &'static str {
        match self {
            Self::TrialChambers => "trial_chambers",
            Self::AncientCity => "ancient_cities",
        }
    }

    const fn pool_prefix(self) -> &'static str {
        match self {
            Self::TrialChambers => "trial_chambers/",
            Self::AncientCity => "ancient_city/",
        }
    }
}

/// `net.minecraft.world.level.block.Rotation`, in the game's declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rotation {
    None,
    Clockwise90,
    Clockwise180,
    CounterClockwise90,
}

impl Rotation {
    pub const ALL: [Self; 4] = [
        Self::None,
        Self::Clockwise90,
        Self::Clockwise180,
        Self::CounterClockwise90,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Clockwise90 => "clockwise_90",
            Self::Clockwise180 => "180",
            Self::CounterClockwise90 => "counterclockwise_90",
        }
    }

    /// `Rotation.rotate(Direction)`.
    pub const fn rotate(self, direction: Direction) -> Direction {
        if matches!(direction, Direction::Up | Direction::Down) {
            return direction;
        }
        match self {
            Self::None => direction,
            Self::Clockwise90 => match direction {
                Direction::North => Direction::East,
                Direction::East => Direction::South,
                Direction::South => Direction::West,
                _ => Direction::North,
            },
            Self::Clockwise180 => direction.opposite(),
            Self::CounterClockwise90 => match direction {
                Direction::North => Direction::West,
                Direction::West => Direction::South,
                Direction::South => Direction::East,
                _ => Direction::North,
            },
        }
    }

    /// `StructureTemplate.transform` about the origin, without mirroring.
    pub const fn transform(self, [x, y, z]: [i32; 3]) -> [i32; 3] {
        match self {
            Self::None => [x, y, z],
            Self::Clockwise90 => [-z, y, x],
            Self::Clockwise180 => [-x, y, -z],
            Self::CounterClockwise90 => [z, y, -x],
        }
    }
}

/// `StructureTemplatePool.Projection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    Rigid,
    TerrainMatching,
}

/// A jigsaw block as `StructureTemplate.JigsawBlockInfo` holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jigsaw {
    pub pos: [i32; 3],
    pub front: Direction,
    pub top: Direction,
    pub rollable: bool,
    pub name: Arc<str>,
    pub pool: Arc<str>,
    pub target: Arc<str>,
    pub placement_priority: i32,
    pub selection_priority: i32,
}

impl Jigsaw {
    fn rotated(&self, rotation: Rotation, offset: [i32; 3]) -> Self {
        let [x, y, z] = rotation.transform(self.pos);
        Self {
            pos: [x + offset[0], y + offset[1], z + offset[2]],
            front: rotation.rotate(self.front),
            top: rotation.rotate(self.top),
            ..self.clone()
        }
    }

    /// `JigsawBlock.canAttach`.
    fn can_attach(&self, other: &Self) -> bool {
        self.front == other.front.opposite()
            && (self.rollable || self.top == other.top)
            && self.target == other.name
    }
}

/// One block of a template as stored: its palette index, and the replacement state of a jigsaw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateBlock {
    pub pos: [i32; 3],
    pub state: u16,
    /// The jigsaw's `final_state` string, only for jigsaw blocks.
    pub final_state: Option<Arc<str>>,
}

/// A structure template (`StructureTemplate`), reduced to what placement and decoration read.
pub struct Template {
    pub size: [i32; 3],
    /// Block names with namespace, indexed by palette id.
    pub palette: Vec<Arc<str>>,
    pub blocks: Vec<TemplateBlock>,
    jigsaws: Vec<Jigsaw>,
}

impl Template {
    #[expect(
        clippy::too_many_lines,
        reason = "a port of one game routine, kept whole to read next to the Java"
    )]
    fn parse(root: &Nbt) -> Result<Self, DataError> {
        if root.get("palettes").is_some() {
            return Err(malformed("a template with several palettes"));
        }
        let ints = |tag: Option<&Nbt>, what: &str| -> Result<[i32; 3], DataError> {
            let list = tag
                .and_then(Nbt::as_list)
                .ok_or_else(|| malformed(format!("template {what}")))?;
            match list {
                [x, y, z] => Ok([
                    x.as_i32().ok_or_else(|| malformed(what.to_owned()))?,
                    y.as_i32().ok_or_else(|| malformed(what.to_owned()))?,
                    z.as_i32().ok_or_else(|| malformed(what.to_owned()))?,
                ]),
                _ => Err(malformed(format!("template {what}"))),
            }
        };
        let size = ints(root.get("size"), "size")?;
        let mut palette = Vec::new();
        let mut orientations: Vec<Option<(Direction, Direction)>> = Vec::new();
        for entry in root
            .get("palette")
            .and_then(Nbt::as_list)
            .ok_or_else(|| malformed("template palette"))?
        {
            let name = entry
                .get("Name")
                .and_then(Nbt::as_str)
                .ok_or_else(|| malformed("template palette entry"))?;
            palette.push(Arc::<str>::from(name));
            orientations.push(
                entry
                    .get("Properties")
                    .and_then(|properties| properties.get("orientation"))
                    .and_then(Nbt::as_str)
                    .map(parse_orientation)
                    .transpose()?,
            );
        }
        let mut blocks = Vec::new();
        let mut jigsaws = Vec::new();
        for block in root
            .get("blocks")
            .and_then(Nbt::as_list)
            .ok_or_else(|| malformed("template blocks"))?
        {
            let pos = ints(block.get("pos"), "block pos")?;
            let state = block
                .get("state")
                .and_then(Nbt::as_i32)
                .and_then(|state| u16::try_from(state).ok())
                .filter(|&state| usize::from(state) < palette.len())
                .ok_or_else(|| malformed("template block state"))?;
            let mut final_state = None;
            if &*palette[usize::from(state)] == "minecraft:jigsaw" {
                let nbt = block
                    .get("nbt")
                    .ok_or_else(|| malformed("jigsaw block without nbt"))?;
                let (front, top) = orientations[usize::from(state)]
                    .ok_or_else(|| malformed("jigsaw block without orientation"))?;
                let text = |key: &str, default: &str| {
                    Arc::<str>::from(strip_namespace(
                        nbt.get(key).and_then(Nbt::as_str).unwrap_or(default),
                    ))
                };
                let rollable = match nbt.get("joint").and_then(Nbt::as_str) {
                    Some("rollable") => true,
                    Some("aligned") => false,
                    // `getDefaultJointType`: horizontal fronts align, vertical ones roll.
                    _ => matches!(front, Direction::Up | Direction::Down),
                };
                final_state = Some(Arc::<str>::from(
                    nbt.get("final_state")
                        .and_then(Nbt::as_str)
                        .unwrap_or("minecraft:air"),
                ));
                jigsaws.push(Jigsaw {
                    pos,
                    front,
                    top,
                    rollable,
                    name: text("name", "empty"),
                    pool: text("pool", "empty"),
                    target: text("target", "empty"),
                    placement_priority: nbt
                        .get("placement_priority")
                        .and_then(Nbt::as_i32)
                        .unwrap_or(0),
                    selection_priority: nbt
                        .get("selection_priority")
                        .and_then(Nbt::as_i32)
                        .unwrap_or(0),
                });
            }
            blocks.push(TemplateBlock {
                pos,
                state,
                final_state,
            });
        }
        // Blocks with nbt come last in the palette, sorted by y, then x, then z.
        jigsaws.sort_by_key(|jigsaw: &Jigsaw| (jigsaw.pos[1], jigsaw.pos[0], jigsaw.pos[2]));
        Ok(Self {
            size,
            palette,
            blocks,
            jigsaws,
        })
    }

    /// `StructureTemplate.getBoundingBox` for a rotation about the origin, moved to `pos`.
    fn bounding_box(&self, pos: [i32; 3], rotation: Rotation) -> BoundingBox {
        let a = rotation.transform([0, 0, 0]);
        let b = rotation.transform([self.size[0] - 1, self.size[1] - 1, self.size[2] - 1]);
        BoundingBox::new(
            a[0].min(b[0]) + pos[0],
            a[1].min(b[1]) + pos[1],
            a[2].min(b[2]) + pos[2],
            a[0].max(b[0]) + pos[0],
            a[1].max(b[1]) + pos[1],
            a[2].max(b[2]) + pos[2],
        )
    }
}

fn parse_orientation(text: &str) -> Result<(Direction, Direction), DataError> {
    let direction = |name: &str| {
        Direction::ALL
            .into_iter()
            .find(|direction| direction.name() == name)
    };
    text.split_once('_')
        .and_then(|(front, top)| Some((direction(front)?, direction(top)?)))
        .ok_or_else(|| malformed(format!("jigsaw orientation {text}")))
}

/// A processor of a structure's template, reduced to what decides which cells are written.
#[derive(Debug, Clone, PartialEq)]
pub enum Processor {
    /// `RuleProcessor`: each rule matches a template block by name (`probability` below 1 is a
    /// `random_block_match`) and replaces it. Only `always_true` location predicates exist here.
    Rule(Vec<Rule>),
    /// `ProtectedBlockProcessor`: skips cells whose existing block is in the tag.
    Protected { tag: String },
    /// Anything else; reading it is fine, decorating a piece that has it is not.
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// The input block name without namespace; `None` for `always_true`.
    pub input: Option<String>,
    /// `random_block_match`'s probability.
    pub probability: Option<f32>,
    /// The output block name with namespace.
    pub output: Arc<str>,
}

/// What a pool element is.
pub enum ElementKind {
    Single {
        location: String,
        template: Arc<Template>,
        processors: Arc<[Processor]>,
    },
    List(Vec<Arc<Element>>),
    Feature,
    Empty,
}

/// A `StructurePoolElement`.
pub struct Element {
    pub kind: ElementKind,
    pub projection: Projection,
}

impl Element {
    pub const fn is_empty(&self) -> bool {
        matches!(self.kind, ElementKind::Empty)
    }

    /// The element's template, `Single` only.
    pub fn template_name(&self) -> String {
        match &self.kind {
            ElementKind::Single { location, .. } => location.clone(),
            ElementKind::List(items) => format!(
                "list[{}]",
                items
                    .iter()
                    .map(|item| item.template_name())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            ElementKind::Feature => "feature".to_owned(),
            ElementKind::Empty => "empty".to_owned(),
        }
    }

    /// `StructurePoolElement.getSize`.
    fn size(&self, rotation: Rotation) -> [i32; 3] {
        match &self.kind {
            ElementKind::Single { template, .. } => match rotation {
                Rotation::Clockwise90 | Rotation::CounterClockwise90 => {
                    [template.size[2], template.size[1], template.size[0]]
                }
                _ => template.size,
            },
            ElementKind::List(items) => items.iter().fold([0; 3], |acc, item| {
                let size = item.size(rotation);
                [
                    acc[0].max(size[0]),
                    acc[1].max(size[1]),
                    acc[2].max(size[2]),
                ]
            }),
            ElementKind::Feature | ElementKind::Empty => [0; 3],
        }
    }

    /// `getBoundingBox`; callers never ask an empty element.
    fn bounding_box(&self, pos: [i32; 3], rotation: Rotation) -> BoundingBox {
        match &self.kind {
            ElementKind::Single { template, .. } => template.bounding_box(pos, rotation),
            ElementKind::List(items) => items
                .iter()
                .filter(|item| !item.is_empty())
                .map(|item| item.bounding_box(pos, rotation))
                .reduce(|a, b| a.union(&b))
                .unwrap_or_else(|| {
                    BoundingBox::new(pos[0], pos[1], pos[2], pos[0], pos[1], pos[2])
                }),
            ElementKind::Feature | ElementKind::Empty => {
                let size = self.size(rotation);
                BoundingBox::new(
                    pos[0],
                    pos[1],
                    pos[2],
                    pos[0] + size[0],
                    pos[1] + size[1],
                    pos[2] + size[2],
                )
            }
        }
    }

    /// `getShuffledJigsawBlocks`: the template's jigsaws rotated and moved to `pos`, shuffled,
    /// then stably sorted with the highest selection priority first.
    fn shuffled_jigsaws(
        &self,
        pos: [i32; 3],
        rotation: Rotation,
        rng: &mut LegacyRandom,
    ) -> Vec<Jigsaw> {
        match &self.kind {
            ElementKind::Single { template, .. } => {
                let mut list: Vec<Jigsaw> = template
                    .jigsaws
                    .iter()
                    .map(|jigsaw| jigsaw.rotated(rotation, pos))
                    .collect();
                shuffle(&mut list, rng);
                list.sort_by_key(|jigsaw| std::cmp::Reverse(jigsaw.selection_priority));
                list
            }
            ElementKind::List(items) => items[0].shuffled_jigsaws(pos, rotation, rng),
            ElementKind::Feature => vec![Jigsaw {
                pos,
                front: Direction::Down,
                top: Direction::South,
                rollable: true,
                name: Arc::from("bottom"),
                pool: Arc::from("empty"),
                target: Arc::from("empty"),
                placement_priority: 0,
                selection_priority: 0,
            }],
            ElementKind::Empty => Vec::new(),
        }
    }
}

/// `Util.shuffle`.
fn shuffle<T>(list: &mut [T], rng: &mut LegacyRandom) {
    for j in (2..=list.len()).rev() {
        let k = rng.next_int_bounded(j as i32) as usize;
        list.swap(j - 1, k);
    }
}

/// `StructureTemplatePool`, with each element repeated by its weight as the game stores them.
pub struct Pool {
    pub name: String,
    templates: Vec<Arc<Element>>,
    fallback: String,
}

impl Pool {
    fn size(&self) -> usize {
        self.templates.len()
    }

    /// `getRandomTemplate`.
    fn random_template(&self, rng: &mut LegacyRandom) -> Option<Arc<Element>> {
        if self.templates.is_empty() {
            None
        } else {
            let index = rng.next_int_bounded(self.templates.len() as i32) as usize;
            Some(self.templates[index].clone())
        }
    }

    /// `getShuffledTemplates`.
    fn shuffled_templates(&self, rng: &mut LegacyRandom) -> Vec<Arc<Element>> {
        let mut list = self.templates.clone();
        shuffle(&mut list, rng);
        list
    }
}

/// `PoolAliasBinding`.
#[derive(Debug, Clone, PartialEq)]
enum AliasBinding {
    Direct {
        alias: String,
        target: String,
    },
    Random {
        alias: String,
        targets: Vec<(String, i32)>,
    },
    RandomGroup(Vec<(Vec<Self>, i32)>),
}

impl AliasBinding {
    fn parse(value: &Value) -> Result<Self, DataError> {
        let text = |field: &str| {
            value[field]
                .as_str()
                .map(|name| strip_namespace(name).to_owned())
                .ok_or_else(|| malformed(format!("pool alias {field}")))
        };
        let weight = |value: &Value| {
            value["weight"]
                .as_i64()
                .and_then(|weight| i32::try_from(weight).ok())
                .ok_or_else(|| malformed("pool alias weight"))
        };
        match value["type"].as_str().map(strip_namespace) {
            Some("direct") => Ok(Self::Direct {
                alias: text("alias")?,
                target: text("target")?,
            }),
            Some("random") => Ok(Self::Random {
                alias: text("alias")?,
                targets: value["targets"]
                    .as_array()
                    .ok_or_else(|| malformed("pool alias targets"))?
                    .iter()
                    .map(|entry| {
                        Ok((
                            entry["data"]
                                .as_str()
                                .map(|name| strip_namespace(name).to_owned())
                                .ok_or_else(|| malformed("pool alias target"))?,
                            weight(entry)?,
                        ))
                    })
                    .collect::<Result<_, DataError>>()?,
            }),
            Some("random_group") => Ok(Self::RandomGroup(
                value["groups"]
                    .as_array()
                    .ok_or_else(|| malformed("pool alias groups"))?
                    .iter()
                    .map(|group| {
                        let bindings = group["data"]
                            .as_array()
                            .ok_or_else(|| malformed("pool alias group data"))?
                            .iter()
                            .map(Self::parse)
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok((bindings, weight(group)?))
                    })
                    .collect::<Result<_, DataError>>()?,
            )),
            other => Err(malformed(format!("pool alias type {other:?}"))),
        }
    }

    /// `forEachResolved`.
    fn resolve(&self, rng: &mut LegacyRandom, into: &mut HashMap<String, String>) {
        match self {
            Self::Direct { alias, target } => {
                into.insert(alias.clone(), target.clone());
            }
            Self::Random { alias, targets } => {
                if let Some(target) = pick_weighted(targets, rng) {
                    into.insert(alias.clone(), target.clone());
                }
            }
            Self::RandomGroup(groups) => {
                if let Some(group) = pick_weighted(groups, rng) {
                    for binding in group {
                        binding.resolve(rng, into);
                    }
                }
            }
        }
    }
}

/// `WeightedList.getRandom`.
fn pick_weighted<'a, T>(items: &'a [(T, i32)], rng: &mut LegacyRandom) -> Option<&'a T> {
    let total: i32 = items.iter().map(|(_, weight)| weight).sum();
    if total == 0 {
        return None;
    }
    let mut roll = rng.next_int_bounded(total);
    for (item, weight) in items {
        roll -= weight;
        if roll < 0 {
            return Some(item);
        }
    }
    None
}

/// `Mth.getSeed(x, y, z)`.
pub fn position_seed(x: i32, y: i32, z: i32) -> i64 {
    let mut l = i64::from(x.wrapping_mul(3_129_871))
        ^ i64::from(z).wrapping_mul(116_129_781)
        ^ i64::from(y);
    l = l
        .wrapping_mul(l)
        .wrapping_mul(42_317_861)
        .wrapping_add(l.wrapping_mul(11));
    l >> 16
}

/// `PoolAliasLookup.create`: `RandomSource.create(seed).forkPositional().at(pos)` on the legacy
/// random drives every binding in order.
fn alias_lookup(
    bindings: &[AliasBinding],
    pos: [i32; 3],
    world_seed: i64,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if bindings.is_empty() {
        return map;
    }
    let factory_seed = LegacyRandom::new(world_seed).next_long();
    let mut rng = LegacyRandom::new(position_seed(pos[0], pos[1], pos[2]) ^ factory_seed);
    for binding in bindings {
        binding.resolve(&mut rng, &mut map);
    }
    map
}

/// The start height of a structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartHeight {
    Absolute(i32),
    Uniform { min: i32, max: i32 },
}

impl StartHeight {
    fn parse(value: &Value) -> Result<Self, DataError> {
        let anchor = |value: &Value| {
            value["absolute"]
                .as_i64()
                .and_then(|y| i32::try_from(y).ok())
                .ok_or_else(|| malformed("start height anchor other than absolute"))
        };
        if value.get("absolute").is_some() {
            return Ok(Self::Absolute(anchor(value)?));
        }
        match value["type"].as_str().map(strip_namespace) {
            Some("constant") => Ok(Self::Absolute(anchor(&value["value"])?)),
            Some("uniform") => Ok(Self::Uniform {
                min: anchor(&value["min_inclusive"])?,
                max: anchor(&value["max_inclusive"])?,
            }),
            other => Err(malformed(format!("start height type {other:?}"))),
        }
    }

    fn sample(self, rng: &mut LegacyRandom) -> i32 {
        match self {
            Self::Absolute(y) => y,
            Self::Uniform { min, max } if min > max => min,
            Self::Uniform { min, max } => rng.next_int_bounded(max - min + 1) + min,
        }
    }
}

/// A jigsaw structure's configuration and set placement.
pub struct StructureDef {
    pub kind: Kind,
    pub placement: RandomSpread,
    /// Biome names without namespace the start position must lie in.
    pub biomes: HashSet<String>,
    pub adaptation: Adaptation,
    /// Ordinal of `GenerationStep.Decoration`.
    pub step: i32,
    /// Position in the step's structure list, which orders structures within a chunk's step.
    pub feature_index: i32,
    start_pool: String,
    start_jigsaw: Option<String>,
    max_depth: i32,
    start_height: StartHeight,
    max_horizontal: i32,
    max_vertical: i32,
    padding_bottom: i32,
    padding_top: i32,
    aliases: Vec<AliasBinding>,
}

/// Every jigsaw structure's data, read from one jar.
pub struct JigsawData {
    pub structures: Vec<StructureDef>,
    pools: HashMap<String, Arc<Pool>>,
    /// Block names without namespace that `features_cannot_replace` lists.
    pub protected_blocks: HashSet<String>,
}

impl JigsawData {
    /// The data of the first usable jar (`MC_JAR`, then the loom caches), loaded once.
    pub fn global() -> Result<&'static Self, &'static DataError> {
        static DATA: OnceLock<Result<JigsawData, DataError>> = OnceLock::new();
        DATA.get_or_init(|| {
            let candidates = candidate_jars();
            let mut malformed_why = None;
            for path in &candidates {
                if path.is_file() {
                    match Self::load(path) {
                        Ok(data) => return Ok(data),
                        Err(DataError::Malformed { why }) => malformed_why = Some(why),
                        Err(other) => return Err(other),
                    }
                }
            }
            Err(
                malformed_why.map_or(DataError::NoJar { tried: candidates }, |why| {
                    DataError::Malformed { why }
                }),
            )
        })
        .as_ref()
    }

    pub fn structure(&self, kind: Kind) -> &StructureDef {
        self.structures
            .iter()
            .find(|def| def.kind == kind)
            .unwrap_or_else(|| unreachable!("every kind is loaded"))
    }

    /// Reads one jar; `Malformed` when it lacks the data.
    #[expect(
        clippy::too_many_lines,
        reason = "a port of one game routine, kept whole to read next to the Java"
    )]
    pub fn load(jar: &Path) -> Result<Self, DataError> {
        let file = File::open(jar).context(data_error::Io { path: jar })?;
        let mut archive = ZipArchive::new(file).context(data_error::Zip { path: jar })?;

        let mut json: HashMap<String, Value> = HashMap::new();
        let mut templates: HashMap<String, Vec<u8>> = HashMap::new();
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .context(data_error::Zip { path: jar })?;
            let Ok(name) = entry.name().map(std::borrow::Cow::into_owned) else {
                continue;
            };
            let is_json = Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"));
            let is_nbt = Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("nbt"));
            if is_nbt {
                let wanted = name.strip_prefix(TEMPLATE_DIR).filter(|rest| {
                    Kind::ALL
                        .iter()
                        .any(|kind| rest.starts_with(kind.pool_prefix()))
                });
                if let Some(rest) = wanted {
                    let mut bytes = Vec::new();
                    entry
                        .read_to_end(&mut bytes)
                        .context(data_error::Io { path: jar })?;
                    templates.insert(rest.strip_suffix(".nbt").unwrap_or(rest).to_owned(), bytes);
                }
                continue;
            }
            let wanted = is_json
                && (name.starts_with(STRUCTURE_DIR)
                    || name.starts_with(SET_DIR)
                    || name.starts_with(PROCESSOR_DIR)
                    || name.starts_with(BIOME_TAG_DIR)
                    || name.starts_with(BLOCK_TAG_DIR)
                    || name == format!("{POOL_DIR}empty.json")
                    || Kind::ALL.iter().any(|kind| {
                        name.starts_with(&format!("{POOL_DIR}{}", kind.pool_prefix()))
                    }));
            if !wanted {
                continue;
            }
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .context(data_error::Io { path: jar })?;
            let value: Value =
                serde_json::from_str(&text).context(data_error::Json { entry: &name })?;
            json.insert(name, value);
        }

        let tags = json_under(&json, BIOME_TAG_DIR);
        let mut parsed_templates: HashMap<String, Arc<Template>> = HashMap::new();
        for (name, bytes) in &templates {
            parsed_templates.insert(
                name.clone(),
                Arc::new(Template::parse(&parse_gzip(bytes)?)?),
            );
        }
        let processor_lists = json_under(&json, PROCESSOR_DIR)
            .into_iter()
            .map(|(name, value)| Ok((name, parse_processor_list(&value)?)))
            .collect::<Result<HashMap<_, _>, DataError>>()?;

        let mut pools = HashMap::new();
        for (path, value) in &json {
            if let Some(name) = path.strip_prefix(POOL_DIR) {
                let name = stem(name);
                let pool = parse_pool(&name, value, &parsed_templates, &processor_lists)?;
                pools.insert(name, Arc::new(pool));
            }
        }

        // The registry lists data pack files in path order; each step's list keeps that order.
        let structure_files = json_under(&json, STRUCTURE_DIR);
        let mut names: Vec<&String> = structure_files.keys().collect();
        names.sort();
        let mut per_step: HashMap<&str, Vec<&str>> = HashMap::new();
        for name in names {
            let step = structure_files[name]["step"]
                .as_str()
                .ok_or_else(|| malformed(format!("structure {name} has no step")))?;
            per_step.entry(step).or_default().push(name);
        }

        let mut structures = Vec::new();
        for kind in Kind::ALL {
            structures.push(parse_structure(
                kind,
                &structure_files,
                &json_under(&json, SET_DIR),
                &tags,
                &per_step,
            )?);
        }

        let block_tags = json_under(&json, BLOCK_TAG_DIR);
        let protected_blocks = block_tags
            .get("features_cannot_replace")
            .and_then(|tag| tag["values"].as_array())
            .ok_or_else(|| malformed("block tag features_cannot_replace"))?
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(|name| strip_namespace(name).to_owned())
                    .ok_or_else(|| malformed("features_cannot_replace entry"))
            })
            .collect::<Result<_, _>>()?;

        let data = Self {
            structures,
            pools,
            protected_blocks,
        };
        for def in &data.structures {
            data.check_projections(def)?;
        }
        Ok(data)
    }

    /// Placement reads the terrain heightmap for any non-rigid element, which this port omits.
    fn check_projections(&self, def: &StructureDef) -> Result<(), DataError> {
        for pool in self.pools.values() {
            if !pool.name.starts_with(def.kind.pool_prefix()) {
                continue;
            }
            if pool
                .templates
                .iter()
                .any(|element| !element.is_empty() && element.projection != Projection::Rigid)
            {
                return Err(malformed(format!(
                    "pool {} has a terrain_matching element, which is not ported",
                    pool.name
                )));
            }
        }
        Ok(())
    }
}

/// The entries of one data directory keyed by their path below it, without the extension.
fn json_under(json: &HashMap<String, Value>, dir: &str) -> HashMap<String, Value> {
    json.iter()
        .filter_map(|(path, value)| {
            path.strip_prefix(dir)
                .map(|rest| (stem(rest), value.clone()))
        })
        .collect()
}

fn parse_structure(
    kind: Kind,
    structures: &HashMap<String, Value>,
    sets: &HashMap<String, Value>,
    tags: &HashMap<String, Value>,
    per_step: &HashMap<&str, Vec<&str>>,
) -> Result<StructureDef, DataError> {
    let name = kind.structure_name();
    let value = structures
        .get(name)
        .ok_or_else(|| malformed(format!("structure {name}")))?;
    if strip_namespace(value["type"].as_str().unwrap_or_default()) != "jigsaw" {
        return Err(malformed(format!("structure {name} is not a jigsaw")));
    }
    let set = sets
        .get(kind.set_name())
        .ok_or_else(|| malformed(format!("structure set {}", kind.set_name())))?;
    let int = |value: &Value, field: &str| {
        value[field]
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .ok_or_else(|| malformed(format!("structure {name} {field}")))
    };
    let step = value["step"].as_str().unwrap_or_default();
    let step_ordinal = STEPS
        .iter()
        .position(|candidate| *candidate == step)
        .ok_or_else(|| malformed(format!("step {step}")))?;
    let feature_index = per_step
        .get(step)
        .and_then(|list| list.iter().position(|candidate| *candidate == name))
        .ok_or_else(|| malformed(format!("structure {name} missing from its step")))?;
    let adaptation = match value["terrain_adaptation"].as_str() {
        Some("bury") => Adaptation::Bury,
        Some("beard_thin") => Adaptation::BeardThin,
        Some("beard_box") => Adaptation::BeardBox,
        Some("encapsulate") => Adaptation::Encapsulate,
        other => return Err(malformed(format!("terrain adaptation {other:?}"))),
    };
    let biome_tag = value["biomes"]
        .as_str()
        .and_then(|tag| tag.strip_prefix('#'))
        .ok_or_else(|| malformed(format!("structure {name} biomes")))?;
    let mut biomes = HashSet::new();
    expand_tag(biome_tag, tags, &mut biomes)?;
    if value["use_expansion_hack"].as_bool().unwrap_or(false) {
        return Err(malformed("use_expansion_hack is not ported"));
    }
    if value.get("project_start_to_heightmap").is_some() {
        return Err(malformed("project_start_to_heightmap is not ported"));
    }
    let (max_horizontal, max_vertical) = match &value["max_distance_from_center"] {
        Value::Number(_) => {
            let distance = int(value, "max_distance_from_center")?;
            (distance, distance)
        }
        object => (int(object, "horizontal")?, int(object, "vertical")?),
    };
    let (padding_bottom, padding_top) = match value.get("dimension_padding") {
        None => (0, 0),
        Some(Value::Number(_)) => {
            let padding = int(value, "dimension_padding")?;
            (padding, padding)
        }
        Some(object) => (
            object["bottom"].as_i64().unwrap_or(0) as i32,
            object["top"].as_i64().unwrap_or(0) as i32,
        ),
    };
    let aliases = value["pool_aliases"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(AliasBinding::parse)
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(StructureDef {
        kind,
        placement: parse_placement(&set["placement"])?,
        biomes,
        adaptation,
        step: i32::try_from(step_ordinal).map_err(|_| malformed("step"))?,
        feature_index: i32::try_from(feature_index).map_err(|_| malformed("feature index"))?,
        start_pool: strip_namespace(
            value["start_pool"]
                .as_str()
                .ok_or_else(|| malformed("start_pool"))?,
        )
        .to_owned(),
        start_jigsaw: value["start_jigsaw_name"]
            .as_str()
            .map(|name| strip_namespace(name).to_owned()),
        max_depth: int(value, "size")?,
        start_height: StartHeight::parse(&value["start_height"])?,
        max_horizontal,
        max_vertical,
        padding_bottom,
        padding_top,
        aliases,
    })
}

fn parse_processor_list(value: &Value) -> Result<Arc<[Processor]>, DataError> {
    let list = value["processors"]
        .as_array()
        .ok_or_else(|| malformed("processor list"))?;
    list.iter().map(parse_processor).collect()
}

fn parse_processor(value: &Value) -> Result<Processor, DataError> {
    let kind = value["processor_type"]
        .as_str()
        .map(strip_namespace)
        .unwrap_or_default();
    match kind {
        "protected_blocks" => Ok(Processor::Protected {
            tag: value["value"]
                .as_str()
                .and_then(|tag| tag.strip_prefix('#'))
                .map(|tag| strip_namespace(tag).to_owned())
                .ok_or_else(|| malformed("protected_blocks tag"))?,
        }),
        "rule" => {
            let mut rules = Vec::new();
            for rule in value["rules"]
                .as_array()
                .ok_or_else(|| malformed("rule processor rules"))?
            {
                let location = rule["location_predicate"]["predicate_type"]
                    .as_str()
                    .map(strip_namespace);
                let input = &rule["input_predicate"];
                let parsed = match (
                    location,
                    input["predicate_type"].as_str().map(strip_namespace),
                ) {
                    (Some("always_true"), Some("always_true")) => Some((None, None)),
                    (Some("always_true"), Some("block_match")) => Some((
                        input["block"]
                            .as_str()
                            .map(|b| strip_namespace(b).to_owned()),
                        None,
                    )),
                    (Some("always_true"), Some("random_block_match")) => Some((
                        input["block"]
                            .as_str()
                            .map(|b| strip_namespace(b).to_owned()),
                        input["probability"].as_f64().map(|p| p as f32),
                    )),
                    _ => None,
                };
                let output = rule["output_state"]["Name"].as_str();
                let (Some((input, probability)), Some(output)) = (parsed, output) else {
                    return Ok(Processor::Unsupported("rule".to_owned()));
                };
                rules.push(Rule {
                    input,
                    probability,
                    output: Arc::from(output),
                });
            }
            Ok(Processor::Rule(rules))
        }
        other => Ok(Processor::Unsupported(other.to_owned())),
    }
}

fn parse_pool(
    name: &str,
    value: &Value,
    templates: &HashMap<String, Arc<Template>>,
    processor_lists: &HashMap<String, Arc<[Processor]>>,
) -> Result<Pool, DataError> {
    let mut expanded = Vec::new();
    for entry in value["elements"]
        .as_array()
        .ok_or_else(|| malformed(format!("pool {name} elements")))?
    {
        let weight = entry["weight"]
            .as_i64()
            .and_then(|weight| usize::try_from(weight).ok())
            .ok_or_else(|| malformed(format!("pool {name} weight")))?;
        let element = Arc::new(parse_element(
            &entry["element"],
            templates,
            processor_lists,
            None,
        )?);
        for _ in 0..weight {
            expanded.push(element.clone());
        }
    }
    Ok(Pool {
        name: name.to_owned(),
        templates: expanded,
        fallback: strip_namespace(
            value["fallback"]
                .as_str()
                .ok_or_else(|| malformed(format!("pool {name} fallback")))?,
        )
        .to_owned(),
    })
}

fn parse_element(
    value: &Value,
    templates: &HashMap<String, Arc<Template>>,
    processor_lists: &HashMap<String, Arc<[Processor]>>,
    inherited: Option<Projection>,
) -> Result<Element, DataError> {
    let projection = match inherited.or_else(|| match value["projection"].as_str() {
        Some("rigid") => Some(Projection::Rigid),
        Some("terrain_matching") => Some(Projection::TerrainMatching),
        _ => None,
    }) {
        Some(projection) => projection,
        None if strip_namespace(value["element_type"].as_str().unwrap_or_default())
            == "empty_pool_element" =>
        {
            Projection::TerrainMatching
        }
        None => return Err(malformed("pool element projection")),
    };
    let kind = match strip_namespace(value["element_type"].as_str().unwrap_or_default()) {
        "single_pool_element" => {
            let location = strip_namespace(
                value["location"]
                    .as_str()
                    .ok_or_else(|| malformed("single_pool_element location"))?,
            );
            let processors = match &value["processors"] {
                Value::String(name) => processor_lists
                    .get(strip_namespace(name))
                    .cloned()
                    .ok_or_else(|| malformed(format!("processor list {name}")))?,
                inline => parse_processor_list(inline)?,
            };
            ElementKind::Single {
                location: location.to_owned(),
                // A missing template is an empty one in the game (size zero, no blocks).
                template: templates.get(location).cloned().unwrap_or_else(|| {
                    Arc::new(Template {
                        size: [0; 3],
                        palette: Vec::new(),
                        blocks: Vec::new(),
                        jigsaws: Vec::new(),
                    })
                }),
                processors,
            }
        }
        "list_pool_element" => ElementKind::List(
            value["elements"]
                .as_array()
                .ok_or_else(|| malformed("list_pool_element elements"))?
                .iter()
                .map(|item| {
                    parse_element(item, templates, processor_lists, Some(projection)).map(Arc::new)
                })
                .collect::<Result<_, _>>()?,
        ),
        "feature_pool_element" => ElementKind::Feature,
        "empty_pool_element" => ElementKind::Empty,
        other => return Err(malformed(format!("pool element type {other}"))),
    };
    Ok(Element { kind, projection })
}

/// A `JigsawJunction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Junction {
    pub source_x: i32,
    pub source_ground_y: i32,
    pub source_z: i32,
    pub delta_y: i32,
    pub dest_projection: Projection,
}

/// A `PoolElementStructurePiece`.
pub struct PlacedPiece {
    pub element: Arc<Element>,
    pub position: [i32; 3],
    pub ground_level_delta: i32,
    pub rotation: Rotation,
    pub bounds: BoundingBox,
    pub junctions: Vec<Junction>,
}

/// A jigsaw structure that starts in one chunk.
pub struct JigsawStart {
    pub chunk: ChunkPos,
    /// The generation stub's position, where the biome was checked.
    pub position: [i32; 3],
    /// Pieces in placement order, which is also the order they decorate in.
    pub pieces: Vec<PlacedPiece>,
    /// The union of the pieces' boxes, which decides which chunks reference the start.
    pub bounds: BoundingBox,
}

/// The free space of the game's `VoxelShape`: an outer box minus the boxes placed in it.
struct Free {
    outer: BoundingBox,
    removed: Vec<BoundingBox>,
}

impl Free {
    fn fits(&self, child: &BoundingBox) -> bool {
        child.min_x >= self.outer.min_x
            && child.max_x <= self.outer.max_x
            && child.min_y >= self.outer.min_y
            && child.max_y <= self.outer.max_y
            && child.min_z >= self.outer.min_z
            && child.max_z <= self.outer.max_z
            && !self.removed.iter().any(|placed| placed.intersects(child))
    }
}

struct PieceState {
    piece: usize,
    free: Rc<RefCell<Free>>,
    depth: i32,
}

/// `JigsawPlacement.Placer` and the start of `addPieces`.
struct Placer<'a> {
    pools: &'a HashMap<String, Arc<Pool>>,
    aliases: &'a HashMap<String, String>,
    max_depth: i32,
    rng: &'a mut LegacyRandom,
    pieces: Vec<PlacedPiece>,
    /// `SequencedPriorityIterator`: the highest priority first, first in first out within one.
    placing: BTreeMap<i32, VecDeque<PieceState>>,
}

impl Placer<'_> {
    fn lookup(&self, pool: &str) -> String {
        self.aliases
            .get(pool)
            .cloned()
            .unwrap_or_else(|| pool.to_owned())
    }

    fn enqueue(&mut self, state: PieceState, priority: i32) {
        self.placing.entry(priority).or_default().push_back(state);
    }

    fn next_state(&mut self) -> Option<PieceState> {
        let mut entry = self.placing.last_entry()?;
        let state = entry.get_mut().pop_front();
        if entry.get().is_empty() {
            entry.remove();
        }
        state
    }

    /// `tryPlacingChildren`.
    #[expect(
        clippy::too_many_lines,
        reason = "a port of one game routine, kept whole to read next to the Java"
    )]
    fn try_placing_children(&mut self, index: usize, free: &Rc<RefCell<Free>>, depth: i32) {
        let (element, position, rotation, bounds, parent_delta) = {
            let piece = &self.pieces[index];
            (
                piece.element.clone(),
                piece.position,
                piece.rotation,
                piece.bounds,
                piece.ground_level_delta,
            )
        };
        let mut inner: Option<Rc<RefCell<Free>>> = None;
        let min_y = bounds.min_y;

        'jigsaws: for jigsaw in element.shuffled_jigsaws(position, rotation, self.rng) {
            let step = jigsaw.front.step();
            let source = jigsaw.pos;
            let target = [
                source[0] + step[0],
                source[1] + step[1],
                source[2] + step[2],
            ];
            let k = source[1] - min_y;
            let key = self.lookup(&jigsaw.pool);
            let Some(pool) = self.pools.get(&key).cloned() else {
                continue;
            };
            if pool.size() == 0 && pool.name != "empty" {
                continue;
            }
            let Some(fallback) = self.pools.get(&pool.fallback).cloned() else {
                continue;
            };
            if fallback.size() == 0 && fallback.name != "empty" {
                continue;
            }

            let shared = if bounds.contains(target[0], target[1], target[2]) {
                inner
                    .get_or_insert_with(|| {
                        Rc::new(RefCell::new(Free {
                            outer: bounds,
                            removed: Vec::new(),
                        }))
                    })
                    .clone()
            } else {
                free.clone()
            };

            let mut candidates = Vec::new();
            if depth != self.max_depth {
                candidates.extend(pool.shuffled_templates(self.rng));
            }
            candidates.extend(fallback.shuffled_templates(self.rng));
            let priority = jigsaw.placement_priority;

            for candidate in candidates {
                if candidate.is_empty() {
                    break;
                }
                let mut rotations = Rotation::ALL;
                shuffle(&mut rotations, self.rng);
                for candidate_rotation in rotations {
                    let jigsaws = candidate.shuffled_jigsaws([0; 3], candidate_rotation, self.rng);
                    for other in &jigsaws {
                        if !jigsaw.can_attach(other) {
                            continue;
                        }
                        let anchor = other.pos;
                        let origin = [
                            target[0] - anchor[0],
                            target[1] - anchor[1],
                            target[2] - anchor[2],
                        ];
                        let placed = candidate.bounding_box(origin, candidate_rotation);
                        let child_rigid = candidate.projection == Projection::Rigid;
                        let q = k - anchor[1] + step[1];
                        // Both rigid, so no heightmap is read.
                        let r = min_y + q;
                        let s = r - placed.min_y;
                        let bounds4 = placed.moved(0, s, 0);
                        let position4 = [origin[0], origin[1] + s, origin[2]];
                        if !shared.borrow().fits(&bounds4) {
                            continue;
                        }
                        shared.borrow_mut().removed.push(bounds4);
                        let u = if child_rigid { parent_delta - q } else { 1 };
                        let v = min_y + k;
                        self.pieces[index].junctions.push(Junction {
                            source_x: target[0],
                            source_ground_y: v - k + parent_delta,
                            source_z: target[2],
                            delta_y: q,
                            dest_projection: candidate.projection,
                        });
                        self.pieces.push(PlacedPiece {
                            element: candidate.clone(),
                            position: position4,
                            ground_level_delta: u,
                            rotation: candidate_rotation,
                            bounds: bounds4,
                            junctions: vec![Junction {
                                source_x: source[0],
                                source_ground_y: v - anchor[1] + u,
                                source_z: source[2],
                                delta_y: -q,
                                dest_projection: element.projection,
                            }],
                        });
                        let child = self.pieces.len() - 1;
                        if depth < self.max_depth {
                            self.enqueue(
                                PieceState {
                                    piece: child,
                                    free: shared.clone(),
                                    depth: depth + 1,
                                },
                                priority,
                            );
                        }
                        continue 'jigsaws;
                    }
                }
            }
        }
    }
}

/// The jigsaw structures of one world seed, one kind.
pub struct JigsawStarts {
    kind: Kind,
    world_seed: i64,
    data: &'static JigsawData,
    biomes: Biomes,
    starts: HashMap<ChunkPos, Option<Arc<JigsawStart>>>,
}

impl JigsawStarts {
    pub fn try_new(world_seed: i64, kind: Kind) -> Result<Self, &'static DataError> {
        let data = JigsawData::global()?;
        let sampler = ClimateSampler::try_new(world_seed)?;
        let list = OverworldBiomes::global()?;
        Ok(Self {
            kind,
            world_seed,
            data,
            biomes: Biomes::new(world_seed, sampler, list),
            starts: HashMap::new(),
        })
    }

    pub fn trial_chambers(world_seed: i64) -> Result<Self, &'static DataError> {
        Self::try_new(world_seed, Kind::TrialChambers)
    }

    pub fn ancient_cities(world_seed: i64) -> Result<Self, &'static DataError> {
        Self::try_new(world_seed, Kind::AncientCity)
    }

    pub fn data(&self) -> &'static JigsawData {
        self.data
    }

    pub fn def(&self) -> &'static StructureDef {
        self.data.structure(self.kind)
    }

    /// The start in `chunk`, if the structure set places one there and its biome allows it.
    pub fn start_at(&mut self, chunk: ChunkPos) -> Option<Arc<JigsawStart>> {
        if let Some(known) = self.starts.get(&chunk) {
            return known.clone();
        }
        let start = self.generate(chunk).map(Arc::new);
        self.starts.insert(chunk, start.clone());
        start
    }

    /// `Structure.generate`: the start position and its biome, then the pieces.
    #[expect(
        clippy::too_many_lines,
        reason = "a port of one game routine, kept whole to read next to the Java"
    )]
    fn generate(&mut self, chunk: ChunkPos) -> Option<JigsawStart> {
        let def = self.def();
        if !is_structure_chunk(&def.placement, self.world_seed, chunk.x, chunk.z) {
            return None;
        }
        let mut rng = LegacyRandom::new(calculate_large_feature_seed(
            self.world_seed,
            chunk.x,
            chunk.z,
        ));
        let y = def.start_height.sample(&mut rng);
        let block_pos = [chunk.x * 16, y, chunk.z * 16];
        let aliases = alias_lookup(&def.aliases, block_pos, self.world_seed);
        let pools = &self.data.pools;

        // JigsawPlacement.addPieces: the start piece.
        let rotation = Rotation::ALL[rng.next_int_bounded(4) as usize];
        let start_key = aliases
            .get(&def.start_pool)
            .unwrap_or(&def.start_pool)
            .clone();
        let pool = pools
            .get(&start_key)
            .or_else(|| pools.get(&def.start_pool))?;
        let element = pool.random_template(&mut rng)?;
        if element.is_empty() {
            return None;
        }
        let anchor = match &def.start_jigsaw {
            Some(name) => {
                element
                    .shuffled_jigsaws(block_pos, rotation, &mut rng)
                    .into_iter()
                    .find(|jigsaw| &*jigsaw.name == name.as_str())?
                    .pos
            }
            None => block_pos,
        };
        let shift = [
            anchor[0] - block_pos[0],
            anchor[1] - block_pos[1],
            anchor[2] - block_pos[2],
        ];
        let origin = [
            block_pos[0] - shift[0],
            block_pos[1] - shift[1],
            block_pos[2] - shift[2],
        ];
        let delta = 1;
        let mut bounds = element.bounding_box(origin, rotation);
        let center_x = i32::midpoint(bounds.max_x, bounds.min_x);
        let center_z = i32::midpoint(bounds.max_z, bounds.min_z);
        let target_y = origin[1];
        let moved = target_y - (bounds.min_y + delta);
        bounds = bounds.moved(0, moved, 0);
        let start_piece = PlacedPiece {
            element,
            position: [origin[0], origin[1] + moved, origin[2]],
            ground_level_delta: delta,
            rotation,
            bounds,
            junctions: Vec::new(),
        };
        if (def.padding_bottom, def.padding_top) != (0, 0)
            && (bounds.min_y < WORLD_MIN_Y + def.padding_bottom
                || bounds.max_y > WORLD_MAX_Y - def.padding_top)
        {
            return None;
        }
        let stub = [center_x, target_y + shift[1], center_z];
        if !def.biomes.contains(
            self.biomes
                .noise_biome(stub[0] >> 2, stub[1] >> 2, stub[2] >> 2),
        ) {
            return None;
        }

        let mut placer = Placer {
            pools,
            aliases: &aliases,
            max_depth: def.max_depth,
            rng: &mut rng,
            pieces: vec![start_piece],
            placing: BTreeMap::new(),
        };
        if def.max_depth > 0 {
            let low = (stub[1] - def.max_vertical).max(WORLD_MIN_Y + def.padding_bottom);
            let high = (stub[1] + def.max_vertical + 1).min(WORLD_MAX_Y + 1 - def.padding_top);
            let free = Rc::new(RefCell::new(Free {
                outer: BoundingBox::new(
                    center_x - def.max_horizontal,
                    low,
                    center_z - def.max_horizontal,
                    center_x + def.max_horizontal,
                    high - 1,
                    center_z + def.max_horizontal,
                ),
                removed: vec![bounds],
            }));
            placer.try_placing_children(0, &free, 0);
            while let Some(state) = placer.next_state() {
                placer.try_placing_children(state.piece, &state.free, state.depth);
            }
        }
        let pieces = placer.pieces;
        let bounds = pieces
            .iter()
            .skip(1)
            .fold(pieces[0].bounds, |bounds, piece| {
                bounds.union(&piece.bounds)
            });
        Some(JigsawStart {
            chunk,
            position: stub,
            pieces,
            bounds,
        })
    }

    /// The starts that reference `chunk`, in the order the game iterates its reference set.
    pub fn referencing(&mut self, chunk: ChunkPos) -> Vec<Arc<JigsawStart>> {
        let (min_x, min_z) = (chunk.x * 16, chunk.z * 16);
        let mut set = LongSet::new();
        for x in chunk.x - REFERENCE_RADIUS..=chunk.x + REFERENCE_RADIUS {
            for z in chunk.z - REFERENCE_RADIUS..=chunk.z + REFERENCE_RADIUS {
                // `Structure.adjustBoundingBox` inflates the box of a structure that adapts terrain.
                let reach = BEARD_RADIUS;
                let referenced = self.start_at(ChunkPos::new(x, z)).is_some_and(|start| {
                    start.bounds.intersects_xz(
                        min_x - reach,
                        min_z - reach,
                        min_x + 15 + reach,
                        min_z + 15 + reach,
                    )
                });
                if referenced {
                    set.add(chunk_key(x, z));
                }
            }
        }
        set.iteration_order()
            .into_iter()
            .filter_map(|key| self.start_at(chunk_from_key(key)))
            .collect()
    }

    /// The pieces and junctions of every start referencing `chunk` that `Beardifier` reads.
    pub fn terrain_input(&mut self, chunk: ChunkPos) -> TerrainInput {
        let adaptation = self.def().adaptation;
        let (min_x, min_z) = (chunk.x * 16, chunk.z * 16);
        let mut input = TerrainInput::default();
        for start in self.referencing(chunk) {
            for piece in &start.pieces {
                let close = piece.bounds.intersects_xz(
                    min_x - BEARD_RADIUS,
                    min_z - BEARD_RADIUS,
                    min_x + 15 + BEARD_RADIUS,
                    min_z + 15 + BEARD_RADIUS,
                );
                if !close {
                    continue;
                }
                if piece.element.projection == Projection::Rigid {
                    input.pieces.push(TerrainPiece {
                        min: [piece.bounds.min_x, piece.bounds.min_y, piece.bounds.min_z],
                        max: [piece.bounds.max_x, piece.bounds.max_y, piece.bounds.max_z],
                        adaptation,
                        ground_level_delta: piece.ground_level_delta,
                    });
                }
                for junction in piece.junctions.iter().filter(|junction| {
                    junction.source_x > min_x - BEARD_RADIUS
                        && junction.source_z > min_z - BEARD_RADIUS
                        && junction.source_x < min_x + 15 + BEARD_RADIUS
                        && junction.source_z < min_z + 15 + BEARD_RADIUS
                }) {
                    input.junctions.push([
                        junction.source_x,
                        junction.source_ground_y,
                        junction.source_z,
                    ]);
                }
            }
        }
        input
    }
}

/// What `Carvers::air_shell_cells` takes for the structures around a chunk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerrainInput {
    pub pieces: Vec<TerrainPiece>,
    pub junctions: Vec<[i32; 3]>,
}

impl TerrainInput {
    pub fn extend(&mut self, other: Self) {
        self.pieces.extend(other.pieces);
        self.junctions.extend(other.junctions);
    }
}
