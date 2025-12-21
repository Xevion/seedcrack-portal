//! Parsing utilities for human-readable numbers and seeds

/// Parse human-readable count formats
/// Accepts: 1T, 1B, 1M, 1K, 1_000_000, 1e12, plain numbers
/// Examples: "1T" -> 1_000_000_000_000, "100M" -> 100_000_000
pub fn parse_count(s: &str) -> Result<u64, String> {
    let s = s.trim().replace('_', "");
    
    // Check for suffix
    if let Some(stripped) = s.strip_suffix('T').or_else(|| s.strip_suffix('t')) {
        let base: f64 = stripped.parse().map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000_000_000_000.0) as u64);
    }
    
    if let Some(stripped) = s.strip_suffix('B').or_else(|| s.strip_suffix('b')) {
        let base: f64 = stripped.parse().map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000_000_000.0) as u64);
    }
    
    if let Some(stripped) = s.strip_suffix('M').or_else(|| s.strip_suffix('m')) {
        let base: f64 = stripped.parse().map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000_000.0) as u64);
    }
    
    if let Some(stripped) = s.strip_suffix('K').or_else(|| s.strip_suffix('k')) {
        let base: f64 = stripped.parse().map_err(|e| format!("Invalid number: {}", e))?;
        return Ok((base * 1_000.0) as u64);
    }
    
    // Try scientific notation
    if s.contains('e') || s.contains('E') {
        let value: f64 = s.parse().map_err(|e| format!("Invalid number: {}", e))?;
        return Ok(value as u64);
    }
    
    // Plain integer
    s.parse::<u64>().map_err(|e| format!("Invalid number: {}", e))
}

/// Parse seed in multiple formats: decimal, hex (0x...), binary (0b...)
pub fn parse_seed(s: &str) -> Result<i64, String> {
    let s = s.trim().replace('_', "");
    
    // Hex format
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16)
            .map_err(|e| format!("Invalid hex seed: {}", e));
    }
    
    // Binary format
    if let Some(bin) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        return i64::from_str_radix(bin, 2)
            .map_err(|e| format!("Invalid binary seed: {}", e));
    }
    
    // Decimal (default)
    s.parse::<i64>().map_err(|e| format!("Invalid seed: {}", e))
}

/// Format large numbers with underscores for readability
pub fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    let mut count = 0;
    
    for c in s.chars().rev() {
        if count > 0 && count % 3 == 0 {
            result.push('_');
        }
        result.push(c);
        count += 1;
    }
    
    result.chars().rev().collect()
}

/// Format count in human-readable form (e.g., "1.5T", "250M")
pub fn format_count_human(n: u64) -> String {
    if n >= 1_000_000_000_000 {
        format!("{:.1}T", n as f64 / 1_000_000_000_000.0)
    } else if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Parse duration string (e.g., "5s", "10m", "2h")
pub fn parse_duration_secs(s: &str) -> Result<u64, String> {
    let s = s.trim();
    
    if let Some(secs) = s.strip_suffix('s').or_else(|| s.strip_suffix('S')) {
        return secs.parse::<u64>().map_err(|e| format!("Invalid duration: {}", e));
    }
    
    if let Some(mins) = s.strip_suffix('m').or_else(|| s.strip_suffix('M')) {
        let m: u64 = mins.parse().map_err(|e| format!("Invalid duration: {}", e))?;
        return Ok(m * 60);
    }
    
    if let Some(hours) = s.strip_suffix('h').or_else(|| s.strip_suffix('H')) {
        let h: u64 = hours.parse().map_err(|e| format!("Invalid duration: {}", e))?;
        return Ok(h * 3600);
    }
    
    // Default to seconds
    s.parse::<u64>().map_err(|e| format!("Invalid duration: {}", e))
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

    #[test]
    fn test_parse_seed() {
        assert_eq!(parse_seed("12345").unwrap(), 12345);
        assert_eq!(parse_seed("-12345").unwrap(), -12345);
        assert_eq!(parse_seed("0x1234").unwrap(), 0x1234);
        assert_eq!(parse_seed("0xABCD").unwrap(), 0xABCD);
        assert_eq!(parse_seed("0b1010").unwrap(), 0b1010);
    }

    #[test]
    fn test_format_number() {
        assert_eq!(format_number(1_000), "1_000");
        assert_eq!(format_number(1_000_000), "1_000_000");
        assert_eq!(format_number(1_234_567_890), "1_234_567_890");
    }

    #[test]
    fn test_format_count_human() {
        assert_eq!(format_count_human(500), "500");
        assert_eq!(format_count_human(1_500), "1.5K");
        assert_eq!(format_count_human(1_500_000), "1.5M");
        assert_eq!(format_count_human(1_500_000_000), "1.5B");
        assert_eq!(format_count_human(1_500_000_000_000), "1.5T");
    }

    #[test]
    fn test_parse_duration() {
        assert_eq!(parse_duration_secs("5s").unwrap(), 5);
        assert_eq!(parse_duration_secs("10m").unwrap(), 600);
        assert_eq!(parse_duration_secs("2h").unwrap(), 7200);
        assert_eq!(parse_duration_secs("30").unwrap(), 30);
    }
}
