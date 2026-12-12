//! Stronghold layout and portal eye offsets against pieces and frames recorded from a real
//! 1.21.11 server (`tests/data/stronghold_truth`).

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

use std::fs;
use std::path::Path;

use assert2::assert;
use seedcrack::WorldgenRandom;
use seedcrack::stronghold_gen::{
    Piece, PieceKind, Stronghold, generate_stronghold, portal_eye_requirements,
    portal_frame_positions,
};
use serde_json::Value;

struct TruthStronghold {
    seed: i64,
    start_chunk: (i32, i32),
    pieces: Vec<Value>,
    frames: Vec<Value>,
}

fn load_truth() -> Vec<TruthStronghold> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/stronghold_truth");
    let mut paths: Vec<_> = fs::read_dir(dir)
        .expect("truth directory")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();

    let mut out = Vec::new();
    for path in paths {
        let doc: Value = serde_json::from_str(&fs::read_to_string(&path).expect("read truth"))
            .expect("parse truth");
        let seed = doc["seed"].as_i64().expect("seed");
        for sh in doc["strongholds"].as_array().expect("strongholds") {
            let chunk = sh["start_chunk"].as_array().expect("start_chunk");
            out.push(TruthStronghold {
                seed,
                start_chunk: (
                    chunk[0].as_i64().expect("cx") as i32,
                    chunk[1].as_i64().expect("cz") as i32,
                ),
                pieces: sh["pieces"].as_array().expect("pieces").clone(),
                frames: sh["frames"].as_array().expect("frames").clone(),
            });
        }
    }
    out
}

fn flag(v: &Value, key: &str) -> bool {
    v[key].as_i64().expect(key) != 0
}

/// Describes the first way `piece` differs from the recorded `truth` piece, if any.
fn piece_diff(piece: &Piece, truth: &Value) -> Option<String> {
    let bb = &piece.bb;
    let ours = [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z];
    let theirs: Vec<i64> = truth["BB"]
        .as_array()
        .expect("BB")
        .iter()
        .map(|n| n.as_i64().expect("BB entry"))
        .collect();
    if ours.iter().zip(&theirs).any(|(&a, &b)| i64::from(a) != b) {
        return Some(format!("BB {ours:?} vs {theirs:?}"));
    }
    if truth["id"] != piece.kind.id() {
        return Some(format!("id {} vs {}", piece.kind.id(), truth["id"]));
    }
    if truth["O"].as_i64() != Some(piece.orientation.data_2d().into()) {
        return Some(format!("O {:?} vs {}", piece.orientation, truth["O"]));
    }
    if truth["GD"].as_i64() != Some(piece.gen_depth.into()) {
        return Some(format!("GD {} vs {}", piece.gen_depth, truth["GD"]));
    }
    if truth["EntryDoor"] != piece.entry_door.name() {
        return Some(format!(
            "EntryDoor {} vs {}",
            piece.entry_door.name(),
            truth["EntryDoor"]
        ));
    }
    let fields_match = match piece.kind {
        PieceKind::Straight { left, right } => {
            flag(truth, "Left") == left && flag(truth, "Right") == right
        }
        PieceKind::FiveCrossing {
            left_low,
            left_high,
            right_low,
            right_high,
        } => {
            flag(truth, "leftLow") == left_low
                && flag(truth, "leftHigh") == left_high
                && flag(truth, "rightLow") == right_low
                && flag(truth, "rightHigh") == right_high
        }
        PieceKind::RoomCrossing { room_type } => truth["Type"].as_i64() == Some(room_type.into()),
        PieceKind::Library { tall } => flag(truth, "Tall") == tall,
        PieceKind::FillerCorridor { steps } => truth["Steps"].as_i64() == Some(steps.into()),
        _ => true,
    };
    (!fields_match).then(|| "piece-specific fields differ".to_string())
}

fn layout_diff(sh: &Stronghold, truth: &TruthStronghold) -> Option<String> {
    for (i, (piece, expected)) in sh.pieces.iter().zip(&truth.pieces).enumerate() {
        if let Some(diff) = piece_diff(piece, expected) {
            return Some(format!("piece {i}: {diff}"));
        }
    }
    (sh.pieces.len() != truth.pieces.len())
        .then(|| format!("piece count {} vs {}", sh.pieces.len(), truth.pieces.len()))
}

