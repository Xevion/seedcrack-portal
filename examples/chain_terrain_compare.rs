//! Compares the chain's carved terrain with the game's block snapshots of the portal chunks.
//!
//! usage: `chain_terrain_compare ISO_JSONL DECO_JSONL [--limit N] [--verbose] [--near X,Y,Z]`
//!
//! `DECO_JSONL` comes from `run_oracle.sh run --order iso --feature-snap 2 --feature-out FILE`
//! (the record of each stronghold's first portal chunk holds the 5x5 chunks around it as the
//! carvers left them). Every cell of the recorded window and both worldgen heightmaps of every
//! column are compared, flags exactly.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::print_stdout,
    reason = "throwaway tool: fail loudly on bad input"
)]

#[path = "../tests/common/feature_oracle.rs"]
mod oracle;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};

use oracle::{Deco, Snapshot};
use seedcrack::carver::{Adaptation, Carvers, TerrainPiece};
use seedcrack::certify::ChainTerrain;
use seedcrack::features::FeatureTerrain;
use seedcrack::stronghold_gen::generate_stronghold;
use seedcrack::structures::jigsaw::JigsawStarts;
use serde_json::Value;

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "--verbose");
    let near: Option<Vec<i32>> =
        flag(&args, "--near").map(|v| v.split(',').map(|n| n.parse().unwrap()).collect());
    let limit: usize = flag(&args, "--limit").map_or(usize::MAX, |v| v.parse().unwrap());
    let mut firsts: HashMap<(i64, i32, i32), (i64, [i32; 2])> = HashMap::new();
    for line in BufReader::new(std::fs::File::open(&args[0]).unwrap()).lines() {
        let record: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if record.get("chunks").is_none() || record.get("error").is_some() {
            continue;
        }
        let first = &record["chunks"][0];
        firsts.insert(
            (
                record["seed"].as_i64().unwrap(),
                first["cx"].as_i64().unwrap() as i32,
                first["cz"].as_i64().unwrap() as i32,
            ),
            (
                record["index"].as_i64().unwrap(),
                [
                    record["start"][0].as_i64().unwrap() as i32,
                    record["start"][1].as_i64().unwrap() as i32,
                ],
            ),
        );
    }
    let (mut done, mut cells, mut wrong, mut height_wrong, mut columns) = (0, 0_u64, 0_u64, 0, 0);
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let mut class_wrong = 0_u64;
    let mut height_deltas: BTreeMap<(i32, i32), u64> = BTreeMap::new();
    let mut carvers: HashMap<i64, Carvers> = HashMap::new();
    let mut trial: HashMap<i64, (JigsawStarts, JigsawStarts)> = HashMap::new();
    for line in BufReader::new(std::fs::File::open(&args[1]).unwrap()).lines() {
        let line = line.unwrap();
        let Ok(deco) = serde_json::from_str::<Deco>(&line) else {
            continue;
        };
        let Some(&(index, start)) = firsts.get(&(deco.seed, deco.cx, deco.cz)) else {
            continue;
        };
        if done >= limit {
            break;
        }
        done += 1;
        carvers.retain(|&seed, _| seed == deco.seed);
        trial.retain(|&seed, _| seed == deco.seed);
        let carver = carvers
            .entry(deco.seed)
            .or_insert_with(|| Carvers::try_new(deco.seed).unwrap());
        let (t, c) = trial.entry(deco.seed).or_insert_with(|| {
            (
                JigsawStarts::trial_chambers(deco.seed).unwrap(),
                JigsawStarts::ancient_cities(deco.seed).unwrap(),
            )
        });
        let stronghold = generate_stronghold(deco.seed, start[0], start[1]);
        let pieces = stronghold
            .pieces
            .iter()
            .map(|piece| TerrainPiece {
                min: [piece.bb.min_x, piece.bb.min_y, piece.bb.min_z],
                max: [piece.bb.max_x, piece.bb.max_y, piece.bb.max_z],
                adaptation: Adaptation::Bury,
                ground_level_delta: 0,
            })
            .collect();
        let ours = ChainTerrain::new(carver, pieces, vec![t, c]);
        let game = Snapshot::new(&deco);
        let names: HashMap<u64, &str> = deco.palette.iter().map(|e| (e.f, e.n.as_str())).collect();
        let mut shown = 0;
        for chunk in &deco.region.chunks {
            for z in chunk.cz * 16..chunk.cz * 16 + 16 {
                for x in chunk.cx * 16..chunk.cx * 16 + 16 {
                    columns += 1;
                    let (a, b) = (game.world_surface_wg(x, z), ours.world_surface_wg(x, z));
                    let (c2, d) = (game.ocean_floor_wg(x, z), ours.ocean_floor_wg(x, z));
                    if a != b || c2 != d {
                        height_wrong += 1;
                        *height_deltas.entry((a - b, c2 - d)).or_default() += 1;
                        if verbose && shown < 6 {
                            println!(
                                "HEIGHT ({x},{z}) surface game {a} port {b}, floor game {c2} port {d}"
                            );
                            shown += 1;
                        }
                    }
                    for y in deco.region.y_lo..=deco.region.y_hi {
                        cells += 1;
                        let (g, r) = (game.block(x, y, z), ours.block(x, y, z));
                        if let Some(n) = &near
                            && g != r
                            && (x - n[0]).abs() <= 6
                            && (y - n[1]).abs() <= 6
                            && (z - n[2]).abs() <= 6
                        {
                            println!(
                                "NEAR ({x},{y},{z}) game {} port {}",
                                names.get(&g.0).copied().unwrap_or("?"),
                                ours.state_at(x, y, z)
                            );
                        }
                        if g != r {
                            wrong += 1;
                            let class = |f: seedcrack::features::XFlags| {
                                (f.is_air(), f.is_liquid(), f.0 >> 32 & 1)
                            };
                            class_wrong += u64::from(class(g) != class(r));
                            let kind = format!(
                                "game {} port {}",
                                names.get(&g.0).copied().unwrap_or("?"),
                                ours.state_at(x, y, z)
                            );
                            *kinds.entry(kind).or_default() += 1;
                            if verbose && shown < 12 {
                                println!(
                                    "CELL seed {} idx {index} ({x},{y},{z}) game {:#x} port {:#x} {}",
                                    deco.seed,
                                    g.0,
                                    r.0,
                                    ours.state_at(x, y, z)
                                );
                                shown += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    println!(
        "portal chunks {done}: cells {cells}, wrong {wrong} (of which air, liquid or solid class differs: {class_wrong}); columns {columns}, heightmap wrong {height_wrong}"
    );
    for ((surface, floor), count) in &height_deltas {
        println!("  heightmap delta (surface {surface}, floor {floor}): {count} columns");
    }
    for (kind, count) in &kinds {
        println!("  {kind}: {count}");
    }
}
