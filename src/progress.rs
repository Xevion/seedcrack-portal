//! Enhanced progress display with adaptive coloring and stable formatting

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use colored::Colorize;
use indicatif::{ProgressBar, ProgressStyle};



/// Exponential moving average for smooth rate calculation
pub struct ExponentialMovingAverage {
    alpha: f64,
    value: Option<f64>,
}

impl ExponentialMovingAverage {
    pub fn new(alpha: f64) -> Self {
        Self { alpha, value: None }
    }

    pub fn update(&mut self, new_value: f64) -> f64 {
        self.value = Some(match self.value {
            Some(prev) => prev * (1.0 - self.alpha) + new_value * self.alpha,
            None => new_value,
        });
        self.value.unwrap()
    }

    pub fn get(&self) -> Option<f64> {
        self.value
    }
}

/// Unified progress tracker for search operations
pub struct ProgressTracker {
    pub bar: ProgressBar,
    pub display: ProgressDisplay,
    pub rate_ema: ExponentialMovingAverage,
    pub last_update: Instant,
    pub last_checkpoint: Instant,
    pub checkpoint_interval: Duration,
    pub total_found: Arc<AtomicU64>,
    pub shutdown_flag: Arc<AtomicBool>,
}

impl ProgressTracker {
    pub fn new(
        backend_name: String,
        total: u64,
        checkpoint_interval_secs: u64,
        shutdown_flag: Arc<AtomicBool>,
    ) -> Self {
        let bar = ProgressBar::new(total);
        bar.set_style(
            ProgressStyle::default_bar()
                .template("{msg}\n{bar:40.cyan/blue} {pos}/{len} {percent}%")
                .expect("Invalid progress bar template")
                .progress_chars("=>-"),
        );

        Self {
            bar,
            display: ProgressDisplay::new(backend_name, total),
            rate_ema: ExponentialMovingAverage::new(0.1),
            last_update: Instant::now(),
            last_checkpoint: Instant::now(),
            checkpoint_interval: Duration::from_secs(checkpoint_interval_secs),
            total_found: Arc::new(AtomicU64::new(0)),
            shutdown_flag,
        }
    }

    /// Update progress with new counts
    pub fn update(&mut self, processed: u64, found: u64) {
        self.total_found.store(found, Ordering::Relaxed);
        self.bar.set_position(processed);

        let elapsed = self.last_update.elapsed();
        if elapsed.as_millis() < 100 {
            return;
        }

        let rate = processed as f64 / self.last_update.elapsed().as_secs_f64();
        let smoothed_rate = self.rate_ema.update(rate);

        let remaining = self.bar.length().unwrap_or(0).saturating_sub(processed);
        let eta_secs = if smoothed_rate > 0.0 {
            (remaining as f64 / smoothed_rate) as u64
        } else {
            0
        };

        // Update display metrics - actual formatting handled by ProgressDisplay
        let _ = (processed, found, smoothed_rate, eta_secs);
        // For now, just use a simple message
        self.bar.set_message(format!("Processing... {} found", found));
    }

    /// Check if it's time for a checkpoint
    pub fn should_checkpoint(&self) -> bool {
        self.last_checkpoint.elapsed() >= self.checkpoint_interval
    }

    /// Mark checkpoint as completed
    pub fn mark_checkpoint(&mut self) {
        self.last_checkpoint = Instant::now();
    }

    /// Check if shutdown was requested
    pub fn should_shutdown(&self) -> bool {
        self.shutdown_flag.load(Ordering::Relaxed)
    }

    /// Finish the progress bar
    pub fn finish(&self) {
        self.bar.finish();
    }

    /// Get total items found
    pub fn total_found(&self) -> u64 {
        self.total_found.load(Ordering::Relaxed)
    }
}

/// Format a number with appropriate unit suffix (K/M/B/T) with 2 decimal precision
pub fn format_scaled(n: u64) -> String {
    if n >= 1_000_000_000_000 {
        format!("{:.2}T", n as f64 / 1_000_000_000_000.0)
    } else if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.2}K", n as f64 / 1_000.0)
    } else {
        format!("{}", n)
    }
}

/// Format a rate (seeds/sec) with appropriate unit and /s suffix
pub fn format_rate(rate: f64) -> String {
    if rate >= 1_000_000_000.0 {
        format!("{:.2}B/s", rate / 1_000_000_000.0)
    } else if rate >= 1_000_000.0 {
        format!("{:.2}M/s", rate / 1_000_000.0)
    } else if rate >= 1_000.0 {
        format!("{:.2}K/s", rate / 1_000.0)
    } else {
        format!("{:.2}/s", rate)
    }
}

/// Format duration in human-readable form
pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs < 86400 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}d {}h", secs / 86400, (secs % 86400) / 3600)
    }
}

/// Exponential moving average for tracking rate baseline
pub struct RateTracker {
    baseline: Option<f64>,
    alpha: f64, // Smoothing factor (lower = more smoothing)
}

impl RateTracker {
    /// Create new rate tracker
    /// alpha controls smoothing: 0.05 means ~20 samples for 63% weight (30s at 1 update/1.5s)
    pub fn new() -> Self {
        Self {
            baseline: None,
            alpha: 0.05,
        }
    }

