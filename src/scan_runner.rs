//! `scan` command: drives `portal_scan` over a range of low-48-bit seeds with checkpointing.

use std::fmt::Debug;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;
use seedcrack::biome::{DataError, StrongholdFinder};
use seedcrack::portal_scan::{Candidate, LOW_BITS, scan_low48_eyes};
use seedcrack::scan_gpu::{GpuError, GpuScanner, JobBatch};
use serde::{Deserialize, Serialize};
use snafu::{ResultExt, Snafu};

const WORLD_SEEDS_PER_LOW48: u64 = 1 << 16;
const DEFAULT_EYES: u32 = 12;
const DEFAULT_OUTPUT: &str = "candidates.txt";
const STRONGHOLDS_PER_WORLD: u64 = 128;

#[derive(Debug, Snafu)]
#[snafu(module, context(suffix(false)))]
pub enum ScanError {
    #[snafu(display("biome check unavailable; pass --skip-biome-check to scan without it"))]
    BiomeData { source: &'static DataError },
    #[snafu(display("cannot read checkpoint {}", path.display()))]
    ReadCheckpoint {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display("checkpoint {} is not valid", path.display()))]
    ParseCheckpoint {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[snafu(display("cannot encode the checkpoint"))]
    EncodeCheckpoint { source: serde_json::Error },
    #[snafu(display("cannot write checkpoint {}", path.display()))]
    WriteCheckpoint {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display("cannot append to {}", path.display()))]
    AppendOutput {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display("cannot start the layout thread pool"))]
    ThreadPool { source: rayon::ThreadPoolBuildError },
    #[snafu(display(
        "{setting} is {requested} but the checkpoint was written with {saved}; omit it to resume as saved"
    ))]
    ResumeMismatch {
        setting: &'static str,
        saved: Box<str>,
        requested: Box<str>,
    },
    #[snafu(display("GPU scan failed"))]
    Gpu { source: GpuError },
}

#[derive(Serialize, Deserialize)]
struct ScanCheckpoint {
    next_low48: u64,
    end_low48: u64,
    candidates: u64,
    #[serde(default)]
    shifted: u64,
    /// Absent in checkpoints written before these were recorded.
    #[serde(default)]
    eyes: Option<u32>,
    #[serde(default)]
    output: Option<PathBuf>,
}

/// The setting to resume with: the requested one if given, else the saved one.
fn resume_setting<T: PartialEq + Debug>(
    setting: &'static str,
    requested: Option<T>,
    saved: Option<T>,
) -> Result<Option<T>, ScanError> {
    match (requested, saved) {
        (Some(requested), Some(saved)) if requested != saved => scan_error::ResumeMismatch {
            setting,
            saved: format!("{saved:?}").into_boxed_str(),
            requested: format!("{requested:?}").into_boxed_str(),
        }
        .fail(),
        (requested, saved) => Ok(requested.or(saved)),
    }
}

fn format_rate(per_sec: f64) -> String {
    match per_sec {
        r if r >= 1e9 => format!("{:.2}G", r / 1e9),
        r if r >= 1e6 => format!("{:.1}M", r / 1e6),
        r => format!("{r:.0}"),
    }
}

pub struct ScanOptions {
    pub start: u64,
    pub count: Option<u64>,
    pub threads: Option<usize>,
    /// `None` means the checkpoint's on resume, else the default.
    pub output: Option<PathBuf>,
    pub checkpoint: PathBuf,
    pub resume: bool,
    pub force_cpu: bool,
    /// `None` means the checkpoint's on resume, else the default.
    pub eyes: Option<u32>,
    pub check_biome: bool,
}

