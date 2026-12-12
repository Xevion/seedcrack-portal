//! Compares the mineshaft port with a dump of the game's mineshaft placements.
//!
//! usage: `mineshaft_compare [--verbose] DUMP_JSONL...`
//!
//! The dump comes from `scripts/ground-truth/run_oracle.sh run --mineshaft-out FILE` with
//! `--mineshaft-survey N` (chunks chosen for their mineshafts) or `--mineshaft-detail` (the
//! stronghold portal chunks). Reported: every start's layout against the game's, then every
//! chunk's changed cells, ocean-floor heightmap, start order and decoration random draws.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "throwaway tool: fail loudly on bad input"
)]

#[path = "../tests/common/mineshaft_oracle.rs"]
mod oracle;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};

use oracle::{
    CandidateVerdict, check_candidate, compare_carved_terrain, compare_chunk_with, layout_diff,
    parse_dump,
};
use seedcrack::stronghold::ChunkPos;
use seedcrack::structures::mineshaft::Mineshafts;

fn main() {
    let mut verbose = false;
    let mut carved_terrain = false;
    let mut ignore_spiders = false;
    let mut paths = Vec::new();
    let mut args = std::env::args().skip(1);
    let mut watched_rows = None;
    while let Some(arg) = args.next() {
        if arg == "--watched" {
            watched_rows = args.next();
            continue;
        }
        if arg == "--verbose" {
            verbose = true;
        } else if arg == "--ignore-spiders" {
            ignore_spiders = true;
        } else if arg == "--carved-terrain" {
            carved_terrain = true;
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
    if let Some(rows) = watched_rows {
        check_watched(&rows, &seeds);
        return;
    }

    let (mut starts, mut starts_wrong) = (0, 0);
    let (mut candidates, mut candidates_wrong, mut unverifiable) = (0, 0, 0);
    let (mut chunks, mut chunks_exact) = (0, 0);
    let (mut game_changes, mut rust_changes) = (0, 0);
    let (mut missing, mut extra, mut wrong) = (0, 0, 0);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let (mut multi, mut multi_exact) = (0, 0);
    let mut outside = 0;
    let mut carved = (0, 0, 0, 0, 0, 0, 0, 0);
    let (mut verdicts, mut verdicts_wrong, mut quarts_wrong) = (0, 0, 0);
    for (seed, dump) in &seeds {
        let mut mineshafts = Mineshafts::try_new(*seed).expect("worldgen data");
        let mut surfaces = std::collections::HashMap::new();
        for start in &dump.starts {
            if let Some(height) = start.surface_height {
                let [x, _, z] = start.bounds().center();
                surfaces.insert((x, z), height);
            }
        }
        let mut surface = |x: i32, z: i32| surfaces.get(&(x, z)).copied().unwrap_or(63);
        for candidate in &dump.candidates {
            candidates += 1;
            match check_candidate(&mut mineshafts, &mut surface, candidate) {
                CandidateVerdict::Agrees => {}
                CandidateVerdict::UnverifiableMesa => unverifiable += 1,
                CandidateVerdict::Disagrees(why) => {
                    candidates_wrong += 1;
                    println!("seed {seed} candidate {why}");
                }
            }
        }
        for record in &dump.starts {
            starts += 1;
            let ours = mineshafts.start_at(ChunkPos::new(record.sx, record.sz), &mut surface);
            let problems = ours.as_ref().map_or_else(
                || vec!["no start".to_owned()],
                |start| layout_diff(start, record),
            );
            *kinds.entry(record.structure.clone()).or_default() += 1;
            if !problems.is_empty() {
                starts_wrong += 1;
                println!(
                    "seed {seed} start ({}, {}) layout: {}",
                    record.sx, record.sz, problems[0]
                );
            }
        }
        for places in dump.chunks.values() {
            if carved_terrain {
                if let Some(report) = compare_carved_terrain(&mut mineshafts, dump, places) {
                    carved.0 += 1;
                    carved.1 += usize::from(report.earlier_writes > 0);
                    carved.2 += usize::from(report.writes_differ > 0);
                    carved.3 += report.earlier_writes;
                    carved.4 += report.writes_differ;
                    carved.5 += usize::from(report.random_differs);
                    carved.6 += usize::from(report.air_differs > 0);
                    carved.7 += report.air_differs;
                }
                continue;
            }
            let report = compare_chunk_with(&mut mineshafts, dump, places, !ignore_spiders);
            chunks += 1;
            game_changes += report.game_changes;
            rust_changes += report.rust_changes;
            missing += report.missing.len();
            extra += report.extra.len();
            wrong += report.wrong.len();
            outside += report.outside_reads;
            verdicts += report.verdicts_checked;
            verdicts_wrong += report.verdicts_wrong.len();
            quarts_wrong += report.quart_wrong.len();
            if places.len() > 1 {
                multi += 1;
                multi_exact += usize::from(report.exact());
            }
            if report.exact() {
                chunks_exact += 1;
            } else {
                println!(
                    "seed {seed} chunk ({}, {}) starts {}: missing {} extra {} wrong {} heightmap {} order {} random {}",
                    report.cx,
                    report.cz,
                    report.starts,
                    report.missing.len(),
                    report.extra.len(),
                    report.wrong.len(),
                    report.heightmap_columns_wrong,
                    report.start_order_ok,
                    report.random_ok
                );
                if verbose && !report.extra.is_empty() {
                    let mut by_piece: BTreeMap<String, usize> = BTreeMap::new();
                    for start in dump
                        .starts
                        .iter()
                        .filter(|s| places.iter().any(|p| (p.sx, p.sz) == (s.sx, s.sz)))
                    {
                        for (index, piece) in start.pieces.iter().enumerate() {
                            let [x0, y0, z0, x1, y1, z1] = piece.bb;
                            let hit = report
                                .extra
                                .iter()
                                .filter(|(pos, _)| {
                                    pos[0] >= x0
                                        && pos[0] <= x1
                                        && pos[1] >= y0
                                        && pos[1] <= y1
                                        && pos[2] >= z0
                                        && pos[2] <= z1
                                })
                                .count();
                            if hit > 0 {
                                by_piece.insert(
                                    format!(
                                        "start ({}, {}) piece {index} {} {:?}",
                                        start.sx, start.sz, piece.id, piece.bb
                                    ),
                                    hit,
                                );
                            }
                        }
                    }
                    for (piece, hit) in by_piece.iter().take(6) {
                        println!("  extra in {piece}: {hit}");
                    }
                }
                if verbose {
                    for (center, game, port) in report.quart_wrong.iter().take(5) {
                        println!("  quart biome at {center:?}: game {game}, port {port}");
                    }
                    for (start, piece, game, port) in report.verdicts_wrong.iter().take(5) {
                        println!(
                            "  piece {piece} of start ({}, {}): game {game}, port {port}",
                            start.x, start.z
                        );
                    }
                    for (pos, name) in report.missing.iter().take(5) {
                        println!("  missing {pos:?} game {name}");
                    }
                    for (pos, name) in report.extra.iter().take(5) {
                        println!("  extra {pos:?} port {name}");
                    }
                    for (pos, game, port) in report.wrong.iter().take(5) {
                        println!("  wrong {pos:?} game {game} port {port}");
                    }
                }
            }
        }
    }
    if carved_terrain {
        println!(
            "carved terrain: {} chunks, {} had writes from earlier decoration ({} cells); the mineshaft's writes differ in {} chunks ({} cells), the final air state in {} chunks ({} cells), the random ends elsewhere in {} chunks",
            carved.0, carved.1, carved.3, carved.2, carved.4, carved.6, carved.7, carved.5
        );
        return;
    }
    println!(
        "candidate chunks {candidates}: {candidates_wrong} disagree, {unverifiable} mesa starts the game rejected (not checkable)"
    );
    println!(
        "seeds {}, starts {starts} ({starts_wrong} layout mismatches) {kinds:?}",
        seeds.len()
    );
    println!(
        "chunks {chunks}, exact {chunks_exact}; chunks with several starts {multi}, exact {multi_exact}"
    );
    println!(
        "invalid-location checks: {verdicts}, differing from the game (skip or biome): {verdicts_wrong}, of which the unzoomed quart biome differs: {quarts_wrong}"
    );
    println!(
        "changed cells: game {game_changes}, port {rust_changes}; missing {missing}, extra {extra}, wrong {wrong}; reads outside the recorded window {outside}"
    );
}

/// Checks the chunks the draw oracle watched around each stronghold (`--out` rows) that had no
/// mineshaft placement: the port must not place any piece there either.
fn check_watched(rows: &str, seeds: &BTreeMap<i64, oracle::SeedDump>) {
    let text = std::fs::read_to_string(rows).expect("rows file");
    let terrain = Stone;
    let mut mineshafts: BTreeMap<i64, Mineshafts> = BTreeMap::new();
    let mut seen = std::collections::HashSet::new();
    let (mut watched, mut with_pieces, mut compared_empty, mut invented) = (0, 0, 0, 0);
    for line in text.lines().filter(|line| !line.is_empty()) {
        let row: serde_json::Value = serde_json::from_str(line).expect("row");
        let seed = row["seed"].as_i64().expect("seed");
        let ours = mineshafts
            .entry(seed)
            .or_insert_with(|| Mineshafts::try_new(seed).expect("worldgen data"));
        for chunk in row["chunks"].as_array().expect("chunks") {
            let (cx, cz) = (
                i32::try_from(chunk["cx"].as_i64().expect("cx")).expect("cx"),
                i32::try_from(chunk["cz"].as_i64().expect("cz")).expect("cz"),
            );
            if !seen.insert((seed, cx, cz)) {
                continue;
            }
            watched += 1;
            let recorded = seeds
                .get(&seed)
                .is_some_and(|dump| dump.chunks.contains_key(&(cx, cz)));
            if recorded {
                with_pieces += 1;
                continue;
            }
            let writes = ours.decorate(
                ChunkPos::new(cx, cz),
                &terrain,
                &mut |_, _| 63,
                &std::collections::HashSet::new(),
            );
            if writes.starts.is_empty() {
                compared_empty += 1;
            } else {
                invented += 1;
                println!(
                    "seed {seed} chunk ({cx}, {cz}): port places starts {:?}",
                    writes.starts
                );
            }
        }
    }
    println!(
        "watched chunks {watched}: {with_pieces} with a recorded mineshaft placement (compared cell by cell), {compared_empty} with none in both, {invented} where only the port places pieces"
    );
}

struct Stone;

impl seedcrack::structures::Terrain for Stone {
    fn block(&self, _: i32, _: i32, _: i32) -> seedcrack::structures::BlockFlags {
        seedcrack::structures::BlockFlags(8176)
    }

    fn ocean_floor(&self, _: i32, _: i32) -> i32 {
        63
    }
}