#[test]
fn generated_layout_matches_recorded_strongholds() {
    let truth = load_truth();
    assert!(truth.len() == 30);

    let failures: Vec<String> = truth
        .iter()
        .filter_map(|t| {
            let sh = generate_stronghold(t.seed, t.start_chunk.0, t.start_chunk.1);
            layout_diff(&sh, t).map(|d| format!("seed {} chunk {:?}: {d}", t.seed, t.start_chunk))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Eye rolls `[0, 12)` of the stream that starts `offset` draws into the chunk's feature stream.
fn eye_rolls_at(seed: i64, cx: i32, cz: i32, offset: u32) -> [bool; 12] {
    let mut rng = WorldgenRandom::new(0);
    let decoration = rng.set_decoration_seed(seed, cx * 16, cz * 16);
    rng.set_feature_seed(decoration, 19, 4);
    for _ in 0..offset {
        rng.next_float();
    }
    std::array::from_fn(|_| rng.next_float() > 0.9)
}

/// Recorded eye state per eye roll index, found by matching each frame's position.
fn truth_eyes(sh: &Stronghold, truth: &TruthStronghold) -> Result<[bool; 12], String> {
    let positions = portal_frame_positions(&sh.pieces[sh.portal_room]);
    let mut eyes = [None; 12];
    for frame in &truth.frames {
        let pos = (
            frame[0].as_i64().expect("x") as i32,
            frame[1].as_i64().expect("y") as i32,
            frame[2].as_i64().expect("z") as i32,
        );
        let l = positions
            .iter()
            .position(|&p| p == pos)
            .ok_or_else(|| format!("frame {pos:?} is not a predicted frame position"))?;
        eyes[l] = Some(frame[3].as_bool().expect("eye"));
    }
    let mut out = [false; 12];
    for (l, eye) in eyes.iter().enumerate() {
        out[l] = eye.ok_or_else(|| format!("no recorded frame for eye roll {l}"))?;
    }
    Ok(out)
}

fn mask_matches(mask: u16, rolls: &[bool; 12], truth: &[bool; 12]) -> bool {
    (0..12).all(|l| mask & (1 << l) == 0 || rolls[l] == truth[l])
}

/// Chunks whose earlier pieces draw (offset above the bare portal room) are exact only while the
/// pieces' surface blocks in the chunk are all solid; a cave can remove draws. A mismatch there
/// is accepted only if a smaller offset between the bare portal room and the prediction fits.
#[test]
fn predicted_eye_rolls_match_recorded_frames() {
    const BARE_PORTAL_ROOM: u32 = 760;
    let truth = load_truth();
    let mut portals_with_eyes = 0;
    let (mut bare_chunks, mut bare_with_eyes) = (0, 0);
    let (mut shifted_chunks, mut shifted_with_eyes, mut shifted_exact_with_eyes) = (0, 0, 0);
    let mut cave_shifted = Vec::new();
    let mut failures = Vec::new();

    for t in &truth {
        let sh = generate_stronghold(t.seed, t.start_chunk.0, t.start_chunk.1);
        let eyes = match truth_eyes(&sh, t) {
            Ok(eyes) => eyes,
            Err(e) => {
                failures.push(format!("seed {} chunk {:?}: {e}", t.seed, t.start_chunk));
                continue;
            }
        };
        portals_with_eyes += usize::from(eyes.iter().any(|&e| e));

        for req in portal_eye_requirements(&sh)
            .iter()
            .filter(|r| r.eye_mask != 0)
        {
            let chunk_has_eye = (0..12).any(|l| req.eye_mask & (1 << l) != 0 && eyes[l]);
            let rolls = eye_rolls_at(t.seed, req.chunk_x, req.chunk_z, req.draw_offset);
            let exact = mask_matches(req.eye_mask, &rolls, &eyes);
            let label = format!(
                "seed {} stronghold {:?} chunk ({}, {}) offset {}",
                t.seed, t.start_chunk, req.chunk_x, req.chunk_z, req.draw_offset
            );

            if req.draw_offset == BARE_PORTAL_ROOM {
                bare_chunks += 1;
                bare_with_eyes += usize::from(chunk_has_eye);
                if !exact {
                    failures.push(format!("{label}: bare portal room chunk mismatches"));
                }
                continue;
            }

            shifted_chunks += 1;
            shifted_with_eyes += usize::from(chunk_has_eye);
            if exact {
                shifted_exact_with_eyes += usize::from(chunk_has_eye);
                continue;
            }
            let fitting = (BARE_PORTAL_ROOM..req.draw_offset).find(|&off| {
                mask_matches(
                    req.eye_mask,
                    &eye_rolls_at(t.seed, req.chunk_x, req.chunk_z, off),
                    &eyes,
                )
            });
            match fitting {
                Some(off) => {
                    cave_shifted.push(format!("{label}: recorded stream fits offset {off}"));
                }
                None => failures.push(format!("{label}: no offset up to the prediction fits")),
            }
        }
    }

    println!(
        "portals with at least one eye: {portals_with_eyes}/{}\n\
         frame chunks with no earlier piece: {bare_chunks} ({bare_with_eyes} with an eye)\n\
         frame chunks with earlier pieces: {shifted_chunks} ({shifted_with_eyes} with an eye, \
         {shifted_exact_with_eyes} of those exact)\n{}",
        truth.len(),
        cave_shifted.join("\n")
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
