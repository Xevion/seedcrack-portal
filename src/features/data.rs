//! Worldgen JSON that drives feature placement, read at runtime from the local Minecraft jar.
//!
//! Holds each biome's feature list per decoration step, the placed and configured feature
//! definitions, and the global per-step feature order (`FeatureSorter.buildFeaturesPerStep`) whose
//! positions seed every feature's random.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::Value;
use snafu::ResultExt;
use zip::ZipArchive;

use crate::biome::data::{DataError, candidate_jars, data_error, malformed, strip_namespace};
use crate::biome::overworld_parameters;

const BIOME_DIR: &str = "data/minecraft/worldgen/biome/";
const PLACED_DIR: &str = "data/minecraft/worldgen/placed_feature/";
const CONFIGURED_DIR: &str = "data/minecraft/worldgen/configured_feature/";

/// The global feature order of one decoration step.
#[derive(Debug, Clone, Default)]
pub struct StepFeatures {
    /// Placed feature names (without namespace) in index order.
    pub features: Vec<String>,
    lookup: HashMap<String, usize>,
}

impl StepFeatures {
    /// The feature's index in the step, which seeds its random.
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.lookup.get(strip_namespace(name)).copied()
    }
}

/// Everything the feature ports read from the jar.
#[derive(Debug)]
pub struct FeatureData {
    /// Per biome (without namespace) and decoration step, the placed feature names in JSON order.
    pub biome_features: HashMap<String, Vec<Vec<String>>>,
    /// The same, as sets, for the biome filter.
    biome_sets: HashMap<String, Vec<HashSet<String>>>,
    placed: HashMap<String, Value>,
    configured: HashMap<String, Value>,
    /// One entry per decoration step, in the order the overworld sorter produces.
    pub steps: Vec<StepFeatures>,
}

