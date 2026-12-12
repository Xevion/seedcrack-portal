//! Checks the decoration-order analysis against the game's two extreme orders.
//!
//! usage: `order_compare --iso-deco FILE --iso FILE --nbr FILE [--verbose] [--limit N] [--only SEED:INDEX] [--fixture-out FILE] [--nbr-structs FILE]`
//!
//! `--iso-deco` and `--iso` come from one `run_oracle.sh run --order iso --census --air-cells
//! --feature-snap 2 --feature-out FILE --out FILE` run (the portal chunks decorated alone, the
//! 5x5 chunks around them recorded as carved terrain); `--nbr` from the same strongholds with
//! `--order nbr --census --air-cells` (neighbours decorated first). Per stronghold the portal
//! chunk's shell cells are compared: the game's air state in each run against the analysis'
//! prediction, and every difference between the runs against the analysis' verdict.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "throwaway tool: fail loudly on bad input"
)]

#[path = "../tests/common/feature_oracle.rs"]
mod oracle;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};

use oracle::{Deco, StructIndex, order_case};
use seedcrack::features::Decorator;
use serde_json::Value;

fn read_lines(path: &str) -> impl Iterator<Item = String> {
    BufReader::new(std::fs::File::open(path).expect("file"))
        .lines()
        .map(|line| line.expect("line"))
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

#[derive(serde::Deserialize)]
struct Header {
    seed: i64,
    cx: i32,
    cz: i32,
}

struct Run {
    record: Value,
    line: String,
}

fn strongholds(path: &str) -> HashMap<(i64, i64), Run> {
    read_lines(path)
        .filter_map(|line| Some((serde_json::from_str::<Value>(&line).ok()?, line)))
        .filter(|(r, _)| r.get("chunks").is_some())
        .map(|(r, line)| {
            (
                (r["seed"].as_i64().unwrap(), r["index"].as_i64().unwrap()),
                Run { record: r, line },
            )
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "--verbose");
    let only: Option<(i64, i64)> = flag(&args, "--only").map(|v| {
        let (seed, index) = v.split_once(':').expect("SEED:INDEX");
        (seed.parse().unwrap(), index.parse().unwrap())
    });
    let structs = flag(&args, "--nbr-structs").map(|path| StructIndex::open(&path));
    let fixture_out = flag(&args, "--fixture-out");
    let mut picks: [Option<(usize, String)>; 2] = [None, None];
    let limit: usize = flag(&args, "--limit").map_or(usize::MAX, |v| v.parse().unwrap());
    let deco_path = flag(&args, "--iso-deco").expect("--iso-deco");
    let iso = strongholds(&flag(&args, "--iso").expect("--iso"));
    let nbr = strongholds(&flag(&args, "--nbr").expect("--nbr"));

    let mut decorators: BTreeMap<i64, Decorator> = BTreeMap::new();
    let (mut total, mut iso_exact, mut nbr_in_set, mut nbr_checked) = (0, 0, 0, 0);
    let (mut flagged, mut differ, mut differ_flagged, mut skipped) = (0, 0, 0, 0);
    let (mut flagged_modelled, mut differ_modelled) = (0, 0);
    let (mut opaque_checked, mut opaque_in_set) = (0, 0);
    let mut missed: Vec<String> = Vec::new();
    let mut iso_miss: Vec<String> = Vec::new();
    let mut unported: BTreeMap<String, usize> = BTreeMap::new();
    let mut keys: Vec<_> = iso.keys().copied().collect();
    keys.sort_unstable();
    let mut wanted: HashMap<(i64, i32, i32), (i64, i64)> = HashMap::new();
    for key in keys
        .into_iter()
        .filter(|&key| only.is_none_or(|only| only == key))
        .take(limit)
    {
        let first = &iso[&key].record["chunks"][0];
        wanted.insert(
            (
                key.0,
                first["cx"].as_i64().unwrap() as i32,
                first["cz"].as_i64().unwrap() as i32,
            ),
            key,
        );
    }
    for line in read_lines(&deco_path) {
        let header: Header = serde_json::from_str(&line).expect("deco header");
        let Some(&key) = wanted.get(&(header.seed, header.cx, header.cz)) else {
            continue;
        };
        let deco: Deco = serde_json::from_str(&line).expect("deco");
        let (Some(a), Some(b)) = (iso.get(&key), nbr.get(&key)) else {
            continue;
        };
        decorators.retain(|&seed, _| seed == key.0);
        let decorator = decorators
            .entry(key.0)
            .or_insert_with(|| Decorator::try_new(key.0).expect("worldgen data"));
        let Some(case) = order_case(decorator, &deco, &a.record, &b.record, structs.as_ref())
        else {
            skipped += 1;
            continue;
        };
        let label = format!("seed {} idx {} chunk {:?}", key.0, key.1, case.chunk);
        total += 1;
        for name in &case.unported {
            *unported.entry(name.clone()).or_default() += 1;
        }
        iso_exact += usize::from(case.iso_exact);
        if !case.iso_exact {
            iso_miss.push(format!("{label}: {:?}", case.iso_mismatch));
        }
        flagged += usize::from(case.flagged);
        flagged_modelled += usize::from(case.flagged_by_features);
        if case.differs {
            differ += 1;
            differ_modelled += usize::from(case.flagged_by_features);
            if case.flagged {
                differ_flagged += 1;
            } else {
                missed.push(format!("{label}: {:?}", case.why_differs));
            }
        }
        if let Some(found) = case.nbr_in_set {
            nbr_checked += 1;
            nbr_in_set += usize::from(found);
        }
        if let Some(found) = case.nbr_in_set_unmodelled {
            opaque_checked += 1;
            opaque_in_set += usize::from(found);
        }
        let slot = match (
            case.differs && case.flagged_by_features,
            case.flagged || case.differs,
        ) {
            (true, _) => Some(0),
            (false, false) => Some(1),
            _ => None,
        };
        if let Some(slot) = slot
            && picks[slot]
                .as_ref()
                .is_none_or(|(size, _)| line.len() < *size)
        {
            picks[slot] = Some((line.len(), format!("{line}\n{}\n{}", a.line, b.line)));
        }
        if verbose {
            println!(
                "{label}: {} cells, conflicts {:?}, flagged {}, game differs {}",
                case.watch, case.conflicting, case.flagged, case.differs
            );
        }
    }
    if let Some(path) = fixture_out {
        let text: Vec<String> = picks.into_iter().flatten().map(|(_, text)| text).collect();
        std::fs::write(path, text.join("\n") + "\n").expect("fixture file");
    }
    println!(
        "strongholds analysed {total} (skipped {skipped} with no shell cells in the portal chunk, {} without a decoration record)",
        wanted.len() - total - skipped
    );
    println!("iso: port prediction equals the game's shell air in {iso_exact}");
    println!(
        "order-dependent verdicts: {flagged} (outcomes differ across orders, or too many conflicting neighbours to enumerate, or unmodelled stronghold pieces conflict)"
    );
    println!(
        "strongholds with some neighbour conflicting through ported features or recorded structure writes: {flagged_modelled} (most leave the shell the same in every order)"
    );
    println!(
        "game iso vs nbr differ: {differ}, of which flagged: {differ_flagged} (a neighbour conflicting through ported features or recorded structures: {differ_modelled})"
    );
    println!(
        "nbr game outcome among the predicted outcomes: {nbr_in_set} of {nbr_checked} (verdicts with all outcomes enumerated)"
    );
    println!(
        "  with the stronghold's pieces unmodelled: {opaque_in_set} of {opaque_checked} (the pieces' own writes are not simulated)"
    );
    for line in &iso_miss {
        println!("iso mismatch: {line}");
    }
    for line in &missed {
        println!("difference not flagged: {line}");
    }
    println!("unported planned features in the 3x3 (calls):");
    for (name, count) in &unported {
        println!("  {name}: {count}");
    }
}
