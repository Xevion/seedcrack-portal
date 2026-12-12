//! Start chunks after the biome search against real strongholds from a 1.21.11 server.
//!
//! About 70% of the recorded strongholds sit away from their ring position, so an exact match
//! needs the right climate noise, parameter list, preferred set and reservoir draws.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

use std::time::{Duration, Instant};

use assert2::{assert, check};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use rayon::prelude::*;
use seedcrack::biome::StrongholdFinder;
use seedcrack::{ChunkPos, stronghold_start_chunk};

struct Recorded {
    seed: i64,
    start: ChunkPos,
}

fn fixtures() -> Vec<Recorded> {
    let mut paths: Vec<_> = std::fs::read_dir("tests/data/stronghold_truth")
        .expect("fixture directory")
        .map(|entry| entry.expect("fixture entry").path())
        .collect();
    paths.sort();
    let mut recorded = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path).expect("fixture text");
        let world: serde_json::Value = serde_json::from_str(&text).expect("fixture JSON");
        let seed = world["seed"].as_i64().expect("seed");
        for stronghold in world["strongholds"].as_array().expect("strongholds") {
            let coordinate = |axis: usize| stronghold["start_chunk"][axis].as_i64().unwrap() as i32;
            recorded.push(Recorded {
                seed,
                start: ChunkPos::new(coordinate(0), coordinate(1)),
            });
        }
    }
    recorded
}

/// The ring index a recorded start chunk belongs to: the nearest ring position among the first ring.
fn ring_index(finder: &StrongholdFinder, start: ChunkPos) -> usize {
    (0..3)
        .min_by_key(|&index| {
            let ring = finder.ring_position(index);
            i64::from(ring.x - start.x).pow(2) + i64::from(ring.z - start.z).pow(2)
        })
        .unwrap()
}

#[test]
fn start_chunks_match_a_real_server_exactly() {
    let recorded = fixtures();
    assert!(recorded.len() == 30);
    let mut shifted = 0;
    let mut wrong = Vec::new();
    for fixture in &recorded {
        let finder = StrongholdFinder::new(fixture.seed);
        let index = ring_index(&finder, fixture.start);
        let computed = stronghold_start_chunk(fixture.seed, index);
        shifted += usize::from(finder.ring_position(index) != fixture.start);
        if computed != fixture.start {
            wrong.push(format!(
                "seed {} index {index}: computed {computed:?}, recorded {:?}",
                fixture.seed, fixture.start
            ));
        }
    }
    check!(
        shifted >= 15,
        "only {shifted} fixtures are shifted, so the search is barely exercised"
    );
    assert!(
        wrong.is_empty(),
        "{} of 30 differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Ring number of a ring position: rings sit 192 chunks apart starting 128 from the origin, jittered by 40.
fn ring_of(ring: ChunkPos) -> usize {
    let distance = f64::from(ring.x).hypot(f64::from(ring.z));
    ((distance - 32.0) / 192.0).floor() as usize
}

/// Prints how many strongholds keep their ring chunk, overall and per ring, and the cost of one lookup.
#[test]
#[ignore = "samples hundreds of seeds; run with --ignored --nocapture"]
fn report_unshifted_fraction_and_timing() {
    const SEEDS: usize = 200;
    let mut rng = StdRng::seed_from_u64(0x5EED);
    let seeds: Vec<i64> = (0..SEEDS).map(|_| rng.random()).collect();

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let placements: Vec<_> = pool.install(|| {
        seeds
            .par_iter()
            .map(|&seed| StrongholdFinder::new(seed).placements())
            .collect()
    });

    // per ring: strongholds, unshifted, with no preferred biome in range
    let mut rings: Vec<[usize; 3]> = Vec::new();
    for placement in placements.iter().flatten() {
        let ring = ring_of(placement.ring);
        if rings.len() <= ring {
            rings.resize(ring + 1, [0; 3]);
        }
        rings[ring][0] += 1;
        rings[ring][1] += usize::from(placement.start == placement.ring);
        rings[ring][2] += usize::from(placement.preferred_quarts == 0);
    }
    let percent = |part: usize, whole: usize| 100.0 * part as f64 / whole as f64;
    let [total, unshifted, empty] = rings.iter().fold([0; 3], |sum, ring| {
        [sum[0] + ring[0], sum[1] + ring[1], sum[2] + ring[2]]
    });
    println!("{SEEDS} seeds, {total} strongholds");
    println!(
        "overall: {:.1}% unshifted, {:.1}% with no preferred biome in range",
        percent(unshifted, total),
        percent(empty, total)
    );
    for (index, [count, unshifted, empty]) in rings.iter().enumerate() {
        println!(
            "ring {index}: {count:5} strongholds, {:5.1}% unshifted, {:5.1}% no preferred biome",
            percent(*unshifted, *count),
            percent(*empty, *count)
        );
    }

    // single-threaded and cold: each call builds its own climate sampler
    let calls = 60;
    let mut elapsed = Vec::with_capacity(calls);
    for _ in 0..calls {
        let (seed, index): (i64, usize) = (rng.random(), rng.random_range(0..128));
        let started = Instant::now();
        std::hint::black_box(stronghold_start_chunk(seed, index));
        elapsed.push(started.elapsed());
    }
    let mean = elapsed.iter().sum::<Duration>() / calls as u32;
    println!(
        "stronghold_start_chunk: mean {mean:?}, min {:?}, max {:?} over {calls} calls",
        elapsed.iter().min().unwrap(),
        elapsed.iter().max().unwrap()
    );
}