    /// Update with new rate sample and return performance category
    pub fn update(&mut self, current_rate: f64) -> RatePerformance {
        let baseline = match self.baseline {
            Some(b) => {
                // Update exponential moving average
                let new_baseline = b * (1.0 - self.alpha) + current_rate * self.alpha;
                self.baseline = Some(new_baseline);
                new_baseline
            }
            None => {
                // First sample: set as baseline
                self.baseline = Some(current_rate);
                current_rate
            }
        };

        // Categorize performance relative to baseline
        let deviation = (current_rate - baseline) / baseline;
        
        if deviation > 0.05 {
            RatePerformance::Accelerating
        } else if deviation < -0.20 {
            RatePerformance::Slow
        } else if deviation < -0.05 {
            RatePerformance::Degraded
        } else {
            RatePerformance::Stable
        }
    }

}

/// Performance category for adaptive coloring
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RatePerformance {
    Accelerating, // >5% above baseline (green)
    Stable,       // Within ±5% of baseline (blue/cyan)
    Degraded,     // 5-20% below baseline (yellow)
    Slow,         // >20% below baseline (red)
}

impl RatePerformance {
    /// Apply color to rate string based on performance
    pub fn colorize(&self, s: String) -> colored::ColoredString {
        match self {
            Self::Accelerating => s.bright_green(),
            Self::Stable => s.bright_cyan(),
            Self::Degraded => s.yellow(),
            Self::Slow => s.bright_red(),
        }
    }
}

/// Progress display state and rendering
pub struct ProgressDisplay {
    start_time: Instant,
    last_checkpoint_time: Option<Instant>,
    rate_tracker: RateTracker,
    backend_name: String,
    total_seeds: u64,
}

impl ProgressDisplay {
    /// Create new progress display
    pub fn new(backend_name: String, total_seeds: u64) -> Self {
        Self {
            start_time: Instant::now(),
            last_checkpoint_time: None,
            rate_tracker: RateTracker::new(),
            backend_name,
            total_seeds,
        }
    }

    /// Update checkpoint timestamp
    pub fn mark_checkpoint(&mut self) {
        self.last_checkpoint_time = Some(Instant::now());
    }

    /// Render progress line (line 1 above the bar)
    pub fn render_header(
        &mut self,
        seeds_checked: u64,
        current_rate: f64,
        seeds_found: u64,
    ) -> String {
        let percent = (seeds_checked as f64 / self.total_seeds as f64) * 100.0;
        let elapsed = self.start_time.elapsed().as_secs();
        
        // Calculate ETA
        let eta_secs = if current_rate > 0.0 {
            let remaining = self.total_seeds.saturating_sub(seeds_checked);
            (remaining as f64 / current_rate) as u64
        } else {
            0
        };

        // Update rate tracker and get performance
        let perf = self.rate_tracker.update(current_rate);
        let rate_str = perf.colorize(format_rate(current_rate));

        // Format with fixed-width fields for stability
        format!(
            "{} | {} / {} ({:.2}%) | {} | Found: {} | ⏱  {} → {}",
            self.backend_name.bright_blue().bold(),
            format_scaled(seeds_checked).bright_white().bold(),
            format_scaled(self.total_seeds).white(),
            percent,
            rate_str,
            seeds_found.to_string().bright_magenta().bold(),
            format_duration(elapsed).cyan(),
            format_duration(eta_secs).cyan()
        )
    }

    /// Render checkpoint status line (line 3 below the bar)
    pub fn render_checkpoint(&self, checkpoint_interval: u64) -> String {
        let checkpoint_msg = if let Some(last_cp) = self.last_checkpoint_time {
            let secs_ago = last_cp.elapsed().as_secs();
            format!("Last checkpoint: {}s ago", secs_ago)
        } else {
            "No checkpoint yet".to_string()
        };

        format!(
            "{} (auto-save every {}s)",
            checkpoint_msg.dimmed(),
            checkpoint_interval
        )
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_scaled() {
        assert_eq!(format_scaled(500), "500");
        assert_eq!(format_scaled(1_500), "1.50K");
        assert_eq!(format_scaled(1_234_567), "1.23M");
        assert_eq!(format_scaled(1_234_567_890), "1.23B");
        assert_eq!(format_scaled(1_234_567_890_123), "1.23T");
    }

    #[test]
    fn test_format_rate() {
        assert_eq!(format_rate(500.0), "500.00/s");
        assert_eq!(format_rate(1_500.0), "1.50K/s");
        assert_eq!(format_rate(1_234_567.0), "1.23M/s");
        assert_eq!(format_rate(1_234_567_890.0), "1.23B/s");
    }

    #[test]
    fn test_format_duration() {
        assert_eq!(format_duration(30), "30s");
        assert_eq!(format_duration(90), "1m 30s");
        assert_eq!(format_duration(3661), "1h 1m");
        assert_eq!(format_duration(90000), "1d 1h");
    }

    #[test]
    fn test_rate_tracker() {
        let mut tracker = RateTracker::new();
        
        // First sample sets baseline
        let perf = tracker.update(1000.0);
        assert_eq!(perf, RatePerformance::Stable);
        
        // Accelerating
        let perf = tracker.update(1100.0);
        assert_eq!(perf, RatePerformance::Accelerating);
        
        // Degraded
        let perf = tracker.update(900.0);
        assert_eq!(perf, RatePerformance::Degraded);
        
        // Slow
        let perf = tracker.update(700.0);
        assert_eq!(perf, RatePerformance::Slow);
    }
}
