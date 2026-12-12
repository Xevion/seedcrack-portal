//! Certificates against the known 12-eye seed, the seeds a real 1.21.11 server confirmed, and the
//! eyes recorded from real strongholds (`tests/data/stronghold_truth`). Needs the local 1.21.11
//! jar like the other ground-truth tests.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

use std::fs;
use std::path::Path;

use assert2::{assert, check};
use rayon::prelude::*;
use seedcrack::biome::StrongholdFinder;
use seedcrack::certify::{Certificate, SeedState, Verdict, certify_portal};
use seedcrack::stronghold::ChunkPos;
use seedcrack::stronghold_gen::{generate_stronghold, portal_frame_positions};
use serde_json::Value;

const KNOWN_SEED: i64 = -4_009_611_042_014_201_934;

/// Seeds a real server confirmed as 12-eye portals, with the stronghold's index.
const SERVER_MATCHES: [(i64, usize); 2] = [
    (6_069_163_447_835_702_374, 10),
    (5_336_202_608_482_911_202, 62),
];

fn certify_stronghold(seed: i64, index: usize) -> Certificate {
    let start = StrongholdFinder::new(seed).placement(index).start;
    certify_portal(seed, start, 12).expect("worldgen data")
}

#[test]
fn the_known_seed_certifies_with_twelve_eyes() {
    let certificate =
        certify_portal(KNOWN_SEED, ChunkPos::new(103, 72), 12).expect("worldgen data");
    check!(certificate.verdict == Verdict::Certified);
    check!(certificate.eye_range() == (12, 12));
}

/// The game rolls 12 eyes here and the model agrees, with no air cell in the shell to move an
/// offset. Stronghold 10 stays order-dependent: its neighbours hold pieces of the same stronghold,
/// whose blocks the port cannot place, so the single enumerated outcome is not all there is.
#[test]
fn seeds_a_server_confirmed_roll_twelve_eyes() {
    let (seed, index) = SERVER_MATCHES[1];
    let certificate = certify_stronghold(seed, index);
    check!(certificate.verdict == Verdict::Certified);
    check!(certificate.eye_range() == (12, 12));

    let (seed, index) = SERVER_MATCHES[0];
    let certificate = certify_stronghold(seed, index);
    check!(certificate.verdict == Verdict::OrderDependent);
    check!(certificate.passing() == certificate.outcomes());
    check!(certificate.eye_range() == (12, 12));
    check!(
        certificate
            .summary()
            .contains("unmodelled_by=stronghold-pieces")
    );
}

struct Recorded {
    seed: i64,
    start: ChunkPos,
    /// Eye state of each frame, in eye roll order.
    eyes: [bool; 12],
}

fn recorded_strongholds() -> Vec<Recorded> {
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
            let chunk = &sh["start_chunk"];
            let start = ChunkPos::new(
                chunk[0].as_i64().expect("cx") as i32,
                chunk[1].as_i64().expect("cz") as i32,
            );
            let layout = generate_stronghold(seed, start.x, start.z);
            let positions = portal_frame_positions(&layout.pieces[layout.portal_room]);
            let mut eyes = [false; 12];
            for frame in sh["frames"].as_array().expect("frames") {
                let at = (
                    frame[0].as_i64().expect("x") as i32,
                    frame[1].as_i64().expect("y") as i32,
                    frame[2].as_i64().expect("z") as i32,
                );
                let l = positions.iter().position(|&p| p == at).expect("frame");
                eyes[l] = frame[3].as_bool().expect("eye");
            }
            out.push(Recorded { seed, start, eyes });
        }
    }
    out
}

/// The exact offsets reproduce the eyes the game placed, including where air cells in the shell
/// moved a chunk's offset below the scanned one and the scanned offset rolls different eyes.
#[test]
fn exact_offsets_reproduce_recorded_eyes_where_air_moves_them() {
    let recorded = recorded_strongholds();
    let results: Vec<(String, bool, bool)> = recorded
        .par_iter()
        .map(|truth| {
            let layout = generate_stronghold(truth.seed, truth.start.x, truth.start.z);
            let mut state = SeedState::try_new(truth.seed).expect("worldgen data");
            let certificate = state.certificate(&layout, 12);
            let mut moved = false;
            let mut scanned_wrong = false;
            let mut problems = Vec::new();
            for chunk in &certificate.chunks {
                let wanted: u16 = (0..12)
                    .filter(|&l| truth.eyes[l] && chunk.frames >> l & 1 == 1)
                    .fold(0, |mask, l| mask | 1 << l);
                // An order-dependent chunk need only list the game's outcome among its own
                let matching = chunk
                    .outcomes
                    .iter()
                    .any(|o| o.eyes & chunk.frames == wanted);
                let unlisted = chunk.dependence.as_ref().is_some_and(|d| d.unmodelled);
                if !matching && !unlisted {
                    problems.push(format!(
                        "seed {} chunk {:?}: no outcome rolls the recorded eyes {wanted:#b}",
                        truth.seed, chunk.chunk
                    ));
                }
                if chunk.outcomes.len() == 1 && chunk.outcomes[0].air_draws > 0 {
                    moved = true;
                    let scanned = scanned_rolls(truth.seed, chunk.chunk, chunk.scanned_offset);
                    scanned_wrong |= scanned & chunk.frames != wanted;
                }
            }
            (problems.join("\n"), moved, scanned_wrong)
        })
        .collect();
    let problems: Vec<&str> = results
        .iter()
        .map(|r| r.0.as_str())
        .filter(|p| !p.is_empty())
        .collect();
    check!(problems.is_empty(), "{problems:#?}");
    check!(
        results.iter().any(|r| r.1),
        "no recorded stronghold has air shell cells that draw nothing"
    );
    check!(
        results.iter().any(|r| r.2),
        "no recorded chunk needs the exact offset: the scanned one rolls other eyes"
    );
}

fn scanned_rolls(seed: i64, chunk: ChunkPos, offset: u32) -> u16 {
    let mut random = seedcrack::WorldgenRandom::new(0);
    let decoration = random.set_decoration_seed(seed, chunk.x * 16, chunk.z * 16);
    random.set_feature_seed(decoration, 19, 4);
    for _ in 0..offset {
        random.next_float();
    }
    (0..12).fold(0u16, |eyes, l| {
        eyes | u16::from(random.next_float() > 0.9) << l
    })
}

#[test]
fn a_deterministic_certificate_is_failed_when_an_eye_is_missing() {
    let certificate =
        certify_portal(KNOWN_SEED, ChunkPos::new(103, 72), 12).expect("worldgen data");
    // The upper 16 bits leave the layout alone, so only the rolls differ
    let neighbour = certify_portal(KNOWN_SEED.wrapping_add(1 << 48), ChunkPos::new(103, 72), 12)
        .expect("worldgen data");
    assert!(certificate.verdict == Verdict::Certified);
    check!(neighbour.verdict == Verdict::Failed);
    check!(neighbour.eye_range().0 < 12);
}
