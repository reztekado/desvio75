//! Spectrum mask of ITU-R SM.1268-5, Annex 1.
//!
//! The standard describes a swept spectrum analyzer: 10 kHz resolution bandwidth, 340 kHz span,
//! 1 ms for each kilohertz, and the highest value of many sweeps.

use mpx_dsp::frontend::WIDE_RATE;
use mpx_dsp::spectrum::ShortSpectrum;
use serde::{Deserialize, Serialize};

/// Points of the mask: distance from the carrier in Hz, and level in dB.
pub const MASK: [(f64, f64); 4] = [
    (74e3, 0.0),
    (107.5e3, -15.0),
    (124e3, -30.0),
    (152.5e3, -40.0),
];
/// The standard needs measurements of 5 minutes.
pub const MASK_SECONDS: f64 = 300.0;

const RESOLUTION: f64 = 10e3;
const SPAN: f64 = 340e3;
/// Distance between two points of the result.
const STEP: f64 = 1e3;
const POINTS: usize = (SPAN / STEP) as usize + 1;
/// Samples for one point of the sweep: 1 ms.
const DWELL: usize = (WIDE_RATE / 1000.0) as usize;
const FFT_LEN: usize = 1200;
/// Results of the FFT for one point.
const BINS_PER_STEP: usize = (STEP / (WIDE_RATE / FFT_LEN as f64)) as usize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaskDetector {
    /// Looks at one frequency at a time, as the analyzer in the standard.
    #[default]
    Swept,
    /// Looks at all frequencies at all times. This is stricter than the standard.
    Realtime,
}

/// Level of the mask in dB. `None` outside the range that the standard specifies.
pub fn mask_level(offset: f64) -> Option<f64> {
    let offset = offset.abs();
    if offset <= MASK[0].0 {
        return Some(0.0);
    }
    MASK.windows(2)
        .find(|w| offset <= w[1].0)
        .map(|w| w[0].1 + (w[1].1 - w[0].1) * (offset - w[0].0) / (w[1].0 - w[0].0))
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct MaskReport {
    pub detector: MaskDetector,
    /// Measurement time in seconds.
    pub seconds: f64,
    /// Smallest distance to the mask in dB. A negative value is above the mask.
    pub margin: Option<f64>,
    /// Frequency offset of the smallest distance in Hz.
    pub margin_offset: f64,
    /// Highest levels in dB relative to the maximum, from -170 kHz to +170 kHz.
    #[serde(skip)]
    pub hold: Vec<f32>,
    /// Mean levels in dB relative to the maximum of `hold`.
    #[serde(skip)]
    pub average: Vec<f32>,
}

impl MaskReport {
    /// Frequency offset of the first point, and the distance between the points, in Hz.
    pub const AXIS: (f64, f64) = (-SPAN / 2.0, STEP);
}

pub struct MaskMeter {
    detector: MaskDetector,
    spectrum: ShortSpectrum,
    hold: Vec<f32>,
    sum: Vec<f64>,
    count: Vec<u32>,
    /// Number of processed windows, which gives the position of the sweep.
    windows: u64,
    samples: u64,
}

impl MaskMeter {
    pub fn new(detector: MaskDetector) -> Self {
        Self {
            detector,
            spectrum: ShortSpectrum::new(RESOLUTION, WIDE_RATE, FFT_LEN),
            hold: vec![0.0; POINTS],
            sum: vec![0.0; POINTS],
            count: vec![0; POINTS],
            windows: 0,
            samples: 0,
        }
    }

    /// Starts the measurement again.
    pub fn reset(&mut self) {
        *self = Self::new(self.detector);
    }

    /// Processes samples at [`WIDE_RATE`] with the carrier at 0 Hz.
    pub fn process(&mut self, iq: [&[f32]; 2]) {
        self.samples += iq[0].len() as u64;
        // Result of the FFT for the first point.
        let first = FFT_LEN - (SPAN / 2.0 / STEP) as usize * BINS_PER_STEP;
        let bin_of = |point: usize| (first + point * BINS_PER_STEP) % FFT_LEN;
        let (hold, sum, count) = (&mut self.hold, &mut self.sum, &mut self.count);
        let mut update = |point: usize, power: f32| {
            hold[point] = hold[point].max(power);
            sum[point] += f64::from(power);
            count[point] += 1;
        };
        let windows_per_point = (DWELL / self.spectrum.hop()) as u64;
        let windows = &mut self.windows;
        match self.detector {
            MaskDetector::Swept => {
                self.spectrum.process(iq, |spectrum| {
                    let point = (*windows / windows_per_point) as usize % POINTS;
                    update(point, spectrum.power_at(bin_of(point)));
                    *windows += 1;
                });
            }
            MaskDetector::Realtime => {
                self.spectrum.process(iq, |spectrum| {
                    let power = spectrum.power();
                    for point in 0..POINTS {
                        update(point, power[bin_of(point)]);
                    }
                });
            }
        }
    }

    pub fn report(&self) -> MaskReport {
        let max = self.hold.iter().copied().fold(0.0, f32::max);
        let mut report = MaskReport {
            detector: self.detector,
            seconds: self.samples as f64 / WIDE_RATE,
            ..Default::default()
        };
        // The first sweep must be complete.
        if max <= 0.0 || self.count.contains(&0) {
            return report;
        }
        let db = |power: f32| 10.0 * (power / max).max(1e-12).log10();
        report.hold = self.hold.iter().map(|&p| db(p)).collect();
        report.average = self
            .sum
            .iter()
            .zip(&self.count)
            .map(|(sum, &count)| db((sum / f64::from(count)) as f32))
            .collect();
        for (n, &level) in report.hold.iter().enumerate() {
            let offset = MaskReport::AXIS.0 + n as f64 * STEP;
            // In the range with a limit of 0 dB, the maximum itself is at the limit.
            let Some(limit) = mask_level(offset).filter(|&limit| limit < 0.0) else {
                continue;
            };
            let margin = limit - f64::from(level);
            if report.margin.is_none_or(|smallest| margin < smallest) {
                report.margin = Some(margin);
                report.margin_offset = offset;
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_has_straight_lines() {
        assert_eq!(mask_level(0.0), Some(0.0));
        assert_eq!(mask_level(-107.5e3), Some(-15.0));
        assert_eq!(mask_level(90.75e3), Some(-7.5));
        assert_eq!(mask_level(152.5e3), Some(-40.0));
        assert_eq!(mask_level(160e3), None);
    }
}
