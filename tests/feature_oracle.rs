//! The feature ports against what the real game did (`scripts/ground-truth/run_oracle.sh run
//! --feature-out ...`). Needs the local 1.21.11 jar like the other ground-truth tests.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

mod common {
    pub mod feature_oracle;
    pub mod mineshaft_oracle;
}

use assert2::{assert, check};
use common::feature_oracle::{Deco, order_case, replay};
use common::mineshaft_oracle::{Snapshot, parse_dump};
use seedcrack::features::order::spider_order;
use seedcrack::features::{Decorator, FeatureData};
use seedcrack::stronghold::ChunkPos;
use seedcrack::structures::mineshaft::Mineshafts;
use std::collections::{HashMap, HashSet};

const DECORATIONS: &str = include_str!("data/feature_oracle/decorations.jsonl");
const ORDER: &str = include_str!("data/feature_oracle/order.jsonl");
const MINESHAFTS: &str = include_str!("data/mineshaft_oracle/chunks.jsonl");

const FEATURE_INDEX: &str = include_str!("data/feature_oracle/feature_index.json");

#[test]
fn feature_order_matches_the_game() {
    let data = FeatureData::global().expect("worldgen data");
    let game: Vec<Vec<String>> = serde_json::from_str(FEATURE_INDEX).expect("fixture");
    assert!(data.steps.len() == game.len());
    for (step, expected) in game.iter().enumerate() {
        let ours: Vec<String> = data.steps[step]
            .features
            .iter()
            .map(|name| format!("minecraft:{name}"))
            .collect();
        check!(&ours == expected, "step {step}");
    }
}

#[test]
fn a_spider_corridor_makes_its_chunk_depend_on_decoration_order() {
    let seeds = parse_dump(MINESHAFTS.lines().map(str::to_owned));
    let seed = -6_658_595_330_333_916_993;
    let dump = &seeds[&seed];
    let places = &dump.chunks[&(-144, -51)];
    let chunk = ChunkPos::new(-144, -51);
    let terrain = Snapshot::from_place(&places[0]);
    let surfaces: HashMap<(i32, i32), i32> = dump
        .starts
        .iter()
        .filter_map(|start| {
            let [x, _, z] = start.bounds().center();
            start.surface_height.map(|height| ((x, z), height))
        })
        .collect();
    let mut surface = |x: i32, z: i32| surfaces.get(&(x, z)).copied().unwrap_or(63);

    let mut mineshafts = Mineshafts::try_new(seed).expect("worldgen data");
    let written = mineshafts.decorate(chunk, &terrain, &mut surface, &HashSet::new());
    let watch: Vec<[i32; 3]> = written.cells().map(|(pos, _)| pos).collect();
    let order = spider_order(&mut mineshafts, chunk, &terrain, &mut surface, &watch);
    assert!(!order.corridors.is_empty());
    assert!(order.is_order_dependent());
}

#[test]
fn ported_features_write_what_the_game_wrote() {
    let mut decorations = 0;
    let mut placed: HashMap<String, usize> = HashMap::new();
    for line in DECORATIONS.lines() {
        let deco: Deco = serde_json::from_str(line).expect("fixture");
        let mut decorator = Decorator::try_new(deco.seed).expect("worldgen data");
        let report = replay(&deco, &mut decorator);
        decorations += 1;
        check!(report.unplanned.is_empty(), "{:?}", report.unplanned);
        for call in &report.calls {
            check!(call.exact, "{}: {:?}", call.name, call.first_diff);
            check!(call.outside_reads == 0, "{}", call.name);
            if call.placed_game {
                *placed.entry(call.name.clone()).or_default() += 1;
            }
        }
    }
    check!(decorations == 5);
    for feature in [
        "amethyst_geode",
        "monster_room",
        "monster_room_deep",
        "lake_lava_underground",
    ] {
        check!(placed.get(feature).copied().unwrap_or(0) >= 1, "{feature}");
    }
}

#[test]
fn decoration_order_analysis_matches_the_games_two_orders() {
    let mut decos = Vec::new();
    let mut runs: HashMap<(i64, i64, String), serde_json::Value> = HashMap::new();
    for line in ORDER.lines() {
        let value: serde_json::Value = serde_json::from_str(line).expect("fixture");
        if value["kind"] == "deco" {
            decos.push(serde_json::from_str::<Deco>(line).expect("deco"));
        } else {
            let key = (
                value["seed"].as_i64().unwrap(),
                value["index"].as_i64().unwrap(),
                value["order"].as_str().unwrap().to_owned(),
            );
            runs.insert(key, value);
        }
    }
    check!(decos.len() == 2);
    let (mut order_dependent, mut deterministic) = (0, 0);
    for deco in &decos {
        let run = |order: &str| {
            runs.iter()
                .find(|((seed, _, o), v)| {
                    *seed == deco.seed
                        && o == order
                        && v["chunks"][0]["cx"] == deco.cx
                        && v["chunks"][0]["cz"] == deco.cz
                })
                .map(|(_, v)| v)
                .expect("stronghold record")
        };
        let mut decorator = Decorator::try_new(deco.seed).expect("worldgen data");
        let case =
            order_case(&mut decorator, deco, run("iso"), run("nbr"), None).expect("shell cells");
        check!(case.iso_exact, "{:?}", case.iso_mismatch);
        if case.differs {
            order_dependent += 1;
            check!(case.flagged_by_features);
        } else {
            deterministic += 1;
            check!(!case.flagged);
        }
        check!(case.nbr_in_set.or(case.nbr_in_set_unmodelled) == Some(true));
    }
    check!(order_dependent == 1);
    check!(deterministic == 1);
}
