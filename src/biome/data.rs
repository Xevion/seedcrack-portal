//! Worldgen JSON read at runtime from a local Minecraft jar; none of it is stored in this repo.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;
use zip::ZipArchive;

use super::noise::NoiseParameters;

const NOISE_DIR: &str = "data/minecraft/worldgen/noise/";
const DENSITY_DIR: &str = "data/minecraft/worldgen/density_function/";
const BIOME_TAG_DIR: &str = "data/minecraft/tags/worldgen/biome/";
const NOISE_SETTINGS: &str = "data/minecraft/worldgen/noise_settings/overworld.json";
const STRONGHOLD_SET: &str = "data/minecraft/worldgen/structure_set/strongholds.json";

#[derive(Debug)]
pub enum DataError {
    /// No candidate jar held the overworld noise settings.
    NoJar(Vec<PathBuf>),
    Io(PathBuf, std::io::Error),
    Zip(PathBuf, zip::result::ZipError),
    Json(String, serde_json::Error),
    /// A file or field the jar was expected to hold is absent or has another shape.
    Malformed(String),
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoJar(tried) => write!(
                f,
                "no Minecraft 1.21.11 jar with worldgen data found; set MC_JAR to one. tried: {tried:?}"
            ),
            Self::Io(path, why) => write!(f, "cannot read {}: {why}", path.display()),
            Self::Zip(path, why) => write!(f, "cannot read {} as a jar: {why}", path.display()),
            Self::Json(entry, why) => write!(f, "{entry} is not valid JSON: {why}"),
            Self::Malformed(why) => write!(f, "unexpected worldgen data: {why}"),
        }
    }
}

impl std::error::Error for DataError {}

/// Where the concentric-rings stronghold placement puts its positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingsPlacement {
    pub distance: i32,
    pub spread: i32,
    pub count: i32,
}

/// Everything the climate sampler and the stronghold search need from the jar.
#[derive(Debug)]
pub struct WorldgenData {
    noises: HashMap<String, NoiseParameters>,
    density_functions: HashMap<String, Value>,
    router: Value,
    pub rings: RingsPlacement,
    /// Biome names without namespace.
    pub preferred_biomes: HashSet<String>,
}

impl WorldgenData {
    /// The data of the first usable jar: `MC_JAR`, then the loom caches. Cached after the first call.
    pub fn global() -> Result<&'static Self, &'static DataError> {
        static DATA: OnceLock<Result<WorldgenData, DataError>> = OnceLock::new();
        DATA.get_or_init(|| {
            let candidates = candidate_jars();
            let mut malformed = None;
            for path in &candidates {
                if path.is_file() {
                    match Self::load(path) {
                        Ok(data) => return Ok(data),
                        Err(DataError::Malformed(why)) => malformed = Some(why),
                        Err(other) => return Err(other),
                    }
                }
            }
            Err(malformed.map_or(DataError::NoJar(candidates), DataError::Malformed))
        })
        .as_ref()
    }

