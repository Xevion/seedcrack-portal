mod cli;
mod parse;
mod scan_runner;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::{Args, Command};
use crate::scan_runner::{ScanOptions, run_scan};

fn main() -> ExitCode {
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
            max_pick,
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
            max_pick,
            check_biome: !skip_biome_check,
        }),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {}", snafu::Report::from_error(error));
            ExitCode::FAILURE
        }
    }
}
