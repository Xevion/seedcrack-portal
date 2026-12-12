//! The overworld carver configuration, read at runtime from the local Minecraft jar.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::Value;
use snafu::ResultExt;
use zip::ZipArchive;

use crate::biome::data::{DataError, candidate_jars, data_error, malformed, strip_namespace};
use crate::biome::overworld_parameters;
use crate::rng::LegacyRandom;

const NOISE_SETTINGS: &str = "data/minecraft/worldgen/noise_settings/overworld.json";
const CARVER_DIR: &str = "data/minecraft/worldgen/configured_carver/";
const BIOME_DIR: &str = "data/minecraft/worldgen/biome/";
const BLOCK_TAG_DIR: &str = "data/minecraft/tags/block/";

/// A `FloatProvider`; every draw is `float` arithmetic, as in the game.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloatProvider {
    Constant(f32),
    Uniform { min: f32, max: f32 },
    Trapezoid { min: f32, max: f32, plateau: f32 },
}

impl FloatProvider {
    /// `FloatProvider.sample`.
    #[inline]
    pub fn sample(&self, random: &mut LegacyRandom) -> f32 {
        match *self {
            Self::Constant(value) => value,
            // Mth.randomBetween
            Self::Uniform { min, max } => random.next_float() * (max - min) + min,
            Self::Trapezoid { min, max, plateau } => {
                let span = max - min;
                let slope = (span - plateau) / 2.0;
                let flat = span - slope;
                let first = random.next_float() * flat;
                let second = random.next_float() * slope;
                min + first + second
            }
        }
    }

    fn parse(value: &Value) -> Result<Self, DataError> {
        let float = |field: &str| -> Result<f32, DataError> {
            value
                .get(field)
                .and_then(Value::as_f64)
                .map(|number| number as f32)
                .ok_or_else(|| malformed(format!("float provider {value} lacks {field}")))
        };
        if let Some(number) = value.as_f64() {
            return Ok(Self::Constant(number as f32));
        }
        match value
            .get("type")
            .and_then(Value::as_str)
            .map(strip_namespace)
        {
            Some("constant") => Ok(Self::Constant(float("value")?)),
            Some("uniform") => Ok(Self::Uniform {
                min: float("min_inclusive")?,
                max: float("max_exclusive")?,
            }),
            Some("trapezoid") => Ok(Self::Trapezoid {
                min: float("min")?,
                max: float("max")?,
                plateau: float("plateau")?,
            }),
            _ => Err(malformed(format!("unsupported float provider {value}"))),
        }
    }
}

/// A `VerticalAnchor`, resolved against the overworld's generation height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
}

impl Anchor {
    fn resolve(self, min_gen_y: i32, gen_depth: i32) -> i32 {
        match self {
            Self::Absolute(y) => y,
            Self::AboveBottom(offset) => min_gen_y + offset,
            Self::BelowTop(offset) => gen_depth - 1 + min_gen_y - offset,
        }
    }

    fn parse(value: &Value) -> Result<Self, DataError> {
        let int = |field: &str| {
            value
                .get(field)
                .and_then(Value::as_i64)
                .and_then(|number| i32::try_from(number).ok())
        };
        int("absolute")
            .map(Self::Absolute)
            .or_else(|| int("above_bottom").map(Self::AboveBottom))
            .or_else(|| int("below_top").map(Self::BelowTop))
            .ok_or_else(|| malformed(format!("unsupported vertical anchor {value}")))
    }
}

/// `UniformHeight`, the only height provider the overworld carvers use, resolved to blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UniformHeight {
    min: i32,
    max: i32,
}

impl UniformHeight {
    /// `UniformHeight.sample`.
    #[inline]
    pub fn sample(&self, random: &mut LegacyRandom) -> i32 {
        if self.min > self.max {
            self.min
        } else {
            random.next_int_bounded(self.max - self.min + 1) + self.min
        }
    }

