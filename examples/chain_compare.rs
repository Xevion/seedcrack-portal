//! Runs the whole chain (carver, structures, features) from the world seed and compares each
//! stronghold's shell air with what the game left when the stronghold started placing.
//!
//! usage: `chain_compare ISO_JSONL [--limit N] [--only SEED:INDEX] [--jobs N] [--verbose]`
//!
//! `ISO_JSONL` comes from `run_oracle.sh run --order iso --census --air-cells --out FILE`: one
//! record per stronghold, listing for each portal chunk the cells of every piece's surface that
//! were air when the piece began placing. Nothing else is read: terrain, structures and features
//! are all computed by the ports. Chunks are decorated in the oracle's order, so a later portal
//! chunk sees what the earlier ones wrote.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::print_stdout,
    reason = "throwaway tool: fail loudly on bad input"
)]

#[path = "../tests/common/chain_oracle.rs"]
mod oracle;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::time::Instant;

use oracle::{ChunkVerdict, Truth, compare};
use rayon::prelude::*;
use seedcrack::certify::SeedState;

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

struct Outcome {
    seed: i64,
    index: i64,
    layout_ok: bool,
    verdicts: Vec<ChunkVerdict>,
    millis: u128,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "--verbose");
    let only: Option<(i64, i64)> = flag(&args, "--only").map(|v| {
        let (seed, index) = v.split_once(':').expect("SEED:INDEX");
        (seed.parse().unwrap(), index.parse().unwrap())
    });
    let limit: usize = flag(&args, "--limit").map_or(usize::MAX, |v| v.parse().unwrap());
    if let Some(jobs) = flag(&args, "--jobs") {
        rayon::ThreadPoolBuilder::new()
            .num_threads(jobs.parse().unwrap())
            .build_global()
            .unwrap();
    }
    let path = args.first().expect("ISO_JSONL");
    let mut by_seed: BTreeMap<i64, Vec<Truth>> = BTreeMap::new();
    let mut records = 0;
    for line in BufReader::new(std::fs::File::open(path).expect("file")).lines() {
        let record: serde_json::Value = serde_json::from_str(&line.expect("line")).expect("json");
        let Some(truth) = Truth::parse(&record) else {
            continue;
        };
        if only.is_some_and(|only| only != (truth.seed, truth.index)) || records >= limit {
            continue;
        }
        records += 1;
        by_seed.entry(truth.seed).or_default().push(truth);
    }

    let started = Instant::now();
    let outcomes: Vec<Outcome> = by_seed
        .into_par_iter()
        .flat_map_iter(|(seed, truths)| {
            let mut state = SeedState::try_new(seed).expect("worldgen data");
            truths
                .into_iter()
                .map(move |truth| {
                    let clock = Instant::now();
                    let stronghold = truth.generate();
                    let layout_ok = truth.layout_matches(&stronghold);
                    let verdicts = compare(&truth, &stronghold, &mut state, true);
                    Outcome {
                        seed,
                        index: truth.index,
                        layout_ok,
                        verdicts,
                        millis: clock.elapsed().as_millis(),
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();

    let mut outcomes = outcomes;
    outcomes.sort_by_key(|o| (o.seed, o.index));
    let (mut strongholds, mut layout_bad, mut exact_all) = (0, 0, 0);
    let mut by_position: BTreeMap<usize, (usize, usize, usize, usize)> = BTreeMap::new();
    let (mut cells, mut wrong_cells, mut unwatched) = (0, 0, 0);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut unported: BTreeMap<String, usize> = BTreeMap::new();
    let mut assumed: BTreeMap<String, usize> = BTreeMap::new();
    let (mut trial_unsupported, mut city) = (0, 0);
    let mut sources: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let (mut only_terrain, mut only_decoration) = (0, 0);
    let mut flagged_mismatch = (0, 0);
    let (mut later_chunks, mut later_sensitive, mut sensitive_cells) = (0, 0, 0);
    for outcome in &outcomes {
        if outcome.verdicts.is_empty() {
            continue;
        }
        strongholds += 1;
        layout_bad += usize::from(!outcome.layout_ok);
        let all_exact = outcome.verdicts.iter().all(|v| v.mismatches.is_empty());
        exact_all += usize::from(all_exact);
        for verdict in &outcome.verdicts {
            let entry = by_position.entry(verdict.position).or_default();
            entry.0 += 1;
            entry.1 += usize::from(verdict.mismatches.is_empty());
            entry.2 += verdict.cells;
            entry.3 += verdict.mismatches.len();
            cells += verdict.cells;
            wrong_cells += verdict.mismatches.len();
            unwatched += verdict.unwatched_air;
            for (source, (game, agreed)) in &verdict.by_source {
                let entry = sources.entry(source).or_default();
                entry.0 += game;
                entry.1 += agreed;
            }
            if verdict.position > 0 {
                later_chunks += 1;
                later_sensitive += usize::from(verdict.order_sensitive_cells > 0);
                sensitive_cells += verdict.order_sensitive_cells;
            }
            only_terrain += verdict.chain_only_air.0;
            only_decoration += verdict.chain_only_air.1;
            if let (false, Some(order)) = (verdict.mismatches.is_empty(), &verdict.order) {
                flagged_mismatch.0 += 1;
                flagged_mismatch.1 += usize::from(!order.deterministic);
            }
            trial_unsupported += usize::from(verdict.trial_unsupported);
            city += usize::from(verdict.city);
            for (name, count) in &verdict.unported {
                *unported.entry(name.clone()).or_default() += count;
            }
            for name in &verdict.assumed_flags {
                *assumed.entry(name.clone()).or_default() += 1;
            }
            for m in &verdict.mismatches {
                let kind = format!(
                    "game {} rust {} (carved {}) cause {}",
                    if m.game_air { "air" } else { "solid" },
                    if m.chain_air { "air" } else { "solid" },
                    if m.carved_air { "air" } else { "solid" },
                    m.cause
                );
                *kinds.entry(kind).or_default() += 1;
            }
            if !verdict.mismatches.is_empty() {
                println!(
                    "MISMATCH seed {} idx {} chunk {:?} (#{}): {} of {} cells; first {:?}",
                    outcome.seed,
                    outcome.index,
                    verdict.chunk,
                    verdict.position,
                    verdict.mismatches.len(),
                    verdict.cells,
                    verdict.mismatches.iter().take(4).collect::<Vec<_>>()
                );
                println!("  order analysis: {:?}", verdict.order);
            }
        }
        if verbose {
            println!(
                "seed {} idx {}: {} ms, layout {}",
                outcome.seed, outcome.index, outcome.millis, outcome.layout_ok
            );
        }
    }
    println!(
        "strongholds with shell cells: {strongholds}; generated layout differs from the game's in {layout_bad}"
    );
    println!("every portal chunk exact: {exact_all} of {strongholds}");
    for (position, (chunks, exact, cell_count, wrong)) in &by_position {
        println!(
            "portal chunk #{position}: exact in {exact} of {chunks} ({wrong} of {cell_count} cells wrong)"
        );
    }
    println!(
        "total cells {cells}, wrong {wrong_cells}; game air cells outside the watched shell {unwatched}"
    );
    println!(
        "chunks with an unsupported trial chamber piece {trial_unsupported}, with an ancient city {city}"
    );
    println!("game air cells by source: how many, and how many the chain also has as air");
    for (source, (game, agreed)) in &sources {
        println!("  {source}: {agreed} of {game}");
    }
    println!(
        "cells the chain has as air that the game does not: {only_terrain} from the carvers' terrain, {only_decoration} from decoration"
    );
    println!(
        "chunks with a mismatch: {}, of which the order analysis does not call deterministic: {}",
        flagged_mismatch.0, flagged_mismatch.1
    );
    println!(
        "later portal chunks whose shell changes when the earlier ones are not decorated first: {later_sensitive} of {later_chunks} ({sensitive_cells} cells)"
    );
    for (kind, count) in &kinds {
        println!("  mismatch: {kind}: {count}");
    }
    for (name, count) in &unported {
        println!("  unported planned feature: {name}: {count}");
    }
    for (name, count) in &assumed {
        println!("  structure block with assumed flags: {name}: {count} chunks");
    }
    println!("wall time {:.1}s", started.elapsed().as_secs_f64());
}
