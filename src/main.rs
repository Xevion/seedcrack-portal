mod certify_runner;
mod cli;
mod parse;
mod scan_runner;

use std::process::ExitCode;

use clap::Parser;

use snafu::Snafu;

use crate::certify_runner::{CertifyError, CertifyOptions, Target, run_certify};
use crate::cli::{Args, Command};
use crate::scan_runner::{ScanError, ScanOptions, run_scan};

#[derive(Debug, Snafu)]
enum CliError {
    #[snafu(transparent)]
    Scan { source: ScanError },
    #[snafu(transparent)]
    Certify { source: CertifyError },
}

fn run(command: Command) -> Result<(), CliError> {
    match command {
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
        })?,
        Command::Certify {
            seed,
            stronghold,
            input,
            eyes,
            brief,
        } => run_certify(&CertifyOptions {
            target: match (seed, stronghold, input) {
                (Some(seed), Some(stronghold), _) => Target::Stronghold { seed, stronghold },
                (.., Some(path)) => Target::Lines(path),
                _ => unreachable!("clap requires a seed with a stronghold, or an input"),
            },
            eyes,
            brief,
        })?,
    }
    Ok(())
}

fn main() -> ExitCode {
    let result = run(Args::parse().command);

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {}", snafu::Report::from_error(error));
            ExitCode::FAILURE
        }
    }
}
