//! Compares the feature ports with a dump of the game's chunk decorations.
//!
//! usage: `feature_compare [--verbose] [--limit N] DUMP_JSONL...`
//!
//! The dump comes from `scripts/ground-truth/run_oracle.sh run --feature-out FILE`. Reported per
//! placed feature: calls replayed, how many matched the game's writes cell for cell, how many of
//! them wrote anything, and how many read outside the recorded window.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "throwaway tool: fail loudly on bad input"
)]

#[path = "../tests/common/feature_oracle.rs"]
mod oracle;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};

use oracle::{Deco, replay, summarize};
use seedcrack::features::Decorator;

fn main() {
    let mut verbose = false;
    let mut limit = usize::MAX;
    let mut paths = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--verbose" => verbose = true,
            "--limit" => limit = args.next().expect("count").parse().expect("number"),
            _ => paths.push(arg),
        }
    }
    let mut decorators: BTreeMap<i64, Decorator> = BTreeMap::new();
    let mut reports = Vec::new();
    let mut unsupported: BTreeMap<String, usize> = BTreeMap::new();
    let mut unplanned: BTreeMap<String, usize> = BTreeMap::new();
    let mut decorations = 0;
    'files: for path in &paths {
        let reader = BufReader::new(std::fs::File::open(path).expect("dump file"));
        for line in reader.lines() {
            if decorations >= limit {
                break 'files;
            }
            let deco: Deco = serde_json::from_str(&line.expect("line")).expect("record");
            let decorator = decorators
                .entry(deco.seed)
                .or_insert_with(|| Decorator::try_new(deco.seed).expect("worldgen data"));
            let report = replay(&deco, decorator);
            decorations += 1;
            for name in &report.unsupported {
                *unsupported.entry(name.clone()).or_default() += 1;
            }
            for (_, _, name) in &report.unplanned {
                *unplanned.entry(name.clone()).or_default() += 1;
            }
            if verbose {
                for call in report.calls.iter().filter(|c| !c.exact) {
                    println!(
                        "seed {} chunk ({}, {}) {}: {}",
                        deco.seed,
                        report.cx,
                        report.cz,
                        call.name,
                        call.first_diff.as_deref().unwrap_or("?")
                    );
                }
            }
            reports.push(report);
        }
    }
    println!("{decorations} decorations");
    println!(
        "feature: calls, exact, active calls, calls reading outside the window, then exact among the rest"
    );
    for (name, t) in summarize(&reports) {
        println!(
            "  {name}: {}, {}, {}, {}, {} of {}",
            t.calls, t.exact, t.active, t.outside, t.clean_exact, t.clean
        );
    }
    println!("not ported (planned calls):");
    for (name, count) in &unsupported {
        println!("  {name}: {count}");
    }
    if !unplanned.is_empty() {
        println!("recorded calls the plan lacks:");
        for (name, count) in &unplanned {
            println!("  {name}: {count}");
        }
    }
}
