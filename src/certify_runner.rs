//! `certify` command: the certificate of one stronghold or of every line of a candidate file.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use seedcrack::biome::{DataError, StrongholdFinder};
use seedcrack::certify::certify_portal;
use snafu::{ResultExt, Snafu};

const DEFAULT_EYES: u32 = 12;

#[derive(Debug, Snafu)]
#[snafu(module, context(suffix(false)))]
pub enum CertifyError {
    #[snafu(display("worldgen data unavailable; set MC_JAR to a 1.21.11 jar"))]
    WorldgenData { source: &'static DataError },
    #[snafu(display("cannot read {}", path.display()))]
    ReadInput {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display("line {number} is not a candidate line: {text}"))]
    BadLine { number: usize, text: Box<str> },
    #[snafu(display("stronghold {index} does not exist; a world has {count}"))]
    NoSuchStronghold { index: usize, count: usize },
}

pub enum Target {
    Stronghold {
        seed: i64,
        stronghold: usize,
    },
    /// A candidate file, or `-` for standard input.
    Lines(PathBuf),
}

pub struct CertifyOptions {
    pub target: Target,
    /// `None` means each line's `eyes=`, else the default.
    pub eyes: Option<u32>,
    pub brief: bool,
}

struct Request {
    world_seed: i64,
    stronghold: usize,
    eyes: Option<u32>,
}

/// The seed, stronghold index and required eyes of a line `scan` wrote; the start chunk is
/// recomputed from the biome search rather than trusted.
fn parse_line(line: &str) -> Option<Request> {
    let mut words = line.split_whitespace();
    let world_seed = words.next()?.parse().ok()?;
    let field = |name: &str| {
        line.split_whitespace()
            .find_map(|word| word.strip_prefix(name))
    };
    Some(Request {
        world_seed,
        stronghold: field("stronghold=")?.parse().ok()?,
        eyes: field("eyes=").and_then(|eyes| eyes.parse().ok()),
    })
}

fn read_input(path: &Path) -> Result<String, CertifyError> {
    if path == Path::new("-") {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context(certify_error::ReadInput { path })?;
        return Ok(text);
    }
    fs::read_to_string(path).context(certify_error::ReadInput { path })
}

fn requests(target: &Target) -> Result<Vec<Request>, CertifyError> {
    match target {
        Target::Stronghold { seed, stronghold } => Ok(vec![Request {
            world_seed: *seed,
            stronghold: *stronghold,
            eyes: None,
        }]),
        Target::Lines(path) => read_input(path)?
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(number, line)| {
                parse_line(line).ok_or_else(|| CertifyError::BadLine {
                    number: number + 1,
                    text: line.into(),
                })
            })
            .collect(),
    }
}

pub fn run_certify(options: &CertifyOptions) -> Result<(), CertifyError> {
    for request in requests(&options.target)? {
        let mut finder =
            StrongholdFinder::try_new(request.world_seed).context(certify_error::WorldgenData)?;
        if request.stronghold >= finder.len() {
            return certify_error::NoSuchStronghold {
                index: request.stronghold,
                count: finder.len(),
            }
            .fail();
        }
        let placement = finder.placement(request.stronghold);
        let eyes = options.eyes.or(request.eyes).unwrap_or(DEFAULT_EYES);
        let certificate = certify_portal(request.world_seed, placement.start, eyes)
            .context(certify_error::WorldgenData)?;
        let location = format!(
            "stronghold={} start_chunk={},{}",
            request.stronghold, placement.start.x, placement.start.z
        );
        if options.brief {
            println!(
                "{} {location} eyes={eyes} {}",
                request.world_seed,
                certificate.summary()
            );
        } else {
            println!(
                "{location} ring_chunk={},{}",
                placement.ring.x, placement.ring.z
            );
            println!("{}", certificate.report());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use assert2::assert;

    use super::*;

    #[test]
    fn a_line_with_a_certificate_still_parses() {
        let line = "-4009611042014201934 stronghold=0 start_chunk=103,72 eyes=12 frames=1,2,3;4,5,6 verdict=certified cert_eyes=12/12";
        let request = parse_line(line).unwrap();
        assert!(request.world_seed == -4_009_611_042_014_201_934);
        assert!(request.stronghold == 0);
        assert!(request.eyes == Some(12));
        assert!(parse_line("not a candidate").is_none());
    }
}
