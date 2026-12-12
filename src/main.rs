mod cli;
mod parse;
mod scan_runner;

use clap::Parser;

use crate::cli::{Args, Command};
use crate::scan_runner::{ScanOptions, run_scan};

fn main() {
    let args = Args::parse();

    let result = match args.command {
        Command::Scan {
            start,
            count,
            threads,
            output,
            checkpoint,
            resume,
            cpu,
            eyes,
            skip_biome_check,
        } => run_scan(&ScanOptions {
            start,
            count,
            threads,
            output,
            checkpoint,
            resume,
            force_cpu: cpu,
            eyes,
            check_biome: !skip_biome_check,
        }),
    };

    if let Err(e) = result {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}
