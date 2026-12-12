//! Compares the trial chamber and ancient city ports with a dump of the game's jigsaw starts.
//!
//! usage: `trial_compare [--verbose] [--no-protect] DUMP_JSONL...`
//!
//! `--no-protect` switches the protected-block check off in the port, to show where it matters.
//!
//! The dump comes from `scripts/ground-truth/run_oracle.sh run --mineshaft-out FILE
//! --jigsaw-survey N` (add `--jigsaw-near R` to sample starts around stronghold ring positions,
//! `--jigsaw-structure ancient_city` for cities). Reported: every candidate chunk's verdict,
//! every start's layout, every chunk's trial chamber writes and every beardifier input.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::print_stdout,
    reason = "throwaway tool: fail loudly on bad input"
)]

#[path = "../tests/common/trial_oracle.rs"]
mod oracle;

use std::io::{BufRead, BufReader};

use oracle::{
    candidate_agrees, compare_beard, compare_chunk_with, kind_of, layout_diff, parse_dump,
};
use seedcrack::stronghold::ChunkPos;
use seedcrack::structures::jigsaw::{JigsawStarts, Kind};
use seedcrack::structures::trial_chambers::TrialChambers;

fn main() {
    let mut verbose = false;
    let mut protect = true;
    let mut paths = Vec::new();
    for arg in std::env::args().skip(1) {
        if arg == "--verbose" {
            verbose = true;
        } else if arg == "--no-protect" {
            protect = false;
        } else {
            paths.push(arg);
        }
    }
    let lines = paths.iter().flat_map(|path| {
        BufReader::new(std::fs::File::open(path).expect("dump file"))
            .lines()
            .map(|line| line.expect("line"))
    });
    let seeds = parse_dump(lines);

    let mut candidates = (0, 0);
    let mut layouts = (0, 0, 0);
    let mut chunks = (0, 0, 0);
    let mut cells = (0, 0, 0, 0);
    let mut beards = (0, 0, 0);
    let mut beards_with_pieces = 0;
    let mut outside = 0;
    let mut stronghold_overlap = 0;

    for (seed, dump) in &seeds {
        let mut all = [
            JigsawStarts::try_new(*seed, Kind::TrialChambers).expect("worldgen data"),
            JigsawStarts::try_new(*seed, Kind::AncientCity).expect("worldgen data"),
        ];
        for candidate in &dump.candidates {
            let Some(kind) = kind_of(&candidate.structure) else {
                continue;
            };
            let ok = candidate_agrees(&mut all[kind as usize], candidate);
            candidates.0 += 1;
            if !ok {
                candidates.1 += 1;
                println!(
                    "seed {seed}: candidate ({}, {}) {} game valid={}",
                    candidate.cx, candidate.cz, candidate.structure, candidate.valid
                );
            }
        }
        for record in &dump.starts {
            let Some(kind) = kind_of(&record.structure) else {
                continue;
            };
            layouts.0 += 1;
            let Some(start) = all[kind as usize].start_at(ChunkPos::new(record.sx, record.sz))
            else {
                layouts.1 += 1;
                println!(
                    "seed {seed}: no start at ({}, {}) {}",
                    record.sx, record.sz, record.structure
                );
                continue;
            };
            let problems = layout_diff(&start, record);
            if !problems.is_empty() {
                layouts.2 += 1;
                println!(
                    "seed {seed}: start ({}, {}) {}: {problems:?}",
                    record.sx, record.sz, record.structure
                );
            }
        }
        let mut trial = TrialChambers::try_new(*seed).expect("worldgen data");
        for places in dump.chunks.values() {
            let report = compare_chunk_with(&mut trial, places, protect);
            chunks.0 += 1;
            cells.0 += report.game_changes;
            cells.1 += report.rust_changes;
            outside += report.outside_reads;
            if report.exact() {
                chunks.1 += 1;
            } else {
                chunks.2 += 1;
                cells.2 += report.missing.len();
                cells.3 += report.extra.len() + report.wrong.len();
                println!(
                    "seed {seed}: chunk ({}, {}) game {} cells, port {}: missing {} extra {} wrong {} air {} order {}",
                    report.cx,
                    report.cz,
                    report.game_changes,
                    report.rust_changes,
                    report.missing.len(),
                    report.extra.len(),
                    report.wrong.len(),
                    report.air_wrong,
                    report.start_order_ok
                );
                if verbose {
                    println!(
                        "  missing {:?}",
                        &report.missing[..report.missing.len().min(8)]
                    );
                    println!("  extra {:?}", &report.extra[..report.extra.len().min(8)]);
                    println!("  wrong {:?}", &report.wrong[..report.wrong.len().min(8)]);
                }
            }
        }
        for beard in &dump.beards {
            for (owner, kind) in [
                ("minecraft:trial_chambers", Kind::TrialChambers),
                ("minecraft:ancient_city", Kind::AncientCity),
            ] {
                let report = compare_beard(&mut all[kind as usize], beard, owner);
                if report.game_pieces + report.game_junctions == 0 && report.exact() {
                    continue;
                }
                beards.0 += 1;
                beards_with_pieces += usize::from(report.game_pieces > 0);
                if report.exact() {
                    beards.1 += 1;
                    if !report.order_ok {
                        beards.2 += 1;
                    }
                } else {
                    println!(
                        "seed {seed}: beard ({}, {}) {owner}: game {} pieces {} junctions; missing {} extra {} pieces, missing {} extra {} junctions",
                        report.cx,
                        report.cz,
                        report.game_pieces,
                        report.game_junctions,
                        report.missing_pieces.len(),
                        report.extra_pieces.len(),
                        report.missing_junctions.len(),
                        report.extra_junctions.len()
                    );
                    if verbose {
                        println!(
                            "  missing {:?}",
                            &report.missing_pieces[..report.missing_pieces.len().min(3)]
                        );
                        println!(
                            "  extra {:?}",
                            &report.extra_pieces[..report.extra_pieces.len().min(3)]
                        );
                    }
                }
            }
        }
        stronghold_overlap += dump
            .beards
            .iter()
            .filter(|b| {
                b.pieces.iter().any(|p| p.8 == "minecraft:stronghold")
                    && b.pieces.iter().any(|p| p.8 == "minecraft:trial_chambers")
            })
            .count();
    }
    println!(
        "candidates: {} checked, {} disagree",
        candidates.0, candidates.1
    );
    println!(
        "layouts: {} compared, {} missing, {} differ",
        layouts.0, layouts.1, layouts.2
    );
    println!(
        "chunks: {} compared, {} exact, {} differ; game changed {} cells, port {}; {} missing, {} extra or wrong; {outside} reads outside the window",
        chunks.0, chunks.1, chunks.2, cells.0, cells.1, cells.2, cells.3
    );
    println!(
        "beardifier inputs: {} compared ({} with pieces), {} exact ({} in a different order), chunks near a stronghold and a trial chamber: {stronghold_overlap}",
        beards.0, beards_with_pieces, beards.1, beards.2
    );
}
