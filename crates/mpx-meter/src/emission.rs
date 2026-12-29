//! Unwanted emissions near the station, relative to the level of its carrier without modulation.

use mpx_dsp::spectrum::PowerSpectrum;
use serde::{Deserialize, Serialize};

const SAMPLE_RATE: f64 = 2.4e6;
/// The window of the spectrum then has a -3 dB bandwidth of 950 Hz.
const FFT_LEN: usize = 4800;
const BIN: f64 = SAMPLE_RATE / FFT_LEN as f64;
/// Noise bandwidth of the window in bins.
const NOISE_BANDWIDTH: f64 = 2.0044;
/// The station uses this range on each side of its carrier.
const CHANNEL: f64 = 120e3;
/// Highest frequency offset of the measurement.
const SPAN: f64 = 600e3;
/// Distance between two points of the curve. Each point shows the highest level around it.
const STEP: f64 = 2e3;
/// The filters of the receiver decrease the level near the ends of its range.
const USABLE: f64 = 1.05e6;

/// Limits of ANATEL Ato 8.104/2022, Anexo I, 1.1.6: the lowest and the highest offset, and the level
/// in dB.
pub const EMISSION_LIMITS: [(f64, f64, f64); 2] = [(120e3, 240e3, -25.0), (240e3, 600e3, -35.0)];

