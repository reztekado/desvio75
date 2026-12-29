//! Loudness of EBU R 128 and ITU-R BS.1770, and the PSR of AES Convention e-Brief 373.
//!
//! 0 dBFS is a deviation of 75 kHz, after the de-emphasis.

use crate::window::Window;
use crate::{BLOCKS_PER_SECOND, FULL_DEVIATION};
use mpx_dsp::Kernels;
use serde::Serialize;
use std::f64::consts::PI;

const MOMENTARY_BLOCKS: usize = BLOCKS_PER_SECOND * 4 / 10;
const SHORT_TERM_BLOCKS: usize = BLOCKS_PER_SECOND * 3;
/// The blocks for the gate have an overlap of 75%.
const GATE_STEP: usize = MOMENTARY_BLOCKS / 4;
/// Number of the 400 ms blocks that are fully in a time of 10 s.
const LONG_TERM_BLOCKS: usize = (BLOCKS_PER_SECOND * 10 - MOMENTARY_BLOCKS) / GATE_STEP + 1;
/// Decrease of the held peak for the PSR in dB per second.
const PEAK_DECAY: f64 = 0.5;
/// A lower value has no meaning.
const SILENCE: f64 = -70.0;

/// Loudness in LUFS, and the PSR. `None` if there is no sufficient signal.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct LoudnessReport {
    /// Mean value of 400 ms, without a gate (EBU Tech 3341).
    pub momentary: Option<f64>,
    /// Mean value of 3 s, without a gate (EBU Tech 3341).
    pub short_term: Option<f64>,
    /// Mean value of 10 s, with the same gates as `integrated`.
    pub long_term: Option<f64>,
    /// Mean value since the last reset, with the two gates of ITU-R BS.1770. Quiet parts have no
    /// effect.
    pub integrated: Option<f64>,
    /// Peak to short-term loudness ratio in dB. AES Convention e-Brief 373 defines it as the sample
    /// peak with an instant rise and a decay of 0.5 dB/s, minus the short-term loudness. Negative
    /// values are 0.
    pub psr: Option<f64>,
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

/// Blocks with a lower loudness have no effect.
const ABSOLUTE_GATE: f64 = SILENCE;
/// Distance in LU of the second gate from the mean value after the first one.
const RELATIVE_GATE: f64 = -10.0;

/// Loudness with the two gates of ITU-R BS.1770. `mean_above` gives the loudness of the mean power of
/// all blocks above a loudness.
fn gated(mean_above: impl Fn(f64) -> Option<f64>) -> Option<f64> {
    let first = mean_above(ABSOLUTE_GATE)?;
    mean_above(ABSOLUTE_GATE.max(first + RELATIVE_GATE))
}

/// Integrated loudness without a limit of the time: a histogram of the 400 ms blocks.
#[derive(Clone, Debug)]
struct Gate {
    /// Number of the blocks, and sum of their powers, for each interval of the loudness.
    bins: Vec<(u64, f64)>,
}

impl Gate {
    const BINS_PER_LU: f64 = 1000.0;
    /// Highest loudness. The last interval also has all higher values.
    const END: f64 = 30.0;

    fn new() -> Self {
        let len = (Self::END - ABSOLUTE_GATE) * Self::BINS_PER_LU;
        Self {
            bins: vec![(0, 0.0); len as usize],
        }
    }

    fn bin(&self, loudness: f64) -> usize {
        let bin = (loudness - ABSOLUTE_GATE) * Self::BINS_PER_LU;
        (bin.max(0.0) as usize).min(self.bins.len() - 1)
    }

    fn add(&mut self, power: f64) {
        let loudness = lufs(power);
        if loudness > ABSOLUTE_GATE {
            let bin = self.bin(loudness);
            let (count, sum) = &mut self.bins[bin];
            *count += 1;
            *sum += power;
        }
    }

    fn loudness(&self) -> Option<f64> {
        gated(|threshold| {
            let first = self.bin(threshold);
            let add = |a: (u64, f64), b: &(u64, f64)| (a.0 + b.0, a.1 + b.1);
            let (count, sum) = self.bins[first..].iter().fold((0, 0.0), add);
            (count > 0).then(|| lufs(sum / count as f64))
        })
    }
}

#[derive(Clone, Debug)]
pub struct LoudnessMeter {
    /// Two filters for each channel.
    filters: [[Biquad; 2]; 2],
    /// Sum of the mean squares of both channels in each block.
    blocks: Window<f64>,
    kernels: Kernels,
    /// Held sample peak of both channels, relative to 75 kHz.
    peak: f64,
    /// Powers of the 400 ms blocks in the last 10 s.
    long_term: Window<f64>,
    gate: Gate,
    /// Blocks since the last reset.
    count: usize,
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.log10()
}

impl LoudnessMeter {
    pub fn new(kernels: Kernels, sample_rate: f64) -> Self {
        let filters = [Biquad::shelf(sample_rate), Biquad::high_pass(sample_rate)];
        Self {
            filters: [filters; 2],
            blocks: Window::new(SHORT_TERM_BLOCKS),
            kernels,
            peak: 0.0,
            long_term: Window::new(LONG_TERM_BLOCKS),
            gate: Gate::new(),
            count: 0,
        }
    }

    /// Forgets the held peak and the values with a gate.
    pub fn reset(&mut self) {
        self.peak = 0.0;
        self.long_term.clear();
        self.gate = Gate::new();
        self.count = 0;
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
        if self.count >= MOMENTARY_BLOCKS && self.count.is_multiple_of(GATE_STEP) {
            let power = self.mean_power(MOMENTARY_BLOCKS);
            self.long_term.push(power);
            self.gate.add(power);
        }
        let decay = 10f64.powf(-PEAK_DECAY / BLOCKS_PER_SECOND as f64 / 20.0);
        self.peak *= decay;
        for samples in audio {
            let stats = self.kernels.stats(samples);
            let peak = f64::from(stats.max.max(-stats.min)) / FULL_DEVIATION;
            self.peak = self.peak.max(peak);
        }
    }

