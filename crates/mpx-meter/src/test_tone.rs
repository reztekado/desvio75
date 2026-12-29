//! Measurement of the test signals of an audio processor, to adjust a transmitter.
//!
//! A sine wave shows the deviation. The program calculates it in two independent ways: from the
//! demodulated signal, and from the levels of the carrier and the sidebands (Bessel functions). A
//! square wave shows the tilt that a high-pass filter in the signal path causes.

use crate::FULL_DEVIATION;
use mpx_dsp::frontend::{MPX_RATE, WIDE_RATE};
use mpx_dsp::tone::measure_tone;
use serde::Serialize;
use std::f64::consts::{PI, TAU};

/// Time that a result includes.
const SECONDS: f64 = 2.0;
const MPX_LEN: usize = (SECONDS * MPX_RATE) as usize;
/// The sidebands need less time: 50 ms.
const WIDE_LEN: usize = (0.05 * WIDE_RATE) as usize;
/// End of the flat range of the wide signal.
const WIDE_RANGE: f64 = 300e3;

/// Part of the power that must be in one frequency for a sine wave.
const SINE_PURITY: f64 = 0.97;
/// Mean value of the magnitude divided by the RMS value. A sine wave has 0.90 and a square wave 1.
const SQUARE_SHAPE: f64 = 0.94;
/// Lower deviations are not a test signal.
const MIN_DEVIATION: f64 = 2e3;
/// Below this frequency, there are too many sidebands.
const MIN_BESSEL_FREQUENCY: f64 = 4e3;
/// Points of the square wave for the display.
const WAVE_POINTS: usize = 240;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "signal", rename_all = "lowercase")]
pub enum TestTone {
    /// There is no test signal, for example the normal program.
    None,
    Sine(SineReport),
    Square(SquareReport),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SineReport {
    pub frequency: f64,
    /// Peak deviation in Hz from the demodulated signal.
    pub deviation: f64,
    /// Peak deviation in Hz from the carrier and the sidebands. `None` without a receiver signal, or
    /// if the frequency is too low.
    pub bessel_deviation: Option<f64>,
    /// Level of the carrier line relative to the carrier without modulation, in dB.
    pub carrier_db: Option<f64>,
    /// Deviation of the nearest frequency where the carrier line disappears, in Hz.
    pub null_deviation: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SquareReport {
    pub frequency: f64,
    /// Mean deviation of the flat parts in Hz.
    pub deviation: f64,
    /// Decrease of the flat parts, as the reciprocal value of the RC product in 1/s. A negative
    /// value is an increase.
    pub rate: f64,
    /// Change from the start to the end of a flat part, in percent.
    pub tilt_percent: f64,
    /// Difference from the shape of an RC filter, in percent of the deviation.
    pub error_percent: f64,
    /// Mean of all periods in Hz.
    pub wave: Vec<f32>,
}

/// Zeros of the Bessel function J0, where the carrier line disappears.
const CARRIER_NULLS: [f64; 6] = [
    2.404826, 5.520078, 8.653728, 11.791534, 14.930918, 18.071064,
];

/// Bessel function of the first kind.
fn bessel(order: i32, x: f64) -> f64 {
    // The integral of a periodic function has almost no error with this number of steps.
    const STEPS: i32 = 128;
    let term = |n: i32| {
        let angle = PI * (f64::from(n) + 0.5) / f64::from(STEPS);
        (f64::from(order) * angle - x * angle.sin()).cos()
    };
    (0..STEPS).map(term).sum::<f64>() / f64::from(STEPS)
}

/// Collects the signals. The results have a mean time of 2 s.
#[derive(Clone, Debug, Default)]
pub struct TestToneMeter {
    mpx: Vec<f32>,
    /// I and Q with the carrier near 0 Hz.
    wide: [Vec<f32>; 2],
}

/// Keeps the last values.
fn add(buffer: &mut Vec<f32>, new: &[f32], length: usize) {
    buffer.extend_from_slice(new);
    let old = buffer.len().saturating_sub(length);
    buffer.drain(..old);
}

impl TestToneMeter {
    /// Adds a part of the MPX signal in Hz.
    pub fn add_mpx(&mut self, mpx: &[f32]) {
        add(&mut self.mpx, mpx, MPX_LEN);
    }

    /// Adds receiver samples at [`WIDE_RATE`].
    pub fn add_wide(&mut self, wide: [&[f32]; 2]) {
        for (buffer, new) in self.wide.iter_mut().zip(wide) {
            add(buffer, new, WIDE_LEN);
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// `carrier_offset` is the frequency of the carrier in the receiver samples. `None` until there
    /// are sufficient samples.
    pub fn report(&self, carrier_offset: f64) -> Option<TestTone> {
        if self.mpx.len() < MPX_LEN {
            return None;
        }
        let count = self.mpx.len() as f64;
        let mean = self.mpx.iter().map(|&x| f64::from(x)).sum::<f64>() / count;
        let values = || self.mpx.iter().map(|&x| f64::from(x) - mean);
        let square = values().map(|x| x * x).sum::<f64>() / count;
        let rms = square.sqrt();
        if rms < MIN_DEVIATION {
            return Some(TestTone::None);
        }
        let Some(frequency) = self.frequency(mean, 0.5 * rms) else {
            return Some(TestTone::None);
        };
        let shape = values().map(f64::abs).sum::<f64>() / count / rms;
        if shape >= SQUARE_SHAPE {
            let report = self.square(mean, frequency);
            return Some(report.map_or(TestTone::None, TestTone::Square));
        }
        let (frequency, deviation) = self.sine(frequency);
        if deviation * deviation / 2.0 < SINE_PURITY * square {
            return Some(TestTone::None);
        }
        let index = self.modulation_index(carrier_offset, frequency, deviation / frequency);
        let null = CARRIER_NULLS.map(|null| null * frequency);
        let distance = |null: f64| (null - FULL_DEVIATION).abs();
        Some(TestTone::Sine(SineReport {
            frequency,
            deviation,
            bessel_deviation: index.map(|(index, _)| index * frequency),
            carrier_db: index.map(|(_, carrier)| 20.0 * carrier.max(1e-5).log10()),
            null_deviation: null
                .into_iter()
                .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
                .filter(|_| frequency >= MIN_BESSEL_FREQUENCY),
        }))
    }

    /// Frequency from the times where the signal rises through its mean value. `hysteresis` prevents
    /// that noise makes additional ones.
    fn frequency(&self, mean: f64, hysteresis: f64) -> Option<f64> {
        let mut is_low = false;
        let mut first = None;
        let (mut last, mut count) = (0.0, 0);
        // Position of the last change from a negative to a positive value.
        let mut crossing = 0.0;
        let mut before = 0.0;
        for (n, &x) in self.mpx.iter().enumerate() {
            let x = f64::from(x) - mean;
            if before < 0.0 && x >= 0.0 {
                crossing = n as f64 - x / (x - before);
            }
            if x < -hysteresis {
                is_low = true;
            } else if x > hysteresis && is_low {
                is_low = false;
                if first.is_some() {
                    count += 1;
                }
                first.get_or_insert(crossing);
                last = crossing;
            }
            before = x;
        }
        let time = (last - first?) / MPX_RATE;
        (count >= 4).then(|| f64::from(count) / time)
    }

    /// Exact frequency and peak deviation of a sine wave.
    fn sine(&self, frequency: f64) -> (f64, f64) {
        let half = self.mpx.len() / 2;
        let (first, second) = self.mpx.split_at(half);
        let phase = |part| measure_tone(part, frequency, MPX_RATE).1;
        let time = half as f64 / MPX_RATE;
        let turns = (phase(second) - phase(first)) / TAU - frequency * time;
        let frequency = frequency + (turns - turns.round()) / time;
        let deviation = measure_tone(&self.mpx, frequency, MPX_RATE).0;
        (frequency, deviation)
    }

    /// Modulation index and level of the carrier line, from the lines of the spectrum. `estimate` is
    /// the modulation index from the demodulated signal.
    fn modulation_index(&self, offset: f64, frequency: f64, estimate: f64) -> Option<(f64, f64)> {
        if self.wide[0].len() < WIDE_LEN || frequency < MIN_BESSEL_FREQUENCY {
            return None;
        }
        let highest = (WIDE_RANGE / frequency) as i32;
        let needed = (estimate + 6.0).ceil() as i32;
        let orders = needed.min(highest);
        let line = |order: i32| self.line(offset + f64::from(order) * frequency);
        let lines: Vec<(i32, f64)> = (-orders..=orders).map(|n| (n, line(n))).collect();
        // The best scale for a modulation index, and the remaining error.
        let fit = |index: f64| {
            let (mut product, mut square, mut total) = (0.0, 0.0, 0.0);
            for &(order, level) in &lines {
                let expected = bessel(order, index).abs();
                product += expected * level;
                square += expected * expected;
                total += level * level;
            }
            (product / square, total - product * product / square)
        };
        // The demodulator can have only a small error, thus there is one minimum in this range.
        const GOLDEN: f64 = 0.618_033_988_749_895;
        let (mut low, mut high) = (0.9 * estimate, 1.1 * estimate);
        for _ in 0..40 {
            let size = GOLDEN * (high - low);
            if fit(high - size).1 < fit(low + size).1 {
                high = low + size;
            } else {
                low = high - size;
            }
        }
        let index = (low + high) / 2.0;
        let (scale, error) = fit(index);
        // Another signal or strong reflections: the lines do not agree with a sine wave.
        let total: f64 = lines.iter().map(|(_, level)| level * level).sum();
        (error < 0.01 * total).then(|| (index, line(0) / scale))
    }

    /// Amplitude of one frequency in the receiver samples.
    fn line(&self, frequency: f64) -> f64 {
        let len = self.wide[0].len();
        let (step_sin, step_cos) = (-TAU * frequency / WIDE_RATE).sin_cos();
        let (window_sin, window_cos) = (TAU / len as f64).sin_cos();
        let (mut re, mut im) = (0.0, 0.0);
        // Two rotating pointers are faster than the calculation of all angles.
        let mut turn = [1.0f64, 0.0];
        let mut window = [1.0f64, 0.0];
        for (&i, &q) in self.wide[0].iter().zip(&self.wide[1]) {
            let (i, q) = (f64::from(i), f64::from(q));
            let weight = 1.0 - window[0];
            re += weight * (i * turn[0] - q * turn[1]);
            im += weight * (i * turn[1] + q * turn[0]);
            turn = [
                turn[0] * step_cos - turn[1] * step_sin,
                turn[0] * step_sin + turn[1] * step_cos,
            ];
            window = [
                window[0] * window_cos - window[1] * window_sin,
                window[0] * window_sin + window[1] * window_cos,
            ];
        }
        re.hypot(im) / len as f64
    }

    /// Mean of all periods, and the exponential function in its flat parts.
    fn square(&self, mean: f64, frequency: f64) -> Option<SquareReport> {
        const POINTS: usize = 1200;
        /// Used part of each half period. A filter can cause ringing at its start.
        const USED: std::ops::Range<usize> = POINTS / 20..POINTS / 2 - POINTS / 100;
        let period = MPX_RATE / frequency;
        // Each point needs some samples.
        if period < POINTS as f64 / 4.0 {
            return None;
        }
        // The first rising edge is the start.
        let first = self
            .mpx
            .windows(2)
            .position(|w| f64::from(w[0]) < mean && f64::from(w[1]) >= mean)?;
        let samples = &self.mpx[first + 1..];
        let periods = (samples.len() as f64 / period).floor();
        let used = (periods * period) as usize;
        let mut sums = [(0.0, 0u32); POINTS];
        for (n, &x) in samples[..used].iter().enumerate() {
            let point = ((n as f64 / period).fract() * POINTS as f64) as usize;
            let (sum, count) = &mut sums[point.min(POINTS - 1)];
            *sum += f64::from(x);
            *count += 1;
        }
        if sums.iter().any(|&(_, count)| count == 0) {
            return None;
        }
        let wave = sums.map(|(sum, count)| sum / f64::from(count));
        // Half of the difference has no offset. The logarithm of an exponential function is a line.
        let level = |n: usize| (wave[n] - wave[n + POINTS / 2]) / 2.0;
        if USED.clone().any(|n| level(n) < MIN_DEVIATION / 2.0) {
            return None;
        }
        let time = |n: usize| (n as f64 + 0.5) / POINTS as f64 / frequency;
        let count = USED.len() as f64;
        let (mut t, mut y) = (0.0, 0.0);
        for n in USED {
            t += time(n) / count;
            y += level(n).ln() / count;
        }
        let (mut product, mut square) = (0.0, 0.0);
        for n in USED {
            product += (time(n) - t) * (level(n).ln() - y);
            square += (time(n) - t).powi(2);
        }
        let rate = -product / square;
        let expected = |n: usize| (y - rate * (time(n) - t)).exp();
        let error = USED.map(|n| (level(n) - expected(n)).powi(2)).sum::<f64>() / count;
        let deviation = USED.map(level).sum::<f64>() / count;
        let offset = wave.iter().sum::<f64>() / POINTS as f64;
        let step = POINTS / WAVE_POINTS;
        Some(SquareReport {
            frequency,
            deviation,
            rate,
            tilt_percent: 100.0 * (1.0 - (-rate / (2.0 * frequency)).exp()),
            error_percent: 100.0 * error.sqrt() / deviation,
            wave: wave
                .chunks(step)
                .map(|part| (part.iter().sum::<f64>() / part.len() as f64 - offset) as f32)
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Analyzer, AnalyzerConfig};
    use mpx_dsp::{Kernels, SimdLevel};
    use mpx_sim::{FmConfig, FmGenerator, MpxConfig, Noise, Preset, Tone};

    #[track_caller]
    fn near(actual: f64, expected: f64, tolerance: f64) {
        println!("{actual:.4} (correct: {expected:.4})");
        assert!((actual - expected).abs() <= tolerance);
    }

    #[test]
    fn bessel_functions_are_correct() {
        near(bessel(0, 1.0), 0.765_197_686_6, 1e-9);
        near(bessel(1, 2.404_826), 0.519_147_4, 1e-6);
        near(bessel(-3, 5.0), -0.364_831_2, 1e-6);
        for null in CARRIER_NULLS {
            near(bessel(0, null), 0.0, 1e-6);
        }
    }

    /// Measures receiver samples with noise.
    fn receive(mpx: MpxConfig, carrier_error: f64) -> TestTone {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut generator = FmGenerator::new(&FmConfig {
            sample_rate: 2.4e6,
            carrier_offset: 300e3 + carrier_error,
            level_dbfs: -6.0,
            noise: Some(Noise {
                cnr: 45.0,
                bandwidth: 250e3,
                seed: 1,
            }),
            echo: None,
            am: None,
            mpx,
        });
        let mut analyzer = Analyzer::new(kernels, &AnalyzerConfig::default());
        let mut meter = TestToneMeter::default();
        let mut bytes = vec![0; 480_000];
        for n in 0..36 {
            generator.fill_u8(&mut bytes);
            // The offset of the carrier is known after 1.4 s.
            analyzer.process_u8_with(&bytes, |signals| {
                if n > 15 {
                    meter.add_mpx(signals.mpx);
                }
            });
            meter.add_wide(analyzer.wide());
        }
        meter
            .report(analyzer.report().carrier_offset.unwrap())
            .unwrap()
    }

    fn tone(frequency: f64, deviation: f64) -> MpxConfig {
        MpxConfig {
            tones: vec![Tone {
                frequency,
                deviation,
            }],
            ..Default::default()
        }
    }

    /// The frequencies are those of a usual audio processor.
    #[test]
    fn two_methods_find_the_same_deviation() {
        for (frequency, deviation) in [
            (31_189.4, 75e3),
            (31_189.4, 71e3),
            (13_587.0, 80e3),
            (5023.1, 74.3e3),
        ] {
            let TestTone::Sine(report) = receive(tone(frequency, deviation), 500.0) else {
                panic!("the tone was not found");
            };
            near(report.frequency, frequency, 0.02);
            near(report.deviation, deviation, 20.0);
            near(report.bessel_deviation.unwrap(), deviation, 60.0);
            near(report.null_deviation.unwrap(), 75e3, 20.0);
            let carrier = report.carrier_db.unwrap();
            let expected = 20.0 * bessel(0, deviation / frequency).abs().log10();
            if deviation == 75e3 {
                assert!(carrier < -45.0, "{carrier}");
            } else {
                near(carrier, expected, 0.3);
            }
        }
        // A frequency with many sidebands has only one result.
        let TestTone::Sine(report) = receive(tone(400.0, 60e3), 0.0) else {
            panic!("the tone was not found");
        };
        near(report.deviation, 60e3, 20.0);
        assert_eq!(report.bessel_deviation, None);
    }

    #[test]
    fn normal_program_is_not_a_test_signal() {
        let station = Preset::find("station").unwrap().config();
        assert_eq!(receive(station, 0.0), TestTone::None);
        assert_eq!(receive(MpxConfig::default(), 0.0), TestTone::None);
    }

    /// A square wave after a high-pass filter and with a DC offset. A negative RC value is the
    /// inverse filter.
    fn square(frequency: f64, rc: f64) -> Vec<f32> {
        let mut output = 0.0;
        let mut before = 0.0;
        let mut random = 1u32;
        (0..4 * MPX_LEN)
            .map(|n| {
                let phase = (n as f64 * frequency / MPX_RATE).fract();
                let input = if phase < 0.5 { 70e3 } else { -70e3 };
                output = output * (1.0 - 1.0 / (rc * MPX_RATE)) + input - before;
                before = input;
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = f64::from(random >> 16) / 65_536.0 - 0.5;
                (output + 400.0 + 300.0 * noise) as f32
            })
            .collect()
    }

    #[test]
    fn square_wave_gives_the_rc_value() {
        for (frequency, rc) in [
            (30.0, 0.05),
            (50.0, 0.4),
            (100.0, 0.4),
            (47.3, 3.85),
            // The increase of an exact inverse filter must stay small in this test.
            (50.0, -20.0),
        ] {
            let mut meter = TestToneMeter::default();
            meter.add_mpx(&square(frequency, rc));
            let Some(TestTone::Square(report)) = meter.report(0.0) else {
                panic!("the square wave was not found");
            };
            near(report.frequency, frequency, 0.01);
            near(report.rate, 1.0 / rc, 0.003 + 0.002 / rc.abs());
            assert!(report.error_percent < 0.1, "{}", report.error_percent);
            assert_eq!(report.wave.len(), WAVE_POINTS);
        }
    }
}
