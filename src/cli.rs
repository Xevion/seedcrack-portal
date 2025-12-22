//! Command-line interface definitions

use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

use crate::parse::{parse_count, parse_duration_secs, parse_seed};

/// Full Minecraft seed space: 2^48 seeds
pub const FULL_SEARCH_SPACE: u64 = 281_474_976_710_656;

/// Default search count: full Minecraft seed space (2^48)
pub const DEFAULT_COUNT: u64 = FULL_SEARCH_SPACE;

/// Minecraft Portal Seed Cracker
/// Searches for portal seeds where all 12 end portal frames have eyes
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
pub struct Args {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Search for portal seeds where all 12 end portal frames have eyes
    #[command(alias = "portals")]
    Search {
        /// Starting seed (accepts decimal, hex 0x..., binary 0b...)
        #[arg(short, long, value_parser = parse_seed, default_value = "0")]
        start: i64,

        /// Number of seeds to search (accepts: 1T, 1B, 1M, 1K, 1_000_000)
        #[arg(short, long, value_parser = parse_count)]
        count: Option<u64>,

        /// Ending seed (exclusive, conflicts with --count)
        #[arg(short = 'e', long, value_parser = parse_seed, conflicts_with = "count")]
        end: Option<i64>,

        /// Search mode preset
        #[arg(long, value_enum)]
        mode: Option<SearchMode>,

        /// Checkpoint file for resumable searches
        #[arg(long, default_value = "checkpoint.json")]
        checkpoint: PathBuf,

        /// Resume from last checkpoint (incompatible with --start)
        #[arg(short, long, conflicts_with = "start")]
        resume: bool,

        /// Checkpoint interval (time-based: 5s, 10m, 1h)
        #[arg(long, value_parser = parse_duration_secs, default_value = "5s")]
        checkpoint_interval: u64,

        /// Output file for found seeds
        #[arg(short, long, default_value = "found_seeds.txt")]
        output: PathBuf,

        /// Output mode
        #[arg(long, value_enum, default_value = "normal")]
        output_mode: OutputMode,

        /// Force CPU mode (multi-threaded)
        #[arg(long, conflicts_with = "gpu")]
        cpu: bool,

        /// Force GPU mode (CUDA)
        #[arg(long, conflicts_with = "cpu")]
        gpu: bool,

        /// Number of CPU threads (default: all cores)
        #[arg(long, requires = "cpu")]
        threads: Option<usize>,

        /// Show configuration and exit (don't search)
        #[arg(long)]
        dry_run: bool,

        /// Disable interactive prompts (for scripting)
        #[arg(long)]
        no_prompt: bool,

        /// Validate GPU implementation against CPU
        #[arg(long)]
        validate_gpu: bool,
    },

    /// Find world seeds that produce matching portal seeds (reverse lookup)
    #[command(alias = "worlds")]
    Reverse {
        /// File containing valid portal seeds (one per line)
        #[arg(short = 'i', long, default_value = "found_seeds.txt")]
        input: PathBuf,

        /// Output file for matching world seeds with coordinates
        #[arg(short, long, default_value = "world_seeds.txt")]
        output: PathBuf,

        /// Starting world seed to check
        #[arg(short, long, value_parser = parse_seed, default_value = "0")]
        start: i64,

        /// Number of world seeds to check (defaults to full search)
        #[arg(short, long, value_parser = parse_count)]
        count: Option<u64>,

        /// Ending world seed (exclusive, conflicts with --count)
        #[arg(short = 'e', long, value_parser = parse_seed, conflicts_with = "count")]
        end: Option<i64>,

        /// Checkpoint file for resumable lookup
        #[arg(long, default_value = "reverse_checkpoint.json")]
        checkpoint: PathBuf,

        /// Resume from last checkpoint
        #[arg(short, long)]
        resume: bool,

        /// Force CPU mode (multi-threaded)
        #[arg(long, conflicts_with = "gpu")]
        cpu: bool,

        /// Force GPU mode (CUDA)
        #[arg(long, conflicts_with = "gpu")]
        gpu: bool,

        /// Number of threads (default: all cores)
        #[arg(short = 'j', long, requires = "cpu")]
        threads: Option<usize>,

        /// Benchmark mode: measure lookup throughput
        #[arg(long)]
        bench: bool,
    },

    /// Verify a specific seed's portal eye pattern
    Verify {
        /// Seed to verify (optional if --file is provided)
        #[arg(value_parser = parse_seed)]
        seed: Option<i64>,

        /// File containing seeds to verify (one per line, default: found_seeds.txt)
        #[arg(short, long, default_value = "found_seeds.txt")]
        file: PathBuf,

        /// Show detailed frame-by-frame output
        #[arg(long)]
        detailed: bool,
    },

    /// Benchmark search throughput
    Bench {
        /// Benchmark CPU only
        #[arg(long, conflicts_with = "gpu")]
        cpu: bool,

        /// Benchmark GPU only
        #[arg(long, conflicts_with = "cpu")]
        gpu: bool,

        /// Benchmark duration in seconds per backend
        #[arg(long, default_value = "5")]
        duration: u64,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SearchMode {
    /// Quick test (1M seeds, frequent checkpoints)
    Test,
    /// Short run (1B seeds)
    Short,
    /// Long run (100B seeds)
    Long,
    /// Full search (2^48 seeds)
    Full,
    /// Distributed node (no auto-checkpoint)
    Distributed,
}

impl SearchMode {
    pub fn default_count(&self) -> u64 {
        match self {
            Self::Test => 1_000_000,
            Self::Short => 1_000_000_000,
            Self::Long => 100_000_000_000,
            Self::Full => FULL_SEARCH_SPACE,
            Self::Distributed => 1_000_000_000_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, ValueEnum)]
pub enum OutputMode {
    /// Full progress bar (default)
    Normal,
    /// Minimal output (found seeds only)
    Quiet,
    /// Detailed stats
    Verbose,
    /// Machine-readable JSON
    Json,
}

/// Arguments for the search command (extracted for easier passing)
pub struct SearchArgs {
    pub start: i64,
    pub count: Option<u64>,
    pub end: Option<i64>,
    pub mode: Option<SearchMode>,
    pub checkpoint: PathBuf,
    pub resume: bool,
    pub checkpoint_interval: u64,
    pub output: PathBuf,
    pub output_mode: OutputMode,
    pub cpu: bool,
    pub gpu: bool,
    pub threads: Option<usize>,
    pub dry_run: bool,
    pub no_prompt: bool,
    pub validate_gpu: bool,
}
