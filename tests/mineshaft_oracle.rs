//! The mineshaft port against placements the real game recorded
//! (`scripts/ground-truth/run_oracle.sh run --mineshaft-out ... --mineshaft-survey N`, trimmed
//! with `scripts/ground-truth/mineshaft_fixture.py`).
//!
//! Each chunk is replayed from the blocks and ocean-floor heightmap the game held right before
//! its first mineshaft placement, then every changed cell, the heightmap, the order of the
//! starts and the decoration random's position after the placements are compared. Needs the
//! local 1.21.11 jar like the other ground-truth tests.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

mod common {
    pub mod mineshaft_oracle;
}

use assert2::{assert, check};
use common::mineshaft_oracle::{
    CandidateVerdict, check_candidate, compare_chunk, compare_chunk_with, layout_diff, parse_dump,
};
use seedcrack::stronghold::ChunkPos;
use seedcrack::structures::mineshaft::Mineshafts;

const FIXTURE: &str = include_str!("data/mineshaft_oracle/chunks.jsonl");

fn dump() -> std::collections::BTreeMap<i64, common::mineshaft_oracle::SeedDump> {
    parse_dump(FIXTURE.lines().map(str::to_owned))
}

fn surfaces(
    dump: &common::mineshaft_oracle::SeedDump,
) -> std::collections::HashMap<(i32, i32), i32> {
    dump.starts
        .iter()
        .filter_map(|start| {
            let [x, _, z] = start.bounds().center();
            start.surface_height.map(|height| ((x, z), height))
        })
        .collect()
}

#[test]
fn layouts_match_recorded_starts() {
    let seeds = dump();
    check!(seeds.values().map(|d| d.starts.len()).sum::<usize>() >= 8);
    for (seed, dump) in &seeds {
        let heights = surfaces(dump);
        let mut surface = |x: i32, z: i32| heights.get(&(x, z)).copied().unwrap_or(63);
        let mut mineshafts = Mineshafts::try_new(*seed).expect("worldgen data");
        for record in &dump.starts {
            let ours = mineshafts
                .start_at(ChunkPos::new(record.sx, record.sz), &mut surface)
                .expect("a start where the game has one");
            let problems = layout_diff(&ours, record);
            assert!(
                problems.is_empty(),
                "seed {seed} start ({}, {}): {problems:?}",
                record.sx,
                record.sz
            );
        }
    }
}

#[test]
fn placement_matches_recorded_candidates() {
    let seeds = dump();
    let mut checked = 0;
    for (seed, dump) in &seeds {
        let heights = surfaces(dump);
        let mut surface = |x: i32, z: i32| heights.get(&(x, z)).copied().unwrap_or(63);
        let mut mineshafts = Mineshafts::try_new(*seed).expect("worldgen data");
        for candidate in &dump.candidates {
            let verdict = check_candidate(&mut mineshafts, &mut surface, candidate);
            assert!(
                !matches!(verdict, CandidateVerdict::Disagrees(_)),
                "seed {seed}: {verdict:?}"
            );
            checked += 1;
        }
    }
    check!(checked >= 40);
}

#[test]
fn decoration_matches_recorded_chunks() {
    let seeds = dump();
    let mut chunks = 0;
    for (seed, dump) in &seeds {
        let mut mineshafts = Mineshafts::try_new(*seed).expect("worldgen data");
        for places in dump.chunks.values() {
            let report = compare_chunk(&mut mineshafts, dump, places);
            chunks += 1;
            assert!(report.outside_reads == 0, "{report:?}");
            assert!(report.exact(), "seed {seed}: {report:?}");
        }
    }
    check!(chunks >= 5);
}

#[test]
fn a_spider_corridor_continued_from_an_earlier_chunk_needs_that_chunk() {
    let seeds = dump();
    let seed = -6_658_595_330_333_916_993;
    let dump = &seeds[&seed];
    let places = &dump.chunks[&(-144, -51)];
    let mut mineshafts = Mineshafts::try_new(seed).expect("worldgen data");
    assert!(compare_chunk_with(&mut mineshafts, dump, places, true).exact());
    assert!(!compare_chunk_with(&mut mineshafts, dump, places, false).exact());
}
