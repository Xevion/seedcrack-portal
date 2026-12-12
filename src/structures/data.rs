//! Structure worldgen JSON read at runtime from the local Minecraft jar; none of it is stored here.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::Value;
use snafu::ResultExt;
use zip::ZipArchive;

use crate::biome::data::{DataError, candidate_jars, data_error, malformed, strip_namespace};

const STRUCTURE_DIR: &str = "data/minecraft/worldgen/structure/";
const BIOME_TAG_DIR: &str = "data/minecraft/tags/worldgen/biome/";
const MINESHAFT_SET: &str = "data/minecraft/worldgen/structure_set/mineshafts.json";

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

/// `StructurePlacement.FrequencyReductionMethod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrequencyMethod {
    Default,
    LegacyType1,
    LegacyType2,
    LegacyType3,
}

/// `RandomSpreadType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpreadType {
    Linear,
    Triangular,
}

/// A `random_spread` placement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RandomSpread {
    pub spacing: i32,
    pub separation: i32,
    pub salt: i32,
    pub frequency: f32,
    pub method: FrequencyMethod,
    pub spread: SpreadType,
}

/// One structure of the mineshaft set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetEntry {
    /// Name without namespace.
    pub structure: String,
    pub weight: i32,
    /// Whether it is the mesa variant (`mineshaft_type`).
    pub mesa: bool,
    /// Biome names without namespace the start position must lie in.
    pub biomes: HashSet<String>,
    /// Position in the decoration step's structure list, which seeds the feature random.
    pub feature_index: i32,
    /// Ordinal of `GenerationStep.Decoration`.
    pub step: i32,
}

/// The structure data the mineshaft port needs.
#[derive(Debug)]
pub struct StructureData {
    pub placement: RandomSpread,
    pub entries: Vec<SetEntry>,
    /// Biomes (names without namespace) that make a mineshaft piece skip itself.
    pub blocking_biomes: HashSet<String>,
}

impl StructureData {
    /// The data of the first usable jar (`MC_JAR`, then the loom caches), loaded once.
    pub fn global() -> Result<&'static Self, &'static DataError> {
        static DATA: OnceLock<Result<StructureData, DataError>> = OnceLock::new();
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

    /// Reads one jar; `Malformed` when it lacks the mineshaft data.
    pub fn load(jar: &Path) -> Result<Self, DataError> {
        let file = File::open(jar).context(data_error::Io { path: jar })?;
        let mut archive = ZipArchive::new(file).context(data_error::Zip { path: jar })?;

        let mut set = None;
        let mut structures: HashMap<String, Value> = HashMap::new();
        let mut tags: HashMap<String, Value> = HashMap::new();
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
            let wanted = is_json
                && (name == MINESHAFT_SET
                    || name.starts_with(STRUCTURE_DIR)
                    || name.starts_with(BIOME_TAG_DIR));
            if !wanted {
                continue;
            }
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .context(data_error::Io { path: jar })?;
            let value: Value =
                serde_json::from_str(&text).context(data_error::Json { entry: &name })?;
            if name == MINESHAFT_SET {
                set = Some(value);
            } else if let Some(key) = name.strip_prefix(STRUCTURE_DIR) {
                structures.insert(stem(key), value);
            } else if let Some(key) = name.strip_prefix(BIOME_TAG_DIR) {
                tags.insert(stem(key), value);
            }
        }

        let set = set.ok_or_else(|| malformed("no mineshaft structure set"))?;
        let placement = parse_placement(&set["placement"])?;

        // The registry lists data pack files in path order; each step's list keeps that order.
        let mut names: Vec<&String> = structures.keys().collect();
        names.sort();
        let mut per_step: HashMap<&str, Vec<&str>> = HashMap::new();
        for name in names {
            let step = structures[name]["step"]
                .as_str()
                .ok_or_else(|| malformed(format!("structure {name} has no step")))?;
            per_step.entry(step).or_default().push(name);
        }

        let mut entries = Vec::new();
        for entry in set["structures"]
            .as_array()
            .ok_or_else(|| malformed("mineshaft set structures"))?
        {
            let full = entry["structure"]
                .as_str()
                .ok_or_else(|| malformed("mineshaft set entry"))?;
            let name = strip_namespace(full);
            let weight = entry["weight"]
                .as_i64()
                .and_then(|weight| i32::try_from(weight).ok())
                .ok_or_else(|| malformed("mineshaft set weight"))?;
            let structure = structures
                .get(name)
                .ok_or_else(|| malformed(format!("structure {name}")))?;
            let step = structure["step"].as_str().unwrap_or_default();
            let step_ordinal = STEPS
                .iter()
                .position(|candidate| *candidate == step)
                .ok_or_else(|| malformed(format!("step {step}")))?;
            let feature_index = per_step[step]
                .iter()
                .position(|candidate| *candidate == name)
                .ok_or_else(|| malformed(format!("structure {name} missing from its step")))?;
            let mesa = match structure["mineshaft_type"].as_str() {
                Some("normal") => false,
                Some("mesa") => true,
                other => return Err(malformed(format!("mineshaft_type {other:?}"))),
            };
            let biome_tag = structure["biomes"]
                .as_str()
                .and_then(|tag| tag.strip_prefix('#'))
                .ok_or_else(|| malformed(format!("structure {name} biomes")))?;
            let mut biomes = HashSet::new();
            expand_tag(biome_tag, &tags, &mut biomes)?;
            entries.push(SetEntry {
                structure: name.to_owned(),
                weight,
                mesa,
                biomes,
                feature_index: i32::try_from(feature_index)
                    .map_err(|_| malformed("feature index"))?,
                step: i32::try_from(step_ordinal).map_err(|_| malformed("step"))?,
            });
        }

        let mut blocking_biomes = HashSet::new();
        expand_tag("mineshaft_blocking", &tags, &mut blocking_biomes)?;

        Ok(Self {
            placement,
            entries,
            blocking_biomes,
        })
    }
}

