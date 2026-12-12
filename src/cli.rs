//! Command-line interface definitions

use clap::{ArgGroup, Parser, Subcommand};
use std::path::PathBuf;

use seedcrack::biome::MAX_PICK;

use crate::parse::parse_count;

/// Minecraft End portal seed cracker
/// Searches for world seeds whose stronghold portal has all 12 frames filled with eyes
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
pub struct Args {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Search world seeds for strongholds whose portal has all 12 eyes
    Scan {
        /// First low-48-bit seed to scan (accepts 1T, 1B, 1M, 1K, `1_000_000`)
        #[arg(short, long, value_parser = parse_count, default_value = "0")]
        start: u64,

        /// Number of low-48-bit seeds to scan (each covers 65,536 world seeds)
        #[arg(short, long, value_parser = parse_count, conflicts_with = "resume")]
        count: Option<u64>,

        /// Number of threads (default: all cores)
        #[arg(short = 'j', long)]
        threads: Option<usize>,

        /// File that candidate world seeds are appended to, with their certificates; failed
        /// certificates go to a `.failed.txt` file beside it [default: candidates.txt, or the
        /// checkpoint's on --resume]
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Checkpoint file for resumable scans
        #[arg(long, default_value = "scan_checkpoint.json")]
        checkpoint: PathBuf,

        /// Resume from the checkpoint instead of --start
        #[arg(short, long, conflicts_with = "start")]
        resume: bool,

        /// Force the CPU backend (default: CUDA GPU when available)
        #[arg(long)]
        cpu: bool,

        /// Require only the first N frames to have eyes, for validation runs [default: 12, or the
        /// checkpoint's on --resume]
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=12))]
        eyes: Option<u32>,

        /// Scan a stronghold only when its biome search would keep one of the first N+1 quarts of
        /// an all-preferred square; lower values scan fewer strongholds, whose predicted start
        /// chunk is real more often [default: 200, or the checkpoint's on --resume]
        #[arg(long, value_parser = clap::value_parser!(u32).range(0..=i64::from(MAX_PICK)))]
        max_pick: Option<u32>,

        /// Keep candidates whose stronghold the game does not start at the chunk scanned
        #[arg(long)]
        skip_biome_check: bool,
    },

    /// Certify candidates: re-roll their portal eyes at the exact draw offsets
    ///
    /// Computes from the world seed which shell cells of the stronghold's earlier pieces are air,
    /// and prints the certificate: its verdict, the offsets scanned and exact per eye chunk, and
    /// every air cell with its cause. The verdict is deterministic for the ported features only.
    #[command(group(ArgGroup::new("target").required(true).args(["seed", "input"])))]
    Certify {
        /// World seed to certify; needs --stronghold
        #[arg(allow_negative_numbers = true, requires = "stronghold")]
        seed: Option<i64>,

        /// Index of the stronghold (0..=127)
        #[arg(short, long, requires = "seed")]
        stronghold: Option<usize>,

        /// File of candidate lines to certify, as `scan` writes them (`-` for stdin)
        #[arg(short, long)]
        input: Option<PathBuf>,

        /// Frames that must have eyes [default: 12, or each candidate line's `eyes=`]
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=12))]
        eyes: Option<u32>,

        /// One certificate line per candidate instead of the full report
        #[arg(long)]
        brief: bool,
    },
}