/// Limit in dB for a frequency offset, or `None` in the channel of the station.
fn limit(offset: f64) -> Option<f64> {
    let offset = offset.abs();
    let mut limits = EMISSION_LIMITS.iter().rev();
    limits
        .find(|&&(low, high, _)| (low..=high).contains(&offset))
        .map(|&(_, _, level)| level)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EmissionReport {
    /// Smallest distance to the limit in dB. A negative value is above the limit.
    pub margin: f64,
    /// Frequency offset of the smallest distance in Hz.
    pub margin_offset: f64,
    /// Frequency offset of the first point, and the distance between the points, in Hz.
    pub start: f64,
    pub step: f64,
    /// Highest mean level of one second in dB. `None` where the receiver cannot measure.
    pub levels: Vec<Option<f32>>,
}

impl EmissionReport {
    /// Lowest and highest frequency offset that the receiver measured, in Hz.
    pub fn range(&self) -> Option<(f64, f64)> {
        let offset = |n: usize| self.start + n as f64 * self.step;
        let first = self.levels.iter().position(Option::is_some)?;
        let last = self.levels.iter().rposition(Option::is_some)?;
        Some((offset(first), offset(last)))
    }

    /// True if there are results on both sides to the end of the limits.
    pub fn is_complete(&self) -> bool {
        self.range() == Some((-SPAN, SPAN))
    }
}

/// Measures the mean spectrum of each second, and keeps the highest level at each frequency.
pub struct EmissionMeter {
    spectrum: PowerSpectrum,
    /// Frequency of the station relative to the center of the receiver.
    station: f64,
    highest: Vec<f64>,
}

impl EmissionMeter {
    pub fn new(station: f64) -> Self {
        Self {
            spectrum: PowerSpectrum::new(FFT_LEN),
            station,
            highest: vec![0.0; FFT_LEN],
        }
    }

    /// Adds interleaved 8-bit receiver samples at 2.4 MS/s.
    pub fn add(&mut self, bytes: &[u8]) {
        let (samples, _) = bytes.as_chunks::<2>();
        for &[i, q] in samples {
            self.spectrum
                .push(f32::from(i) - 127.5, f32::from(q) - 127.5);
        }
    }

    /// Ends the measurement of one second.
    pub fn end_second(&mut self) {
        let Some((power, _)) = self.spectrum.take_tone_power() else {
            return;
        };
        let channel = (CHANNEL / BIN) as i64;
        let carrier = (-channel..=channel)
            .map(|n| power[self.index(n)])
            .sum::<f64>()
            / NOISE_BANDWIDTH;
        if carrier > 0.0 {
            for (highest, power) in self.highest.iter_mut().zip(power) {
                *highest = highest.max(power / carrier);
            }
        }
    }

    /// Position in the spectrum. `bin` is relative to the station.
    fn index(&self, bin: i64) -> usize {
        (bin + (self.station / BIN).round() as i64).rem_euclid(FFT_LEN as i64) as usize
    }

    /// Level at a bin relative to the station, if the receiver can measure there.
    fn level(&self, bin: i64) -> Option<f64> {
        let frequency = bin as f64 * BIN + self.station;
        // The receiver itself makes a carrier in its center.
        let is_center = frequency.abs() <= PowerSpectrum::LOBE as f64 * BIN;
        (frequency.abs() <= USABLE && !is_center).then(|| self.highest[self.index(bin)])
    }

    /// `None` before the end of the first second.
    pub fn report(&self) -> Option<EmissionReport> {
        if self.highest.iter().all(|&level| level == 0.0) {
            return None;
        }
        let bins = (STEP / BIN) as i64;
        let points = (SPAN / STEP) as i64;
        let mut report = EmissionReport {
            margin: f64::INFINITY,
            start: -SPAN,
            step: STEP,
            ..Default::default()
        };
        for point in -points..=points {
            let around = (point * bins - bins / 2)..(point * bins + bins / 2);
            let highest = around.filter_map(|bin| self.level(bin)).reduce(f64::max);
            let level = highest.map(|level| 10.0 * level.max(1e-15).log10());
            report.levels.push(level.map(|level| level as f32));
            let offset = point as f64 * STEP;
            if let (Some(level), Some(limit)) = (level, limit(offset))
                && limit - level < report.margin
            {
                report.margin = limit - level;
                report.margin_offset = offset;
            }
        }
        Some(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn limits_of_the_ato() {
        assert_eq!(limit(119e3), None);
        assert_eq!(limit(-120e3), Some(-25.0));
        assert_eq!(limit(300e3), Some(-35.0));
        assert_eq!(limit(601e3), None);
    }

    /// A carrier and a second one with a known level.
    fn measure(station: f64, offset: f64, level: f64) -> EmissionReport {
        let mut meter = EmissionMeter::new(station);
        let amplitude = 10f64.powf(level / 20.0);
        let bytes: Vec<u8> = (0..480_000)
            .flat_map(|n| {
                let time = f64::from(n) / SAMPLE_RATE;
                let (s1, c1) = (TAU * station * time).sin_cos();
                let (s2, c2) = (TAU * (station + offset) * time).sin_cos();
                [c1 + amplitude * c2, s1 + amplitude * s2].map(|x| (90.0 * x + 127.5).round() as u8)
            })
            .collect();
        meter.add(&bytes);
        meter.end_second();
        meter.report().unwrap()
    }

    #[test]
    fn level_of_an_emission() {
        // With 300 kHz, all periods have the same 8 rounding errors of the converter.
        for (station, offset, level, margin) in [
            (301.5e3, 200e3, -20.0, -5.0),
            (301.5e3, -400e3, -38.0, 3.0),
            (-301.5e3, -500e3, -30.0, -5.0),
        ] {
            let report = measure(station, offset, level);
            assert!((report.margin - margin).abs() < 0.2, "{}", report.margin);
            assert_eq!(report.margin_offset, offset);
            assert!(report.is_complete());
        }
    }

    /// With a station far from the center, the receiver range ends before the limits.
    #[test]
    fn a_part_without_results_is_reported() {
        assert!(measure(449.5e3, 200e3, -20.0).is_complete());
        let report = measure(601.5e3, -400e3, -38.0);
        assert!(!report.is_complete());
        // The center of the receiver is 601.5 kHz below the station, thus it has no result.
        assert_eq!(report.range(), Some((-598e3, 448e3)));
        assert!((report.margin - 3.0).abs() < 0.2);
    }

    #[test]
    fn the_end_of_the_receiver_range_is_not_measured() {
        let report = measure(700e3, 200e3, -20.0);
        assert_eq!(report.levels.last(), Some(&None));
        assert!(report.levels[0].is_some());
        assert_eq!(report.margin_offset, 200e3);
    }
}
