//! The whole chain (carver terrain, mineshaft and trial chamber writes, feature decoration)
//! computed from the world seed alone, against the shell air the real game had when each
//! stronghold started placing (`scripts/ground-truth/run_oracle.sh run --order iso --census
//! --air-cells`, cut with `scripts/ground-truth/chain_fixture.py`). Needs the local 1.21.11 jar
//! like the other ground-truth tests.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixture loading should fail loudly"
)]

mod common {
    pub mod chain_oracle;
}

use std::collections::HashSet;

use rayon::prelude::*;

use assert2::check;
use common::chain_oracle::{Truth, compare};
use seedcrack::certify::{SeedState, eye_chunks};

const FIXTURE: &str = include_str!("data/chain_oracle/strongholds.jsonl");

fn truths() -> Vec<Truth> {
    FIXTURE
        .lines()
        .map(|line| {
            let record = serde_json::from_str(line).expect("fixture json");
            Truth::parse(&record).expect("fixture record")
        })
        .collect()
}

/// What one stronghold's comparison found.
#[derive(Default)]
struct Summary {
    compared: usize,
    later: usize,
    order_sensitive: usize,
    flagged: usize,
    problems: Vec<String>,
    causes: HashSet<String>,
}

fn run(truth: &Truth) -> Summary {
    let mut summary = Summary::default();
    let stronghold = truth.generate();
    if !truth.layout_matches(&stronghold) {
        summary
            .problems
            .push(format!("seed {}: generated layout differs", truth.seed));
    }
    let mut state = SeedState::try_new(truth.seed).expect("worldgen data");
    for verdict in compare(truth, &stronghold, &mut state, true) {
        // A disagreement is acceptable only where the order analysis already says the chunk's
        // answer is not fixed by the chain's inputs.
        let explained = verdict
            .order
            .as_ref()
            .is_some_and(|order| !order.deterministic && order.unmodelled);
        if verdict.unwatched_air != 0 || !(verdict.mismatches.is_empty() || explained) {
            summary.problems.push(format!(
                "seed {} idx {} chunk {:?}: {} air outside the shell, {:?}",
                truth.seed,
                truth.index,
                verdict.chunk,
                verdict.unwatched_air,
                &verdict.mismatches[..verdict.mismatches.len().min(4)]
            ));
        }
        summary.flagged += usize::from(!verdict.mismatches.is_empty());
        summary.order_sensitive += usize::from(verdict.order_sensitive_cells > 0);
        summary.later += usize::from(verdict.position > 0);
        summary.compared += 1;
    }
    for chunk in &truth.chunks {
        summary.causes.extend(chunk.air.values().cloned());
    }
    summary
}

#[test]
fn chained_ports_leave_the_shell_air_the_game_left() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(6)
        .build()
        .expect("thread pool");
    let truths = truths();
    let summaries: Vec<Summary> = pool.install(|| truths.par_iter().map(run).collect());
    let problems: Vec<&String> = summaries.iter().flat_map(|s| &s.problems).collect();
    check!(problems.is_empty(), "{problems:#?}");
    let compared: usize = summaries.iter().map(|s| s.compared).sum();
    let later: usize = summaries.iter().map(|s| s.later).sum();
    let order_sensitive: usize = summaries.iter().map(|s| s.order_sensitive).sum();
    let flagged: usize = summaries.iter().map(|s| s.flagged).sum();
    let causes: HashSet<&String> = summaries.iter().flat_map(|s| &s.causes).collect();
    check!(compared >= 20);
    check!(later >= 3);
    check!(
        order_sensitive >= 1,
        "decorating the earlier portal chunks first changes no later chunk's shell"
    );
    check!(flagged <= 2, "{flagged} chunks disagree with the game");
    for needed in [
        "structure / minecraft:mineshaft",
        "trial_chambers",
        "amethyst_geode]",
        "monster_room",
        "lake_lava_underground]",
        "carver:minecraft:canyon",
        "carver:minecraft:cave",
    ] {
        check!(
            causes.iter().any(|cause| cause.contains(needed)),
            "the fixture holds no air from {needed}"
        );
    }
}

#[test]
fn every_chunk_with_frames_is_certified_not_only_the_first() {
    let mut multi = 0;
    for truth in truths() {
        let stronghold = truth.generate();
        let frames = eye_chunks(&stronghold);
        let recorded: HashSet<_> = truth.chunks.iter().map(|c| c.chunk).collect();
        check!(frames.iter().all(|chunk| recorded.contains(chunk)));
        multi += usize::from(frames.len() > 1);
    }
    check!(multi >= 3);
}
