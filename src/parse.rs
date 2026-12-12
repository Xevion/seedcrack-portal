//! Parsing of human-readable counts

use snafu::Snafu;

#[derive(Debug, Snafu)]
#[snafu(display(
    "invalid count {input:?}; use a number like 1000, 1_000_000, 1.5M, 2B, 1T or 1e12"
))]
pub struct ParseCountError {
    input: String,
}

/// Parse human-readable count formats
/// Accepts: 1T, 1B, 1M, 1K, `1_000_000`, 1e12, plain numbers
/// Examples: "1T" -> `1_000_000_000_000`, "100M" -> `100_000_000`
pub fn parse_count(input: &str) -> Result<u64, ParseCountError> {
    let s = input.trim().replace('_', "");
    let invalid = || ParseCountError {
        input: input.to_owned(),
    };
    let scale = |suffix: char| match suffix.to_ascii_uppercase() {
        'T' => Some(1e12),
        'B' => Some(1e9),
        'M' => Some(1e6),
        'K' => Some(1e3),
        _ => None,
    };
    if let Some((number, factor)) = s
        .chars()
        .last()
        .and_then(scale)
        .map(|factor| (&s[..s.len() - 1], factor))
    {
        let base: f64 = number.parse().map_err(|_| invalid())?;
        return Ok((base * factor) as u64);
    }
    if s.contains(['e', 'E']) {
        let value: f64 = s.parse().map_err(|_| invalid())?;
        return Ok(value as u64);
    }
    s.parse().map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert2::assert;

    #[test]
    fn test_parse_count() {
        assert!(parse_count("1000").unwrap() == 1_000);
        assert!(parse_count("1_000_000").unwrap() == 1_000_000);
        assert!(parse_count("1K").unwrap() == 1_000);
        assert!(parse_count("1M").unwrap() == 1_000_000);
        assert!(parse_count("1B").unwrap() == 1_000_000_000);
        assert!(parse_count("1T").unwrap() == 1_000_000_000_000);
        assert!(parse_count("1.5T").unwrap() == 1_500_000_000_000);
        assert!(parse_count("1e12").unwrap() == 1_000_000_000_000);
    }
}
