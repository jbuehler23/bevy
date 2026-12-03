//! The diagnostics of a world, read for the inspector and other tools to show.
//!
//! [`DiagnosticRecord::read`] reads a [`Diagnostic`] of the [`DiagnosticsStore`]: its path and
//! suffix, whether it is enabled, its latest, smoothed and average values, the lowest and highest
//! finite values of the history it keeps, and its latest values for a graph.
//! [`diagnostic_records`] reads every diagnostic of a world, sorted by path. Reading changes
//! nothing, and a world without a [`DiagnosticsStore`] has no diagnostics.
//!
//! A diagnostic is disabled by setting [`Diagnostic::is_enabled`], see
//! [`set_diagnostic_enabled`]. A disabled diagnostic takes no new measurements and keeps the ones
//! it has.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::time::Duration;

use bevy_diagnostic::{Diagnostic, DiagnosticPath, DiagnosticsStore};
use bevy_ecs::world::World;

/// A diagnostic of a world, read by [`DiagnosticRecord::read`].
#[derive(Clone, Debug, PartialEq)]
pub struct DiagnosticRecord {
    /// The path of the diagnostic, such as `frame_time` or `system/cpu_usage`.
    pub path: DiagnosticPath,
    /// The text shown after its values, such as `ms`.
    pub suffix: String,
    /// Whether it takes new measurements.
    pub enabled: bool,
    /// The latest value.
    pub value: Option<f64>,
    /// The exponential moving average of its values.
    pub smoothed: Option<f64>,
    /// The mean of the values it keeps.
    pub average: Option<f64>,
    /// The lowest finite value it keeps.
    pub min: Option<f64>,
    /// The highest finite value it keeps.
    pub max: Option<f64>,
    /// The number of measurements it keeps.
    pub history_len: usize,
    /// The number of measurements it keeps at most.
    pub max_history_len: usize,
    /// The time between its oldest and latest kept measurements.
    pub duration: Option<Duration>,
    /// Its latest values, oldest first, at most as many as [`read`](Self::read) was asked for.
    pub samples: Vec<f64>,
}

impl DiagnosticRecord {
    /// Reads `diagnostic`, with at most its latest `samples` values in
    /// [`samples`](Self::samples).
    pub fn read(diagnostic: &Diagnostic, samples: usize) -> Self {
        let mut min: Option<f64> = None;
        let mut max: Option<f64> = None;
        for value in diagnostic
            .values()
            .copied()
            .filter(|value| value.is_finite())
        {
            min = Some(min.map_or(value, |min| min.min(value)));
            max = Some(max.map_or(value, |max| max.max(value)));
        }
        let history_len = diagnostic.history_len();
        Self {
            path: diagnostic.path().clone(),
            suffix: diagnostic.suffix.to_string(),
            enabled: diagnostic.is_enabled,
            value: diagnostic.value(),
            smoothed: diagnostic.smoothed(),
            average: diagnostic.average(),
            min,
            max,
            history_len,
            max_history_len: diagnostic.get_max_history_length(),
            duration: diagnostic.duration(),
            samples: diagnostic
                .values()
                .skip(history_len.saturating_sub(samples))
                .copied()
                .collect(),
        }
    }

    /// Whether it is enabled and has a measurement.
    pub fn measured(&self) -> bool {
        self.enabled && self.value.is_some()
    }

    /// The height of a graph bar for each of the last `count` [`samples`](Self::samples), oldest
    /// first, in percent of the graph's height between [`min`](Self::min), drawn as a short bar,
    /// and [`max`](Self::max). A value that is not finite gets no bar, and every bar is half
    /// height when all values are the same.
    pub fn graph_heights(&self, count: usize) -> Vec<u8> {
        let skip = self.samples.len().saturating_sub(count);
        let (Some(min), Some(max)) = (self.min, self.max) else {
            return alloc::vec![0; self.samples.len() - skip];
        };
        let range = max - min;
        self.samples[skip..]
            .iter()
            .map(|value| match value.is_finite() {
                false => 0,
                true if range <= 0.0 => 50,
                true => {
                    let scaled = ((value - min) / range).clamp(0.0, 1.0);
                    (8.0 + 92.0 * scaled).round() as u8
                }
            })
            .collect()
    }
}

/// Reads every diagnostic of `world`, sorted by path, each with at most its latest `samples`
/// values. Empty when `world` has no [`DiagnosticsStore`].
pub fn diagnostic_records(world: &World, samples: usize) -> Vec<DiagnosticRecord> {
    let Some(store) = world.get_resource::<DiagnosticsStore>() else {
        return Vec::new();
    };
    let mut records: Vec<DiagnosticRecord> = store
        .iter()
        .map(|diagnostic| DiagnosticRecord::read(diagnostic, samples))
        .collect();
    records.sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    records
}

/// Enables or disables the diagnostic at `path` in `world`. Returns `false` when `world` has no
/// such diagnostic.
pub fn set_diagnostic_enabled(world: &mut World, path: &DiagnosticPath, enabled: bool) -> bool {
    if world
        .get_resource::<DiagnosticsStore>()
        .and_then(|store| store.get(path))
        .is_none()
    {
        return false;
    }
    let mut store = world.resource_mut::<DiagnosticsStore>();
    if let Some(diagnostic) = store.get_mut(path) {
        diagnostic.is_enabled = enabled;
    }
    true
}

/// Values from this magnitude up are written with an exponent by [`format_number`].
pub const EXPONENT_ABOVE: f64 = 1e6;

const BANDS: [(f64, usize); 4] = [(1000.0, 0), (100.0, 1), (1.0, 2), (0.01, 3)];

/// Formats `value` in at most six digits, a sign and an exponent. A whole number below [`EXPONENT_ABOVE`] has
/// no decimals. Otherwise the value takes no decimals from 1000, one from 100, two from 1 and
/// three from 0.01, chosen after rounding so 99.996 reads `100.0` and 999.96 reads `1000`. Values
/// from [`EXPONENT_ABOVE`] up and below 0.01 take an exponent with three significant digits, as
/// in `1.23e9` and `4.56e-3`. Zero of either sign reads `0`, NaN reads `-`, and infinities read
/// `inf` and `-inf`.
pub fn format_number(value: f64) -> String {
    if value.is_nan() {
        return "-".to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    if magnitude.is_infinite() {
        return format!("{sign}inf");
    }
    if magnitude == 0.0 {
        return "0".to_string();
    }
    let rounded = |decimals: usize| -> (String, f64) {
        let text = format!("{magnitude:.decimals$}");
        let back = text.parse().unwrap_or(magnitude);
        (text, back)
    };
    if rounded(0).1 >= EXPONENT_ABOVE {
        return format!("{sign}{magnitude:.2e}");
    }
    if magnitude.fract() == 0.0 {
        return format!("{sign}{}", rounded(0).0);
    }
    for (lower, decimals) in BANDS {
        let (text, back) = rounded(decimals);
        if back >= lower {
            return format!("{sign}{text}");
        }
    }
    format!("{sign}{magnitude:.2e}")
}

/// Formats `value` with [`format_number`] followed by `suffix`, after a space unless the suffix
/// starts with one or with `%`. A missing or NaN value reads `-` without the suffix.
pub fn format_measurement(value: Option<f64>, suffix: &str) -> String {
    let Some(value) = value.filter(|value| !value.is_nan()) else {
        return "-".to_string();
    };
    let number = format_number(value);
    match suffix.chars().next() {
        None => number,
        Some(first) if first == '%' || first.is_whitespace() => format!("{number}{suffix}"),
        Some(_) => format!("{number} {suffix}"),
    }
}