#[expect(
    clippy::too_many_lines,
    reason = "the pipeline shares its counters with the loop"
)]
pub fn run_scan(options: &ScanOptions) -> Result<(), ScanError> {
    let ScanOptions {
        start,
        count,
        threads,
        resume,
        force_cpu,
        check_biome,
        ..
    } = *options;
    let checkpoint_path = options.checkpoint.as_path();
    let space = 1u64 << LOW_BITS;
    if check_biome {
        StrongholdFinder::try_new(0).context(scan_error::BiomeData)?;
    }
    let (mut next, end, mut total_candidates, mut total_shifted, eyes, output) = if resume {
        let text = fs::read_to_string(checkpoint_path).context(scan_error::ReadCheckpoint {
            path: checkpoint_path,
        })?;
        let ck: ScanCheckpoint =
            serde_json::from_str(&text).context(scan_error::ParseCheckpoint {
                path: checkpoint_path,
            })?;
        let eyes = resume_setting("--eyes", options.eyes, ck.eyes)?;
        let output = resume_setting("--output", options.output.clone(), ck.output)?;
        (
            ck.next_low48,
            ck.end_low48,
            ck.candidates,
            ck.shifted,
            eyes,
            output,
        )
    } else {
        let end = start.saturating_add(count.unwrap_or(space)).min(space);
        (start, end, 0, 0, options.eyes, options.output.clone())
    };
    let eyes = eyes.unwrap_or(DEFAULT_EYES);
    let output = output.unwrap_or_else(|| PathBuf::from(DEFAULT_OUTPUT));
    let output = output.as_path();
    let shifted_path = output.with_extension("shifted.txt");

    let gpu = if force_cpu {
        None
    } else {
        match GpuScanner::new() {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("GPU unavailable ({e}); using CPU");
                None
            }
        }
    };
    let threads = threads.unwrap_or_else(rayon::current_num_threads);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .context(scan_error::ThreadPool)?;
    let block = if gpu.is_some() {
        128
    } else {
        (threads as u64 * 4).max(8)
    };
    let started = Instant::now();
    let mut done_this_run = 0u64;

    eprintln!(
        "scanning low-48 seeds {next}..{end} ({} backend, {threads} layout threads, {eyes} eyes)",
        if gpu.is_some() { "GPU" } else { "CPU" },
    );

    let (tx, rx) = std::sync::mpsc::sync_channel::<(u64, u64, Work)>(1);
    std::thread::scope(|scope| -> Result<(), ScanError> {
        let pool = &pool;
        let use_gpu = gpu.is_some();
        let first = next;
        scope.spawn(move || {
            let mut lo = first;
            while lo < end {
                let hi = (lo + block).min(end);
                let work = if use_gpu {
                    Work::Layouts(pool.install(|| {
                        (lo..hi)
                            .into_par_iter()
                            .map(|low48| {
                                let mut batch = JobBatch::default();
                                batch.push_low48(low48, eyes);
                                batch
                            })
                            .reduce(JobBatch::default, |mut a, b| {
                                a.merge(b);
                                a
                            })
                    }))
                } else {
                    Work::Found(pool.install(|| {
                        (lo..hi)
                            .into_par_iter()
                            .flat_map_iter(|low48| scan_low48_eyes(low48, eyes))
                            .collect()
                    }))
                };
                if tx.send((lo, hi, work)).is_err() {
                    break;
                }
                lo = hi;
            }
        });

        for (lo, hi, work) in rx {
            let mut found = match (work, &gpu) {
                (Work::Layouts(batch), Some(gpu)) => gpu.scan(&batch).context(scan_error::Gpu)?,
                (Work::Found(found), _) => found,
                (Work::Layouts(_), None) => unreachable!("layouts are only built for the GPU"),
            };
            found.sort_by_key(|c| (c.world_seed, c.stronghold_index));
            let shifted = if check_biome {
                let (kept, shifted) = split_shifted(pool, found);
                found = kept;
                shifted
            } else {
                Vec::new()
            };
            append_candidates(output, &found, eyes)?;
            append_shifted(&shifted_path, &shifted, eyes)?;

            total_candidates += found.len() as u64;
            total_shifted += shifted.len() as u64;
            done_this_run += hi - lo;
            next = hi;

            let ck = ScanCheckpoint {
                next_low48: next,
                end_low48: end,
                candidates: total_candidates,
                shifted: total_shifted,
                eyes: Some(eyes),
                output: Some(output.to_owned()),
            };
            let json = serde_json::to_string(&ck).context(scan_error::EncodeCheckpoint)?;
            write_atomic(checkpoint_path, json.as_bytes()).context(
                scan_error::WriteCheckpoint {
                    path: checkpoint_path,
                },
            )?;

            let checks = done_this_run * WORLD_SEEDS_PER_LOW48 * STRONGHOLDS_PER_WORLD;
            let rate = checks as f64 / started.elapsed().as_secs_f64();
            eprintln!(
                "low48 {next}/{end} | {} portals/s | {} candidates | {} shifted",
                format_rate(rate),
                total_candidates,
                total_shifted
            );
        }
        Ok(())
    })
}