    /// Reads one jar; `Malformed` when it lacks the 1.21.11 overworld data.
    pub fn load(jar: &Path) -> Result<Self, DataError> {
        let file = File::open(jar).map_err(|why| DataError::Io(jar.to_owned(), why))?;
        let mut archive =
            ZipArchive::new(file).map_err(|why| DataError::Zip(jar.to_owned(), why))?;

        let mut noises = HashMap::new();
        let mut density_functions = HashMap::new();
        let mut tags = HashMap::new();
        let mut router = None;
        let mut rings_json = None;
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|why| DataError::Zip(jar.to_owned(), why))?;
            let Ok(name) = entry.name().map(|name| name.into_owned()) else {
                continue;
            };
            let in_scope = (name.starts_with(NOISE_DIR)
                || name.starts_with(DENSITY_DIR)
                || name.starts_with(BIOME_TAG_DIR)
                || name == NOISE_SETTINGS
                || name == STRONGHOLD_SET)
                && name.ends_with(".json");
            if !in_scope {
                continue;
            }
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .map_err(|why| DataError::Io(jar.to_owned(), why))?;
            let value: Value =
                serde_json::from_str(&text).map_err(|why| DataError::Json(name.clone(), why))?;
            if let Some(key) = name.strip_prefix(NOISE_DIR) {
                noises.insert(
                    stem(key),
                    noise_parameters(&value)
                        .ok_or_else(|| DataError::Malformed(format!("noise {name}")))?,
                );
            } else if let Some(key) = name.strip_prefix(DENSITY_DIR) {
                density_functions.insert(stem(key), value);
            } else if let Some(key) = name.strip_prefix(BIOME_TAG_DIR) {
                tags.insert(stem(key), value);
            } else if name == NOISE_SETTINGS {
                router = value.get("noise_router").cloned();
                if value.get("legacy_random_source").and_then(Value::as_bool) != Some(false) {
                    return Err(DataError::Malformed(
                        "the overworld uses the legacy random source".to_owned(),
                    ));
                }
            } else {
                rings_json = Some(value);
            }
        }

        let missing = |what: &str| DataError::Malformed(format!("{} has no {what}", jar.display()));
        let router = router.ok_or_else(|| missing("overworld noise settings"))?;
        let rings_json = rings_json.ok_or_else(|| missing("stronghold structure set"))?;
        let placement = &rings_json["placement"];
        let int = |field: &str| {
            placement[field]
                .as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(|| DataError::Malformed(format!("strongholds placement {field}")))
        };
        let rings = RingsPlacement {
            distance: int("distance")?,
            spread: int("spread")?,
            count: int("count")?,
        };
        let tag = placement["preferred_biomes"]
            .as_str()
            .and_then(|tag| tag.strip_prefix('#'))
            .ok_or_else(|| DataError::Malformed("strongholds preferred_biomes".to_owned()))?;
        let mut preferred_biomes = HashSet::new();
        expand_tag(tag, &tags, &mut preferred_biomes)?;

        Ok(Self {
            noises,
            density_functions,
            router,
            rings,
            preferred_biomes,
        })
    }

    pub fn noise(&self, name: &str) -> Option<&NoiseParameters> {
        self.noises.get(strip_namespace(name))
    }

    pub fn density_function(&self, name: &str) -> Option<&Value> {
        self.density_functions.get(strip_namespace(name))
    }

    /// One entry of the overworld noise router, such as `temperature`.
    pub fn router_entry(&self, name: &str) -> Option<&Value> {
        self.router.get(name)
    }
}

pub fn strip_namespace(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

fn stem(path: &str) -> String {
    path.strip_suffix(".json").unwrap_or(path).to_owned()
}

fn noise_parameters(value: &Value) -> Option<NoiseParameters> {
    Some(NoiseParameters {
        first_octave: i32::try_from(value.get("firstOctave")?.as_i64()?).ok()?,
        amplitudes: value
            .get("amplitudes")?
            .as_array()?
            .iter()
            .map(Value::as_f64)
            .collect::<Option<_>>()?,
    })
}

fn expand_tag(
    tag: &str,
    tags: &HashMap<String, Value>,
    into: &mut HashSet<String>,
) -> Result<(), DataError> {
    let values = tags
        .get(strip_namespace(tag))
        .and_then(|tag| tag.get("values"))
        .and_then(Value::as_array)
        .ok_or_else(|| DataError::Malformed(format!("biome tag {tag}")))?;
    for value in values {
        let entry = value
            .as_str()
            .ok_or_else(|| DataError::Malformed(format!("biome tag {tag} entry")))?;
        match entry.strip_prefix('#') {
            Some(nested) => expand_tag(nested, tags, into)?,
            None => {
                into.insert(strip_namespace(entry).to_owned());
            }
        }
    }
    Ok(())
}

fn candidate_jars() -> Vec<PathBuf> {
    if let Some(explicit) = std::env::var_os("MC_JAR") {
        return vec![PathBuf::from(explicit)];
    }
    let mut jars = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let cache = Path::new(&home).join(".gradle/caches/fabric-loom/1.21.11");
        jars.push(cache.join("minecraft-merged.jar"));
        jars.push(cache.join("minecraft-extracted_server.jar"));
    }
    jars
}