    fn mean_power(&self, blocks: usize) -> f64 {
        self.blocks.iter().rev().take(blocks).sum::<f64>() / blocks as f64
    }

    /// `None` until 10 s are complete.
    fn long_term(&self) -> Option<f64> {
        let mean_above = |threshold: f64| {
            let powers = self.long_term.iter().filter(|&p| lufs(p) > threshold);
            let (count, sum) = powers.fold((0, 0.0), |(count, sum), p| (count + 1, sum + p));
            (count > 0).then(|| lufs(sum / f64::from(count)))
        };
        gated(mean_above).filter(|_| self.long_term.is_full())
    }

    pub fn report(&self) -> LoudnessReport {
        let mean = |blocks: usize| {
            let power = self.mean_power(blocks);
            (self.blocks.len() >= blocks && power > 0.0)
                .then(|| lufs(power))
                .filter(|&value| value > SILENCE)
        };
        let short_term = mean(SHORT_TERM_BLOCKS);
        LoudnessReport {
            momentary: mean(MOMENTARY_BLOCKS),
            short_term,
            long_term: self.long_term(),
            integrated: self.gate.loudness(),
            psr: short_term.map(|loudness| (20.0 * self.peak.log10() - loudness).max(0.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;

    const RATE: f64 = 75e3;

    fn meter() -> LoudnessMeter {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        LoudnessMeter::new(kernels, RATE)
    }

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
        let mut meter = meter();
        play(&mut meter, 20.0, -23.0, 1000.0);
        let report = meter.report();
        near(report.momentary, -23.0);
        near(report.short_term, -23.0);
        near(report.long_term, -23.0);
        near(report.integrated, -23.0);
        // The mean square of a sine wave is 3.01 dB below its peak, but two channels add 3.01 dB.
        near(report.psr, 0.0);
    }

    #[test]
    fn windows_forget_old_values() {
        let mut meter = meter();
        play(&mut meter, 10.0, -10.0, 1000.0);
        play(&mut meter, 3.0, -30.0, 1000.0);
        let report = meter.report();
        near(report.short_term, -30.0);
        near(report.momentary, -30.0);
    }

    /// EBU Tech 3341, cases 3, 4 and 5: duration in seconds and level of each part. The result is
    /// always -23 LUFS.
    #[test]
    fn integrated_loudness_has_two_gates() {
        let cases: [&[(f64, f64)]; 3] = [
            &[(10.0, -36.0), (60.0, -23.0), (10.0, -36.0)],
            &[
                (10.0, -72.0),
                (10.0, -36.0),
                (60.0, -23.0),
                (10.0, -36.0),
                (10.0, -72.0),
            ],
            &[(20.0, -26.0), (20.1, -20.0), (20.0, -26.0)],
        ];
        let mut meter = meter();
        for case in cases {
            // A reset removes all old audio.
            meter.reset();
            for &(seconds, dbfs) in case {
                play(&mut meter, seconds, dbfs, 1000.0);
            }
            near(meter.report().integrated, -23.0);
        }
        meter.reset();
        assert_eq!(meter.report().integrated, None);
        play(&mut meter, 0.4, -40.0, 1000.0);
        near(meter.report().integrated, -40.0);
    }

    /// A short burst increases the peak, but has almost no effect on the loudness.
    #[test]
    fn psr_has_an_instant_rise_and_a_slow_decay() {
        let mut meter = meter();
        play(&mut meter, 4.0, -23.0, 1000.0);
        near(meter.report().psr, 0.0);
        play(&mut meter, 0.05, -9.0, 1000.0);
        let report = meter.report();
        near(report.psr, -9.0 - report.short_term.unwrap());
        // The burst is not in the short-term loudness any more, and the peak is 2 dB lower.
        play(&mut meter, 4.0, -23.0, 1000.0);
        near(meter.report().psr, 14.0 - 2.0);
        // The peak falls more slowly than the loudness.
        play(&mut meter, 4.0, -40.0, 1000.0);
        near(meter.report().psr, 40.0 - 9.0 - 4.0);
        meter.reset();
        play(&mut meter, 0.1, -40.0, 1000.0);
        near(meter.report().psr, 0.0);
        // The loudness is higher than the peak. The PSR has no negative values.
        meter.reset();
        play(&mut meter, 0.1, -60.0, 1000.0);
        assert_eq!(meter.report().psr, Some(0.0));
    }

    #[test]
    fn long_term_loudness_has_two_gates_and_forgets_old_values() {
        let mut meter = meter();
        play(&mut meter, 9.9, -23.0, 1000.0);
        assert_eq!(meter.report().long_term, None);
        play(&mut meter, 0.1, -23.0, 1000.0);
        near(meter.report().long_term, -23.0);
        // Without the second gate, 4 s with a low level decrease the value by 2.2 LU. The three blocks
        // at the change have a part of the high level.
        play(&mut meter, 4.0, -45.0, 1000.0);
        near(meter.report().long_term, -23.1);
        assert!(meter.report().short_term.unwrap() < -44.0);
        play(&mut meter, 6.5, -45.0, 1000.0);
        near(meter.report().long_term, -45.0);
        near(meter.report().integrated, -23.0);
    }

    #[test]
    fn silence_has_no_loudness() {
        let mut meter = meter();
        for _ in 0..100 {
            meter.process([&[0.0; 3750]; 2]);
        }
        let report = meter.report();
        assert!(report.momentary.is_none() && report.integrated.is_none() && report.psr.is_none());
    }
}