enum Work {
    Layouts(JobBatch),
    Found(Vec<Candidate>),
}

/// A candidate that the game moved off its ring position, with where it really starts.
struct Shifted {
    candidate: Candidate,
    start: (i32, i32),
}

fn split_shifted(
    pool: &rayon::ThreadPool,
    found: Vec<Candidate>,
) -> (Vec<Candidate>, Vec<Shifted>) {
    let placed: Vec<(Candidate, (i32, i32))> = pool.install(|| {
        found
            .into_par_iter()
            .map(|c| {
                let at = StrongholdFinder::new(c.world_seed).placement(c.stronghold_index);
                (c, (at.start.x, at.start.z))
            })
            .collect()
    });
    let mut kept = Vec::new();
    let mut shifted = Vec::new();
    for (candidate, start) in placed {
        if start == (candidate.chunk_x, candidate.chunk_z) {
            kept.push(candidate);
        } else {
            shifted.push(Shifted { candidate, start });
        }
    }
    (kept, shifted)
}

fn candidate_line(c: &Candidate, eyes: u32) -> String {
    let frames: Vec<String> = c
        .frames
        .iter()
        .map(|(x, y, z)| format!("{x},{y},{z}"))
        .collect();
    format!(
        "{} stronghold={} start_chunk={},{} eyes={} frames={}",
        c.world_seed,
        c.stronghold_index,
        c.chunk_x,
        c.chunk_z,
        eyes,
        frames.join(";")
    )
}

/// Replaces `path` through a synced temp file, so a crash leaves the old or the new contents.
fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let mut file = fs::File::create(&temp)?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&temp, path)
}

fn append_lines(path: &Path, lines: &[String]) -> Result<(), ScanError> {
    if lines.is_empty() {
        return Ok(());
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .context(scan_error::AppendOutput { path })?;
    lines
        .iter()
        .try_for_each(|line| writeln!(file, "{line}"))
        .context(scan_error::AppendOutput { path })
}

fn append_candidates(output: &Path, found: &[Candidate], eyes: u32) -> Result<(), ScanError> {
    let lines: Vec<String> = found.iter().map(|c| candidate_line(c, eyes)).collect();
    for line in &lines {
        println!("CANDIDATE {line}");
    }
    append_lines(output, &lines)
}

fn append_shifted(path: &Path, shifted: &[Shifted], eyes: u32) -> Result<(), ScanError> {
    let lines: Vec<String> = shifted
        .iter()
        .map(|s| {
            format!(
                "{} real_start={},{}",
                candidate_line(&s.candidate, eyes),
                s.start.0,
                s.start.1
            )
        })
        .collect();
    append_lines(path, &lines)
}

#[cfg(test)]
mod tests {
    use assert2::assert;

    use super::*;

    #[test]
    fn resume_takes_the_saved_setting_unless_contradicted() {
        assert!(resume_setting("--eyes", None, Some(5)).unwrap() == Some(5));
        assert!(resume_setting("--eyes", Some(5), Some(5)).unwrap() == Some(5));
        assert!(resume_setting("--eyes", Some(12), None).unwrap() == Some(12));
        assert!(let Err(ScanError::ResumeMismatch { .. }) = resume_setting("--eyes", Some(12), Some(5)));
    }
}