impl FeatureData {
    /// The data of the first usable jar (`MC_JAR`, then the loom caches), loaded once.
    pub fn global() -> Result<&'static Self, &'static DataError> {
        static DATA: OnceLock<Result<FeatureData, DataError>> = OnceLock::new();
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

    pub fn load(jar: &Path) -> Result<Self, DataError> {
        let file = File::open(jar).context(data_error::Io { path: jar })?;
        let mut archive = ZipArchive::new(file).context(data_error::Zip { path: jar })?;
        let mut biome_features: HashMap<String, Vec<Vec<String>>> = HashMap::new();
        let mut placed = HashMap::new();
        let mut configured = HashMap::new();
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
            if !is_json
                || !(name.starts_with(BIOME_DIR)
                    || name.starts_with(PLACED_DIR)
                    || name.starts_with(CONFIGURED_DIR))
            {
                continue;
            }
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .context(data_error::Io { path: jar })?;
            let value: Value =
                serde_json::from_str(&text).context(data_error::Json { entry: &name })?;
            if let Some(key) = name.strip_prefix(BIOME_DIR) {
                let steps = value["features"]
                    .as_array()
                    .ok_or_else(|| malformed(format!("biome {name} has no features")))?
                    .iter()
                    .map(|step| {
                        step.as_array().map(|list| {
                            list.iter()
                                .filter_map(Value::as_str)
                                .map(|feature| strip_namespace(feature).to_owned())
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| malformed(format!("biome {name} feature steps")))?;
                biome_features.insert(stem(key), steps);
            } else if let Some(key) = name.strip_prefix(PLACED_DIR) {
                placed.insert(stem(key), value);
            } else if let Some(key) = name.strip_prefix(CONFIGURED_DIR) {
                configured.insert(stem(key), value);
            }
        }

        let mut order: Vec<&'static str> = Vec::new();
        let mut seen = HashSet::new();
        for (_, biome) in overworld_parameters() {
            if seen.insert(biome) {
                order.push(biome);
            }
        }
        let mut per_biome = Vec::with_capacity(order.len());
        for biome in &order {
            per_biome.push(
                biome_features
                    .get(*biome)
                    .ok_or_else(|| malformed(format!("no biome file for {biome}")))?,
            );
        }
        let steps = build_features_per_step(&per_biome)?;
        let biome_sets = biome_features
            .iter()
            .map(|(name, steps)| {
                (
                    name.clone(),
                    steps
                        .iter()
                        .map(|step| step.iter().cloned().collect())
                        .collect(),
                )
            })
            .collect();
        Ok(Self {
            biome_features,
            biome_sets,
            placed,
            configured,
            steps,
        })
    }

    /// The placed feature's JSON.
    pub fn placed(&self, name: &str) -> Option<&Value> {
        self.placed.get(strip_namespace(name))
    }

    /// A configured feature's JSON.
    pub fn configured(&self, name: &str) -> Option<&Value> {
        self.configured.get(strip_namespace(name))
    }

    /// `BiomeGenerationSettings.hasFeature`: whether the biome lists the placed feature in any step.
    pub fn biome_has_feature(&self, biome: &str, feature: &str) -> bool {
        self.biome_sets
            .get(strip_namespace(biome))
            .is_some_and(|steps| steps.iter().any(|step| step.contains(feature)))
    }

    /// The feature indices of one step a set of biomes holds, ascending: what a chunk attempts.
    pub fn step_indices<'a>(
        &self,
        biomes: impl IntoIterator<Item = &'a str>,
        step: usize,
    ) -> Vec<usize> {
        let Some(table) = self.steps.get(step) else {
            return Vec::new();
        };
        let mut indices = BTreeSet::new();
        for biome in biomes {
            if let Some(names) = self.biome_features.get(biome).and_then(|s| s.get(step)) {
                indices.extend(names.iter().filter_map(|name| table.index_of(name)));
            }
        }
        indices.into_iter().collect()
    }
}

fn stem(path: &str) -> String {
    path.strip_suffix(".json").unwrap_or(path).to_owned()
}

type Key = (usize, usize);

/// `FeatureSorter.buildFeaturesPerStep` over the biomes in their source order.
fn build_features_per_step(biomes: &[&Vec<Vec<String>>]) -> Result<Vec<StepFeatures>, DataError> {
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut names: HashMap<Key, &str> = HashMap::new();
    let mut graph: BTreeMap<Key, BTreeSet<Key>> = BTreeMap::new();
    let mut step_count = 0;
    for biome in biomes {
        step_count = step_count.max(biome.len());
        let mut flat: Vec<Key> = Vec::new();
        for (step, list) in biome.iter().enumerate() {
            for name in list {
                let next = ids.len();
                let id = *ids.entry(name.as_str()).or_insert(next);
                names.entry((step, id)).or_insert(name.as_str());
                flat.push((step, id));
            }
        }
        for (position, key) in flat.iter().enumerate() {
            let set = graph.entry(*key).or_default();
            if let Some(next) = flat.get(position + 1) {
                set.insert(*next);
            }
        }
    }

    let mut done: HashSet<Key> = HashSet::new();
    let mut in_progress: HashSet<Key> = HashSet::new();
    let mut sorted: Vec<Key> = Vec::new();
    let keys: Vec<Key> = graph.keys().copied().collect();
    for key in keys {
        if !done.contains(&key)
            && depth_first(&graph, &mut done, &mut in_progress, &mut sorted, key)
        {
            return Err(malformed("feature order cycle"));
        }
    }
    sorted.reverse();

    Ok((0..step_count)
        .map(|step| {
            let features: Vec<String> = sorted
                .iter()
                .filter(|key| key.0 == step)
                .map(|key| names[key].to_owned())
                .collect();
            let lookup = features
                .iter()
                .enumerate()
                .map(|(index, name)| (name.clone(), index))
                .collect();
            StepFeatures { features, lookup }
        })
        .collect())
}

/// `Graph.depthFirstSearch`: true when a cycle is found.
fn depth_first(
    graph: &BTreeMap<Key, BTreeSet<Key>>,
    done: &mut HashSet<Key>,
    in_progress: &mut HashSet<Key>,
    out: &mut Vec<Key>,
    node: Key,
) -> bool {
    if done.contains(&node) {
        return false;
    }
    if in_progress.contains(&node) {
        return true;
    }
    in_progress.insert(node);
    if let Some(children) = graph.get(&node) {
        for &child in children {
            if depth_first(graph, done, in_progress, out, child) {
                return true;
            }
        }
    }
    in_progress.remove(&node);
    done.insert(node);
    out.push(node);
    false
}
