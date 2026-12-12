//! Rust-side predictions for the draw oracle (`tests/java/StrongholdDrawOracle.java`).
//!
//! Reads JSON lines with `seed`, `index` and `start` ([chunk x, chunk z]) from stdin or the first
//! argument, and writes one JSON line each with the generated layout and the predicted draw offset
//! per portal chunk, generated at the start chunk the game really used. An optional `offsets` array
//! of `{cx, cz, offset}` adds the 12 eye rolls the decoration stream gives at those offsets.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "throwaway tool: fail loudly on bad input"
)]

use std::io::{BufRead, BufReader, Write};

use seedcrack::stronghold_gen::{generate_stronghold, portal_eye_requirements};
use seedcrack::{WorldgenRandom, generate_stronghold_positions};
use serde_json::{Value, json};

/// Eye rolls `[0, 12)` of the stream that starts `offset` draws into the chunk's feature stream.
fn eye_rolls_at(seed: i64, cx: i32, cz: i32, offset: u32) -> Vec<bool> {
    let mut rng = WorldgenRandom::new(0);
    let decoration = rng.set_decoration_seed(seed, cx * 16, cz * 16);
    rng.set_feature_seed(decoration, 19, 4);
    for _ in 0..offset {
        rng.next_float();
    }
    (0..12).map(|_| rng.next_float() > 0.9).collect()
}

fn main() {
    let input: Box<dyn BufRead> = match std::env::args().nth(1) {
        Some(path) => Box::new(BufReader::new(
            std::fs::File::open(path).expect("open input"),
        )),
        None => Box::new(BufReader::new(std::io::stdin())),
    };
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for line in input.lines() {
        let line = line.expect("read line");
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = serde_json::from_str(&line).expect("parse line");
        let seed = req["seed"].as_i64().expect("seed");
        let index = usize::try_from(req["index"].as_i64().expect("index")).expect("index");
        let start = req["start"].as_array().expect("start");
        let (cx, cz) = (
            i32::try_from(start[0].as_i64().expect("cx")).expect("cx"),
            i32::try_from(start[1].as_i64().expect("cz")).expect("cz"),
        );

        let ring = generate_stronghold_positions(seed)[index];
        let sh = generate_stronghold(seed, cx, cz);
        let pieces: Vec<Value> = sh
            .pieces
            .iter()
            .map(|p| {
                json!({
                    "id": p.kind.id(),
                    "bb": [p.bb.min_x, p.bb.min_y, p.bb.min_z, p.bb.max_x, p.bb.max_y, p.bb.max_z],
                    "o": format!("{:?}", p.orientation).to_lowercase(),
                })
            })
            .collect();
        let chunks: Vec<Value> = portal_eye_requirements(&sh)
            .iter()
            .map(|r| {
                json!({
                    "cx": r.chunk_x,
                    "cz": r.chunk_z,
                    "offset": r.draw_offset,
                    "mask": r.eye_mask,
                })
            })
            .collect();
        let rolls: Vec<Value> = req["offsets"]
            .as_array()
            .map(|offs| {
                offs.iter()
                    .map(|o| {
                        let ocx = i32::try_from(o["cx"].as_i64().expect("cx")).expect("cx");
                        let ocz = i32::try_from(o["cz"].as_i64().expect("cz")).expect("cz");
                        let off = u32::try_from(o["offset"].as_i64().expect("offset")).expect("offset");
                        json!({"cx": ocx, "cz": ocz, "offset": off, "rolls": eye_rolls_at(seed, ocx, ocz, off)})
                    })
                    .collect()
            })
            .unwrap_or_default();
        let line = json!({
            "seed": seed,
            "index": index,
            "start": [cx, cz],
            "ring_rust": [ring.x, ring.z],
            "portal": sh.portal_room,
            "pieces": pieces,
            "chunks": chunks,
            "rolls": rolls,
        });
        writeln!(out, "{line}").expect("write line");
    }
}
