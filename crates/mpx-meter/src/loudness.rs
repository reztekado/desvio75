//! Loudness of ITU-R BS.1770-4 and EBU R 128.
//!
//! 0 dBFS is a deviation of 75 kHz, after the de-emphasis.

use crate::window::Window;
use crate::{BLOCKS_PER_SECOND, FULL_DEVIATION};
use serde::Serialize;
use std::f64::consts::PI;

const MOMENTARY_BLOCKS: usize = BLOCKS_PER_SECOND * 4 / 10;
const SHORT_TERM_BLOCKS: usize = BLOCKS_PER_SECOND * 3;
/// The windows for the integrated loudness start each 100 ms.
const GATE_STEP: u64 = (BLOCKS_PER_SECOND / 10) as u64;
const ABSOLUTE_GATE: f64 = -70.0;
const RELATIVE_GATE: f64 = -10.0;
const BIN: f64 = 0.1;
/// Bins from the absolute gate to +10 LUFS.
const BINS: usize = 800;

/// Values in LUFS. `None` if there is no sufficient signal.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct LoudnessReport {
    /// Mean value of 400 ms.
    pub momentary: Option<f64>,
    /// Mean value of 3 s.
    pub short_term: Option<f64>,
    /// Mean value since the last reset, without quiet parts.
    pub integrated: Option<f64>,
}

/// Filter of the second order.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.state[0];
        self.state[0] = self.b[1] * x - self.a[0] * y + self.state[1];
        self.state[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// First filter of the standard, which increases high frequencies. The standard gives the
    /// coefficients only for 48 kHz. These parameters make the same filter for all rates.
    fn shelf(rate: f64) -> Self {
        let (frequency, gain, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
        let k = (PI * frequency / rate).tan();
        let high = 10f64.powf(gain / 20.0);
        let band = high.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [
                (high + band * k / q + k * k) / a0,
                2.0 * (k * k - high) / a0,
                (high - band * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            state: [0.0; 2],
        }
    }

    /// Second filter of the standard, which decreases low frequencies.
    fn high_pass(rate: f64) -> Self {
        let (frequency, q) = (38.13547087602444, 0.5003270373238773);
        let k = (PI * frequency / rate).tan();
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            state: [0.0; 2],
        }
    }
}

#[derive(Clone, Debug)]
pub struct LoudnessMeter {
    /// Two filters for each channel.
    filters: [[Biquad; 2]; 2],
    /// Sum of the mean squares of both channels in each block.
    blocks: Window<f64>,
    count: u64,
    /// Number and power sum of the 400 ms windows, by their loudness.
    histogram: Vec<(u64, f64)>,
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.log10()
}

impl LoudnessMeter {
    pub fn new(sample_rate: f64) -> Self {
        let filters = [Biquad::shelf(sample_rate), Biquad::high_pass(sample_rate)];
        Self {
            filters: [filters; 2],
            blocks: Window::new(SHORT_TERM_BLOCKS),
            count: 0,
            histogram: vec![(0, 0.0); BINS],
        }
    }

    /// Starts the integrated loudness again.
    pub fn reset(&mut self) {
        self.histogram.fill((0, 0.0));
    }

    /// Processes a block of 50 ms. The samples are deviations in Hz.
    pub fn process(&mut self, audio: [&[f32]; 2]) {
        let mut power = 0.0;
        for (filters, samples) in self.filters.iter_mut().zip(audio) {
            let sum: f64 = samples
                .iter()
                .map(|&x| f64::from(x) / FULL_DEVIATION)
                .map(|x| filters.iter_mut().fold(x, |x, filter| filter.next(x)))
                .map(|x| x * x)
                .sum();
            power += sum / samples.len().max(1) as f64;
        }
        self.blocks.push(power);
        self.count += 1;
        if self.blocks.len() < MOMENTARY_BLOCKS || !self.count.is_multiple_of(GATE_STEP) {
            return;
        }
        let power = self.mean_power(MOMENTARY_BLOCKS);
        let position = (lufs(power) - ABSOLUTE_GATE) / BIN;
        if position >= 0.0 {
            let bin = &mut self.histogram[(position as usize).min(BINS - 1)];
            *bin = (bin.0 + 1, bin.1 + power);
        }
    }

    fn mean_power(&self, blocks: usize) -> f64 {
        self.blocks.iter().rev().take(blocks).sum::<f64>() / blocks as f64
    }

    pub fn report(&self) -> LoudnessReport {
        let mean = |blocks: usize| {
            let power = self.mean_power(blocks);
            (self.blocks.len() >= blocks && power > 0.0)
                .then(|| lufs(power))
                .filter(|&value| value > ABSOLUTE_GATE)
        };
        LoudnessReport {
            momentary: mean(MOMENTARY_BLOCKS),
            short_term: mean(SHORT_TERM_BLOCKS),
            integrated: self.integrated(),
        }
    }

    fn integrated(&self) -> Option<f64> {
        let loudness = |bins: &[(u64, f64)]| {
            let (count, sum) = bins
                .iter()
                .fold((0, 0.0), |total, bin| (total.0 + bin.0, total.1 + bin.1));
            (count > 0).then(|| lufs(sum / count as f64))
        };
        let gate = loudness(&self.histogram)? + RELATIVE_GATE;
        let first = ((gate - ABSOLUTE_GATE) / BIN).max(0.0) as usize;
        loudness(&self.histogram[first.min(BINS - 1)..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 75e3;

    /// Sine waves at -23 dBFS in both channels give -23 LUFS (EBU Tech 3341, case 1).
    fn play(meter: &mut LoudnessMeter, seconds: f64, dbfs: f64, frequency: f64) {
        let amplitude = FULL_DEVIATION * 10f64.powf(dbfs / 20.0);
        let len = (RATE / BLOCKS_PER_SECOND as f64) as usize;
        for block in 0..(seconds * BLOCKS_PER_SECOND as f64) as usize {
            let samples: Vec<f32> = (0..len)
                .map(|n| 2.0 * PI * frequency * (block * len + n) as f64 / RATE)
                .map(|angle| (amplitude * angle.sin()) as f32)
                .collect();
            meter.process([&samples, &samples]);
        }
    }

    #[track_caller]
    fn near(value: Option<f64>, expected: f64) {
        let value = value.unwrap();
        assert!((value - expected).abs() < 0.1, "{value} is not {expected}");
    }

    #[test]
    fn reference_tone_is_correct() {
        let mut meter = LoudnessMeter::new(RATE);
        play(&mut meter, 20.0, -23.0, 1000.0);
        let report = meter.report();
        near(report.momentary, -23.0);
        near(report.short_term, -23.0);
        near(report.integrated, -23.0);
    }

    /// EBU Tech 3341, cases 3 and 4: quiet parts have no effect.
    #[test]
    fn quiet_parts_are_ignored() {
        let mut meter = LoudnessMeter::new(RATE);
        for (seconds, dbfs) in [(10.0, -72.0), (10.0, -36.0), (60.0, -23.0), (10.0, -36.0)] {
            play(&mut meter, seconds, dbfs, 1000.0);
        }
        near(meter.report().integrated, -23.0);
        meter.reset();
        assert!(meter.report().integrated.is_none());
    }

    #[test]
    fn silence_has_no_loudness() {
        let mut meter = LoudnessMeter::new(RATE);
        for _ in 0..100 {
            meter.process([&[0.0; 3750]; 2]);
        }
        let report = meter.report();
        assert!(report.momentary.is_none() && report.integrated.is_none());
    }
}