    fn parse(value: &Value, min_gen_y: i32, gen_depth: i32) -> Result<Self, DataError> {
        if value
            .get("type")
            .and_then(Value::as_str)
            .map(strip_namespace)
            != Some("uniform")
        {
            return Err(malformed(format!("unsupported height provider {value}")));
        }
        let anchor = |field: &str| -> Result<i32, DataError> {
            let anchor = value
                .get(field)
                .ok_or_else(|| malformed(format!("height provider lacks {field}")))?;
            Ok(Anchor::parse(anchor)?.resolve(min_gen_y, gen_depth))
        };
        Ok(Self {
            min: anchor("min_inclusive")?,
            max: anchor("max_inclusive")?,
        })
    }
}

/// Fields every carver configuration shares.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CommonConfig {
    pub probability: f32,
    pub y: UniformHeight,
    pub y_scale: FloatProvider,
    /// Carved cells at or below this height become lava.
    pub lava_level: i32,
}

/// `CaveCarverConfiguration` of the `cave` and `cave_extra_underground` carvers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaveConfig {
    pub common: CommonConfig,
    pub horizontal_radius_multiplier: FloatProvider,
    pub vertical_radius_multiplier: FloatProvider,
    pub floor_level: FloatProvider,
}

/// `CanyonCarverConfiguration`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanyonConfig {
    pub common: CommonConfig,
    pub vertical_rotation: FloatProvider,
    pub distance_factor: FloatProvider,
    pub thickness: FloatProvider,
    pub width_smoothness: i32,
    pub horizontal_radius_factor: FloatProvider,
    pub vertical_radius_default_factor: f32,
    pub vertical_radius_center_factor: f32,
}

/// One entry of a biome's carver list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Carver {
    Cave(CaveConfig),
    Canyon(CanyonConfig),
}

impl Carver {
    pub fn common(&self) -> &CommonConfig {
        match self {
            Self::Cave(config) => &config.common,
            Self::Canyon(config) => &config.common,
        }
    }
}

/// The carvers every overworld biome runs, in order, plus the blocks they may replace.
#[derive(Debug)]
pub struct CarverConfig {
    /// A carver's index here is its `setLargeFeatureSeed` salt.
    pub carvers: Vec<(String, Carver)>,
    /// Block names without namespace.
    pub replaceable: HashSet<String>,
    pub min_gen_y: i32,
    pub gen_depth: i32,
    pub sea_level: i32,
    /// The surface rule's bedrock floor, which decides which bottom cells carvers cannot replace.
    pub bedrock_floor: BedrockFloor,
    /// The surface rule's last entry: stone below this gradient becomes deepslate.
    pub deepslate_band: BedrockFloor,
}

/// `SurfaceRules.VerticalGradientConditionSource` of a bedrock or deepslate rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BedrockFloor {
    pub random_name: String,
    pub true_at_and_below: i32,
    pub false_at_and_above: i32,
}

