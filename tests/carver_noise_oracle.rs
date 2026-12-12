//! The state of cells after the noise stage and after the carvers, against chunks recorded from
//! the real game (`run_oracle.sh` with `--carve-detail --noise-detail`).
//!
//! Each fixture chunk lists the game's non-stone cells after the noise fill, the beardifier pieces
//! and junctions it used, and the cells the carvers claimed. Needs the local 1.21.11 jar.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

use std::collections::HashMap;

use assert2::check;
use seedcrack::carver::{
    Adaptation, Beardifier, Carvers, CellState, NoiseBlock, PreCarver, TerrainPiece,
};
use seedcrack::stronghold::ChunkPos;
use serde_json::Value;

const FIXTURE: &str = include_str!("data/carver_oracle/stages.json");

fn int(value: &Value) -> i32 {
    i32::try_from(value.as_i64().expect("integer")).expect("fits i32")
}

fn names(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .expect("names")
        .iter()
        .map(|name| {
            name.as_str()
                .expect("name")
                .trim_start_matches("minecraft:")
        })
        .collect()
}

fn adaptation(name: &str) -> Adaptation {
    match name {
        "BURY" => Adaptation::Bury,
        "BEARD_THIN" => Adaptation::BeardThin,
        "BEARD_BOX" => Adaptation::BeardBox,
        "ENCAPSULATE" => Adaptation::Encapsulate,
        other => panic!("unknown terrain adjustment {other}"),
    }
}

fn noise_block(name: &str) -> NoiseBlock {
    match name {
        "air" | "cave_air" => NoiseBlock::Air,
        "water" => NoiseBlock::Water,
        "lava" => NoiseBlock::Lava,
        "stone" | "deepslate" => NoiseBlock::Stone,
        "copper_ore" => NoiseBlock::Vein("minecraft:copper_ore"),
        "raw_copper_block" => NoiseBlock::Vein("minecraft:raw_copper_block"),
        "granite" => NoiseBlock::Vein("minecraft:granite"),
        "deepslate_iron_ore" => NoiseBlock::Vein("minecraft:deepslate_iron_ore"),
        "raw_iron_block" => NoiseBlock::Vein("minecraft:raw_iron_block"),
        "tuff" => NoiseBlock::Vein("minecraft:tuff"),
        other => panic!("unexpected noise block {other}"),
    }
}

fn state(block: &str) -> bool {
    matches!(block, "air" | "cave_air")
}

#[test]
#[expect(clippy::too_many_lines, reason = "one linear pass over the fixture")]
fn noise_and_carver_states_match_recorded_game_chunks() {
    let fixtures: Vec<Value> = serde_json::from_str(FIXTURE).expect("fixture json");
    let (mut noise_air, mut noise_water, mut veins, mut carved_air, mut foreign) = (0, 0, 0, 0, 0);
    for fixture in &fixtures {
        let seed = fixture["seed"].as_i64().expect("seed");
        let (cx, cz) = (int(&fixture["cx"]), int(&fixture["cz"]));
        let chunk = ChunkPos::new(cx, cz);

        let noise = &fixture["noise"];
        let noise_names = names(&noise["blocks"]);
        let mut game_noise: HashMap<[i32; 3], &str> = HashMap::new();
        for entry in noise["cells"].as_array().expect("cells").chunks(4) {
            game_noise.insert(
                [int(&entry[0]), int(&entry[1]), int(&entry[2])],
                noise_names[usize::try_from(int(&entry[3])).expect("block")],
            );
        }

        let carve = &fixture["carve"];
        let carve_names = names(&carve["blocks"]);
        let mut game_pre: HashMap<[i32; 3], &str> = HashMap::new();
        for entry in carve["odd_pre"].as_array().expect("odd_pre").chunks(4) {
            game_pre.insert(
                [int(&entry[0]), int(&entry[1]), int(&entry[2])],
                carve_names[usize::try_from(int(&entry[3])).expect("block")],
            );
        }
        let mut game_final: HashMap<[i32; 3], &str> = HashMap::new();
        for entry in carve["cells"].as_array().expect("cells").chunks(6) {
            game_final.insert(
                [int(&entry[0]), int(&entry[1]), int(&entry[2])],
                carve_names[usize::try_from(int(&entry[5])).expect("block")],
            );
        }

        let pieces: Vec<TerrainPiece> = noise["beard"]["pieces"]
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|piece| TerrainPiece {
                        min: [int(&piece[1]), int(&piece[2]), int(&piece[3])],
                        max: [int(&piece[4]), int(&piece[5]), int(&piece[6])],
                        adaptation: adaptation(piece[0].as_str().expect("kind")),
                        ground_level_delta: int(&piece[7]),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let junctions: Vec<[i32; 3]> = noise["beard"]["junctions"]
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|j| [int(&j[0]), int(&j[1]), int(&j[2])])
                    .collect()
            })
            .unwrap_or_default();
        foreign += usize::from(fixture["foreign_pieces"].as_u64() > Some(0));

        let mut positions: Vec<[i32; 3]> = Vec::new();
        for b in fixture["boxes"].as_array().expect("boxes") {
            let b: Vec<i32> = b.as_array().expect("box").iter().map(int).collect();
            for x in b[0].max(cx * 16)..=b[3].min(cx * 16 + 15) {
                for z in b[2].max(cz * 16)..=b[5].min(cz * 16 + 15) {
                    for y in b[1].max(-63)..=b[4] {
                        positions.push([x, y, z]);
                    }
                }
            }
        }
        positions.sort_unstable();
        positions.dedup();

        let mut carvers = Carvers::try_new(seed).expect("carvers");
        let reports = carvers.cell_blocks(
            chunk,
            &positions,
            &Beardifier::new(chunk, &pieces, &junctions),
        );
        for (position, report) in positions.iter().zip(&reports) {
            let game = game_noise.get(position).copied().unwrap_or("stone");
            check!(
                report.noise == noise_block(game),
                "seed {seed} cell {position:?} noise stage: game {game}, rust {:?}",
                report.noise
            );
            noise_air += usize::from(state(game));
            noise_water += usize::from(game == "water");
            veins += usize::from(matches!(report.noise, NoiseBlock::Vein(_)));

            let before = game_pre.get(position).copied().unwrap_or("stone");
            let after = game_final.get(position).copied().unwrap_or(before);
            let expected = match after {
                "air" | "cave_air" => 0,
                "water" => 1,
                "lava" => 2,
                _ => 3,
            };
            let got = match report.state {
                CellState::Air(_) => 0,
                CellState::Water => 1,
                CellState::Lava => 2,
                CellState::Solid => 3,
            };
            check!(
                got == expected,
                "seed {seed} cell {position:?} after carvers: pre {before}, game {after}, rust {:?}",
                report.state
            );
            carved_air += usize::from(expected == 0 && !matches!(report.pre, PreCarver::Air));
        }
    }
    check!(noise_air > 100);
    check!(noise_water > 10);
    check!(veins > 100);
    check!(carved_air > 0);
    check!(foreign > 0);
}
