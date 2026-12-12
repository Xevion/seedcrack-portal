//! The carver port against chunks the real game carved, recorded by the draw oracle
//! (`scripts/ground-truth/run_oracle.sh` with `--carve-detail`).
//!
//! Each fixture chunk lists the cells inside stronghold piece boxes that some carve call visited,
//! with the carver, its source chunk and the block before and after carving. Every other cell of
//! those boxes was not visited. Needs the local 1.21.11 jar like the other ground-truth tests.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

use std::collections::HashMap;

use assert2::check;
use seedcrack::carver::{CarverConfig, Carvers, CellOutcome};
use seedcrack::stronghold::ChunkPos;
use serde_json::Value;

const FIXTURE: &str = include_str!("data/carver_oracle/chunks.json");

fn int(value: &Value) -> i32 {
    i32::try_from(value.as_i64().expect("integer")).expect("fits i32")
}

/// The carvers' view of what happened to a block, when the game's before and after differ or not.
fn game_outcome(pre: &str, post: &str) -> CellOutcome {
    if pre == post {
        return CellOutcome::Unchanged;
    }
    match post {
        "air" => CellOutcome::Air,
        "water" => CellOutcome::Water,
        "lava" => CellOutcome::Lava,
        other => panic!("{pre} became {other}"),
    }
}

#[test]
fn carvers_match_recorded_game_chunks() {
    let config = CarverConfig::global().expect("worldgen data");
    let fixtures: Vec<Value> = serde_json::from_str(FIXTURE).expect("fixture json");
    check!(fixtures.len() >= 8);
    let mut claimed_total = 0;
    for fixture in &fixtures {
        let seed = fixture["seed"].as_i64().expect("seed");
        let (cx, cz) = (int(&fixture["cx"]), int(&fixture["cz"]));
        let blocks: Vec<&str> = fixture["blocks"]
            .as_array()
            .expect("blocks")
            .iter()
            .map(|name| name.as_str().expect("name"))
            .collect();
        let claimers: Vec<(usize, ChunkPos)> = fixture["claimers"]
            .as_array()
            .expect("claimers")
            .iter()
            .map(|entry| {
                let name = entry[0].as_str().expect("carver name");
                let carver = config
                    .carvers
                    .iter()
                    .position(|(known, _)| known == name)
                    .expect("known carver");
                (carver, ChunkPos::new(int(&entry[1]), int(&entry[2])))
            })
            .collect();

        let mut watched: HashMap<[i32; 3], Option<(usize, &str, &str)>> = HashMap::new();
        for b in fixture["boxes"].as_array().expect("boxes") {
            let b: Vec<i32> = b.as_array().expect("box").iter().map(int).collect();
            for x in b[0].max(cx * 16)..=b[3].min(cx * 16 + 15) {
                for z in b[2].max(cz * 16)..=b[5].min(cz * 16 + 15) {
                    for y in b[1].max(-63)..=b[4] {
                        watched.insert([x, y, z], None);
                    }
                }
            }
        }
        for cell in fixture["cells"].as_array().expect("cells").chunks(6) {
            let slot = watched
                .get_mut(&[int(&cell[0]), int(&cell[1]), int(&cell[2])])
                .expect("claimed cell inside a box");
            let pre = blocks[usize::try_from(int(&cell[4])).expect("pre")];
            let post = blocks[usize::try_from(int(&cell[5])).expect("post")];
            *slot = Some((usize::try_from(int(&cell[3])).expect("claimer"), pre, post));
        }

        let mut carvers = Carvers::try_new(seed).expect("carvers");
        let claims = carvers.claims(ChunkPos::new(cx, cz));
        for (&[x, y, z], game) in &watched {
            let rust = claims
                .claim_at(x, y, z)
                .map(|claim| (claim.carver, claim.source));
            check!(
                rust == game.map(|(slot, ..)| claimers[slot]),
                "seed {seed} cell ({x},{y},{z})"
            );
        }

        let (positions, expected): (Vec<[i32; 3]>, Vec<(&str, &str)>) = watched
            .iter()
            .filter_map(|(cell, game)| game.map(|(_, pre, post)| (*cell, (pre, post))))
            .unzip();
        claimed_total += positions.len();
        let pre_of: HashMap<[i32; 3], &str> = positions
            .iter()
            .copied()
            .zip(expected.iter().map(|(pre, _)| *pre))
            .collect();
        let outcomes = carvers.classify(&claims, &positions, |x, y, z| {
            config.replaceable.contains(pre_of[&[x, y, z]])
        });
        for ((cell, outcome), (pre, post)) in positions.iter().zip(outcomes).zip(expected) {
            // Water that stays water looks the same whether or not the carver touched it.
            let same_block = pre == "water" && post == "water" && outcome == CellOutcome::Water;
            check!(
                outcome == game_outcome(pre, post) || same_block,
                "seed {seed} cell {cell:?} {pre}->{post}"
            );
        }
    }
    check!(claimed_total > 1000);
}