impl CarverConfig {
    /// The configuration of the first usable jar (`MC_JAR`, then the loom caches), cached.
    pub fn global() -> Result<&'static Self, &'static DataError> {
        static CONFIG: OnceLock<Result<CarverConfig, DataError>> = OnceLock::new();
        CONFIG
            .get_or_init(|| {
                let candidates = candidate_jars();
                let mut malformed_why = None;
                for path in &candidates {
                    if path.is_file() {
                        match Self::load(path) {
                            Ok(config) => return Ok(config),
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

    /// Reads one jar; `Malformed` when it lacks the data or the overworld biomes disagree on carvers.
    pub fn load(jar: &Path) -> Result<Self, DataError> {
        let file = File::open(jar).context(data_error::Io { path: jar })?;
        let mut archive = ZipArchive::new(file).context(data_error::Zip { path: jar })?;
        let mut read = |name: &str| -> Result<Value, DataError> {
            let mut entry = archive
                .by_name(name)
                .map_err(|_| malformed(format!("{} has no {name}", jar.display())))?;
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .context(data_error::Io { path: jar })?;
            serde_json::from_str(&text).context(data_error::Json { entry: name })
        };

        let settings = read(NOISE_SETTINGS)?;
        let noise = &settings["noise"];
        let int = |field: &str| {
            noise[field]
                .as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(|| malformed(format!("noise settings {field}")))
        };
        let (min_gen_y, gen_depth) = (int("min_y")?, int("height")?);
        let sea_level = settings["sea_level"]
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .ok_or_else(|| malformed("noise settings sea_level"))?;
        if settings["aquifers_enabled"].as_bool() != Some(true)
            || settings["default_fluid"]["Name"].as_str() != Some("minecraft:water")
        {
            return Err(malformed("the overworld has no water aquifers"));
        }
        let bedrock_floor = parse_bedrock_floor(&settings["surface_rule"], min_gen_y, gen_depth)?;
        let deepslate_band = parse_deepslate_band(&settings["surface_rule"], min_gen_y, gen_depth)?;

        // Every overworld biome must run the same carver list, so the per-chunk biome lookup
        // that picks a list in the game cannot change the result.
        let mut names: Vec<&str> = overworld_parameters()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        names.sort_unstable();
        names.dedup();
        let mut list: Option<Vec<String>> = None;
        for name in names {
            let biome = read(&format!("{BIOME_DIR}{name}.json"))?;
            let these = carver_names(&biome["carvers"])?;
            match &list {
                None => list = Some(these),
                Some(first) if *first != these => {
                    return Err(malformed(format!(
                        "biome {name} carves with {these:?}, others with {first:?}"
                    )));
                }
                Some(_) => {}
            }
        }
        let list = list.ok_or_else(|| malformed("no overworld biomes"))?;

        let mut carvers = Vec::new();
        for name in list {
            let json = read(&format!("{CARVER_DIR}{name}.json"))?;
            carvers.push((name, parse_carver(&json, min_gen_y, gen_depth)?));
        }

        let mut replaceable = HashSet::new();
        let mut pending = vec!["overworld_carver_replaceables".to_owned()];
        let mut seen = HashSet::new();
        while let Some(tag) = pending.pop() {
            if !seen.insert(tag.clone()) {
                continue;
            }
            let json = read(&format!("{BLOCK_TAG_DIR}{tag}.json"))?;
            let values = json["values"]
                .as_array()
                .ok_or_else(|| malformed(format!("block tag {tag}")))?;
            for value in values {
                let entry = value
                    .as_str()
                    .ok_or_else(|| malformed(format!("block tag {tag} entry")))?;
                match entry.strip_prefix('#') {
                    Some(nested) => pending.push(strip_namespace(nested).to_owned()),
                    None => {
                        replaceable.insert(strip_namespace(entry).to_owned());
                    }
                }
            }
        }
        Ok(Self {
            carvers,
            replaceable,
            min_gen_y,
            gen_depth,
            sea_level,
            bedrock_floor,
            deepslate_band,
        })
    }
}

/// The surface rule's first entry must be the bedrock floor gradient.
fn parse_bedrock_floor(
    rule: &Value,
    min_gen_y: i32,
    gen_depth: i32,
) -> Result<BedrockFloor, DataError> {
    let first = &rule["sequence"][0];
    let condition = &first["if_true"];
    let is_bedrock = first["then_run"]["result_state"]["Name"].as_str()
        == Some("minecraft:bedrock")
        && condition["type"].as_str().map(strip_namespace) == Some("vertical_gradient");
    if !is_bedrock {
        return Err(malformed(
            "surface rule does not start with the bedrock floor",
        ));
    }
    let anchor = |field: &str| -> Result<i32, DataError> {
        Ok(Anchor::parse(&condition[field])?.resolve(min_gen_y, gen_depth))
    };
    Ok(BedrockFloor {
        random_name: condition["random_name"]
            .as_str()
            .ok_or_else(|| malformed("bedrock floor random_name"))?
            .to_owned(),
        true_at_and_below: anchor("true_at_and_below")?,
        false_at_and_above: anchor("false_at_and_above")?,
    })
}

/// The surface rule's last entry must turn stone into deepslate below a vertical gradient.
fn parse_deepslate_band(
    rule: &Value,
    min_gen_y: i32,
    gen_depth: i32,
) -> Result<BedrockFloor, DataError> {
    let last = rule["sequence"]
        .as_array()
        .and_then(|entries| entries.last())
        .ok_or_else(|| malformed("surface rule has no entries"))?;
    let condition = &last["if_true"];
    let is_deepslate = last["then_run"]["result_state"]["Name"].as_str()
        == Some("minecraft:deepslate")
        && condition["type"].as_str().map(strip_namespace) == Some("vertical_gradient");
    if !is_deepslate {
        return Err(malformed(
            "surface rule does not end with the deepslate gradient",
        ));
    }
    let anchor = |field: &str| -> Result<i32, DataError> {
        Ok(Anchor::parse(&condition[field])?.resolve(min_gen_y, gen_depth))
    };
    Ok(BedrockFloor {
        random_name: condition["random_name"]
            .as_str()
            .ok_or_else(|| malformed("deepslate random_name"))?
            .to_owned(),
        true_at_and_below: anchor("true_at_and_below")?,
        false_at_and_above: anchor("false_at_and_above")?,
    })
}

fn carver_names(value: &Value) -> Result<Vec<String>, DataError> {
    let names = match value {
        Value::String(name) => vec![name.as_str()],
        Value::Array(list) => list
            .iter()
            .map(|entry| entry.as_str())
            .collect::<Option<_>>()
            .ok_or_else(|| malformed("biome carver entry"))?,
        _ => return Err(malformed("biome carvers")),
    };
    Ok(names
        .into_iter()
        .map(|name| strip_namespace(name).to_owned())
        .collect())
}

fn parse_carver(json: &Value, min_gen_y: i32, gen_depth: i32) -> Result<Carver, DataError> {
    let config = &json["config"];
    let field = |name: &str| -> Result<&Value, DataError> {
        config
            .get(name)
            .ok_or_else(|| malformed(format!("carver config lacks {name}")))
    };
    let provider = |name: &str| FloatProvider::parse(field(name)?);
    let probability = field("probability")?
        .as_f64()
        .ok_or_else(|| malformed("carver probability"))? as f32;
    if field("replaceable")?.as_str() != Some("#minecraft:overworld_carver_replaceables") {
        return Err(malformed(
            "carver replaces something other than the overworld tag",
        ));
    }
    let lava_level = Anchor::parse(field("lava_level")?)?.resolve(min_gen_y, gen_depth);
    let common = CommonConfig {
        probability,
        y: UniformHeight::parse(field("y")?, min_gen_y, gen_depth)?,
        y_scale: provider("yScale")?,
        lava_level,
    };
    match json["type"].as_str().map(strip_namespace) {
        Some("cave") => Ok(Carver::Cave(CaveConfig {
            common,
            horizontal_radius_multiplier: provider("horizontal_radius_multiplier")?,
            vertical_radius_multiplier: provider("vertical_radius_multiplier")?,
            floor_level: provider("floor_level")?,
        })),
        Some("canyon") => {
            let shape = field("shape")?;
            let shape_provider = |name: &str| {
                FloatProvider::parse(
                    shape
                        .get(name)
                        .ok_or_else(|| malformed(format!("canyon shape lacks {name}")))?,
                )
            };
            let shape_float = |name: &str| {
                shape
                    .get(name)
                    .and_then(Value::as_f64)
                    .map(|value| value as f32)
                    .ok_or_else(|| malformed(format!("canyon shape lacks {name}")))
            };
            Ok(Carver::Canyon(CanyonConfig {
                common,
                vertical_rotation: provider("vertical_rotation")?,
                distance_factor: shape_provider("distance_factor")?,
                thickness: shape_provider("thickness")?,
                width_smoothness: shape["width_smoothness"]
                    .as_i64()
                    .and_then(|value| i32::try_from(value).ok())
                    .filter(|value| *value > 0)
                    .ok_or_else(|| malformed("canyon width_smoothness"))?,
                horizontal_radius_factor: shape_provider("horizontal_radius_factor")?,
                vertical_radius_default_factor: shape_float("vertical_radius_default_factor")?,
                vertical_radius_center_factor: shape_float("vertical_radius_center_factor")?,
            }))
        }
        other => Err(malformed(format!("unsupported carver type {other:?}"))),
    }
}
