//! The trial chamber and ancient city ports against what the real game recorded
//! (`scripts/ground-truth/run_oracle.sh run --mineshaft-out ... --jigsaw-survey N`, trimmed with
//! `scripts/ground-truth/jigsaw_fixture.py`).
//!
//! Starts are compared piece by piece (template, box, position, rotation, ground level delta,
//! junctions). Chunks are replayed from the blocks the game held right before its first trial
//! chamber placement and every changed cell is compared by block name. Beardifier inputs are
//! compared as the pieces and junctions the game collected per structure. Needs the local 1.21.11
//! jar like the other ground-truth tests.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

mod common {
    pub mod trial_oracle;
}

use std::collections::BTreeMap;

use assert2::{assert, check};
use common::trial_oracle::{
    SeedDump, candidate_agrees, compare_beard, compare_chunk, kind_of, layout_diff, parse_dump,
};
use seedcrack::stronghold::ChunkPos;
use seedcrack::structures::jigsaw::{JigsawStarts, Kind};
use seedcrack::structures::trial_chambers::TrialChambers;

const FIXTURE: &str = include_str!("data/trial_oracle/chunks.jsonl");

fn dump() -> BTreeMap<i64, SeedDump> {
    parse_dump(FIXTURE.lines().map(str::to_owned))
}

#[test]
fn layouts_match_recorded_starts() {
    let mut compared = [0; 2];
    for (seed, dump) in &dump() {
        for record in &dump.starts {
            let kind = kind_of(&record.structure).expect("a jigsaw structure");
            let mut starts = JigsawStarts::try_new(*seed, kind).expect("worldgen data");
            let ours = starts
                .start_at(ChunkPos::new(record.sx, record.sz))
                .expect("a start where the game has one");
            let problems = layout_diff(&ours, record);
            assert!(
                problems.is_empty(),
                "seed {seed} {} start ({}, {}): {problems:?}",
                record.structure,
                record.sx,
                record.sz
            );
            compared[kind as usize] += 1;
        }
    }
    check!(compared[Kind::TrialChambers as usize] >= 2);
    check!(compared[Kind::AncientCity as usize] >= 1);
}

#[test]
fn placement_matches_recorded_candidates() {
    let mut checked = 0;
    let mut valid = 0;
    for (seed, dump) in &dump() {
        for kind in Kind::ALL {
            let mut starts = JigsawStarts::try_new(*seed, kind).expect("worldgen data");
            for candidate in &dump.candidates {
                if kind_of(&candidate.structure) != Some(kind) {
                    continue;
                }
                assert!(
                    candidate_agrees(&mut starts, candidate),
                    "seed {seed} {} ({}, {}): game valid={}",
                    candidate.structure,
                    candidate.cx,
                    candidate.cz,
                    candidate.valid
                );
                checked += 1;
                valid += usize::from(candidate.valid);
            }
        }
    }
    check!(checked >= 30);
    check!(valid >= 3);
}

#[test]
fn decoration_matches_recorded_chunks() {
    let mut chunks = 0;
    for (seed, dump) in &dump() {
        let mut trial = TrialChambers::try_new(*seed).expect("worldgen data");
        for places in dump.chunks.values() {
            let report = compare_chunk(&mut trial, places);
            chunks += 1;
            assert!(report.outside_reads == 0, "{report:?}");
            assert!(report.exact(), "seed {seed}: {report:?}");
        }
    }
    check!(chunks >= 5);
}

#[test]
fn beardifier_input_matches_the_game() {
    let mut compared = 0;
    for (seed, dump) in &dump() {
        for (owner, kind) in [
            ("minecraft:trial_chambers", Kind::TrialChambers),
            ("minecraft:ancient_city", Kind::AncientCity),
        ] {
            let mut starts = JigsawStarts::try_new(*seed, kind).expect("worldgen data");
            for beard in &dump.beards {
                let report = compare_beard(&mut starts, beard, owner);
                assert!(report.exact(), "seed {seed} {owner}: {report:?}");
                assert!(report.order_ok, "seed {seed} {owner}: {report:?}");
                compared += usize::from(report.game_pieces > 0);
            }
        }
    }
    check!(compared >= 10);
}
