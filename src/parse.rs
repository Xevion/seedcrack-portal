//! Parsing of human-readable counts

/// Parse human-readable count formats
/// Accepts: 1T, 1B, 1M, 1K, 1_000_000, 1e12, plain numbers
/// Examples: "1T" -> 1_000_000_000_000, "100M" -> 100_000_000
pub fn parse_count(s: &str) -> Result<u64, String> {
    let s = s.trim().replace('_', "");

    // Check for suffix
    if let Some(stripped) = s.strip_suffix('T').or_else(|| s.strip_suffix('t')) {
        let base: f64 = stripped
            .parse()
            .map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000_000_000_000.0) as u64);
    }

    if let Some(stripped) = s.strip_suffix('B').or_else(|| s.strip_suffix('b')) {
        let base: f64 = stripped
            .parse()
            .map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000_000_000.0) as u64);
    }

    if let Some(stripped) = s.strip_suffix('M').or_else(|| s.strip_suffix('m')) {
        let base: f64 = stripped
            .parse()
            .map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000_000.0) as u64);
    }

    if let Some(stripped) = s.strip_suffix('K').or_else(|| s.strip_suffix('k')) {
        let base: f64 = stripped
            .parse()
            .map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000.0) as u64);
    }

    // Try scientific notation
    if s.contains('e') || s.contains('E') {
        let value: f64 = s.parse().map_err(|e| format!("Invalid number: {}", e))?;
        return Ok(value as u64);
    }

    // Plain integer
    s.parse::<u64>()
        .map_err(|e| format!("Invalid number: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_count() {
        assert_eq!(parse_count("1000").unwrap(), 1_000);
        assert_eq!(parse_count("1_000_000").unwrap(), 1_000_000);
        assert_eq!(parse_count("1K").unwrap(), 1_000);
        assert_eq!(parse_count("1M").unwrap(), 1_000_000);
        assert_eq!(parse_count("1B").unwrap(), 1_000_000_000);
        assert_eq!(parse_count("1T").unwrap(), 1_000_000_000_000);
        assert_eq!(parse_count("1.5T").unwrap(), 1_500_000_000_000);
        assert_eq!(parse_count("1e12").unwrap(), 1_000_000_000_000);
    }
}
