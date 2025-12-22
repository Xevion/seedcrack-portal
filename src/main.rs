mod backends;
mod benchmark;
mod checkpoint;
mod cli;
mod cpu;
mod cuda;
mod gpu;
mod orchestrate;
mod parse;
mod progress;
mod reverse;
mod reverse_cpu;
mod reverse_gpu;
mod reverse_runner;
mod reverse_searcher;
mod rng;
mod searcher;
pub mod stronghold;
mod verify;

use clap::Parser;

use crate::benchmark::run_benchmark;
use crate::cli::{Args, Command};
use crate::orchestrate::{run_search, SearchArgs};
use crate::reverse_runner::run_reverse_lookup;
use crate::verify::verify_seed;

fn main() {
    let args = Args::parse();

    let result = match args.command {
        Command::Search {
            start,
            count,
            end,
            mode,
            checkpoint,
            resume,
            checkpoint_interval,
            output,
            output_mode,
            cpu,
            gpu,
            threads,
            dry_run,
            no_prompt,
            validate_gpu,
        } => {
            let search_args = SearchArgs {
                start,
                count,
                end,
                mode,
                checkpoint,
                resume,
                checkpoint_interval,
                output,
                output_mode,
                cpu,
                gpu,
                threads,
                dry_run,
                no_prompt,
                validate_gpu,
            };
            run_search(search_args)
        }

        Command::Reverse {
            input,
            output,
            start,
            count,
            end,
            checkpoint,
            resume,
            cpu,
            gpu,
            threads,
            bench,
        } => run_reverse_lookup(
            &input, &output, start, count, end, &checkpoint, resume, threads, bench, cpu, gpu,
        ),

        Command::Verify {
            seed,
            file,
            detailed,
        } => {
            if let Some(s) = seed {
                verify_seed(s, detailed, None);
            }
            Ok(())
        }

        Command::Bench { cpu, gpu, duration } => run_benchmark(cpu, gpu, duration).map(|_| ()),
    };

    if let Err(e) = result {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}