pub(super) fn stem(path: &str) -> String {
    path.strip_suffix(".json").unwrap_or(path).to_owned()
}

pub(super) fn parse_placement(value: &Value) -> Result<RandomSpread, DataError> {
    if value["type"].as_str().map(strip_namespace) != Some("random_spread") {
        return Err(malformed("the mineshaft placement is not random_spread"));
    }
    let int = |field: &str| {
        value[field]
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .ok_or_else(|| malformed(format!("mineshaft placement {field}")))
    };
    let method = match value["frequency_reduction_method"].as_str() {
        None | Some("default") => FrequencyMethod::Default,
        Some("legacy_type_1") => FrequencyMethod::LegacyType1,
        Some("legacy_type_2") => FrequencyMethod::LegacyType2,
        Some("legacy_type_3") => FrequencyMethod::LegacyType3,
        Some(other) => return Err(malformed(format!("frequency method {other}"))),
    };
    let spread = match value["spread_type"].as_str() {
        None | Some("linear") => SpreadType::Linear,
        Some("triangular") => SpreadType::Triangular,
        Some(other) => return Err(malformed(format!("spread type {other}"))),
    };
    Ok(RandomSpread {
        spacing: int("spacing")?,
        separation: int("separation")?,
        salt: int("salt")?,
        frequency: value["frequency"]
            .as_f64()
            .map_or(1.0, |value| value as f32),
        method,
        spread,
    })
}

pub(super) fn expand_tag(
    tag: &str,
    tags: &HashMap<String, Value>,
    into: &mut HashSet<String>,
) -> Result<(), DataError> {
    let values = tags
        .get(strip_namespace(tag))
        .and_then(|tag| tag.get("values"))
        .and_then(Value::as_array)
        .ok_or_else(|| malformed(format!("biome tag {tag}")))?;
    for value in values {
        let entry = value
            .as_str()
            .ok_or_else(|| malformed(format!("biome tag {tag} entry")))?;
        match entry.strip_prefix('#') {
            Some(nested) => expand_tag(nested, tags, into)?,
            None => {
                into.insert(strip_namespace(entry).to_owned());
            }
        }
    }
    Ok(())
}
