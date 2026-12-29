//! Finds the frequency correction bursts of GSM base stations.
//!
//! Each burst is a sine wave for 0.55 ms. In a short spectrum, almost all of the channel power is then
//! in one line. The bursts have a distance of 10 or 11 frames, thus other sine waves are not accepted.

use super::{Finding, SAMPLE_RATE, median};
use mpx_dsp::mobile::{GSM_FRAME, GSM_TONE};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex32;
use std::f64::consts::TAU;

/// Two thirds of a burst, thus one or more windows are fully in the burst.
const LEN: usize = 960;
const HOP: usize = 320;
const BIN: f64 = SAMPLE_RATE / LEN as f64;
/// A sine wave has its power in this number of lines on each side of the highest one.
const LOBE: usize = 2;
const HALF_CHANNEL: f64 = 100e3;
/// Part of the channel power in the line. This is a signal-to-noise ratio of 6 dB.
const MIN_PART: f64 = 0.8;
/// A signal can give copies in the next channels, which are weaker than this part of its power.
const COPY_POWER: f64 = 0.05;
const COPY_DISTANCE: f64 = 450e3;
/// A longer sine wave is not a burst.
const MAX_WINDOWS: usize = 6;
const MIN_BURSTS: usize = 3;
/// The frequency of one station does not change more than this in Hz.
const TOLERANCE: f64 = 300.0;

/// Possible burst: start in samples, power, part of the channel power, and frequency in Hz.
#[derive(Clone, Copy, Debug)]
struct Burst {
    start: usize,
    power: f64,
    part: f64,
    frequency: f64,
}

pub struct GsmDetector<'a> {
    samples: &'a [Complex32],
    window: Vec<f32>,
    /// Power spectrum for each step of `HOP` samples.
    spectra: Vec<Vec<f32>>,
}

impl<'a> GsmDetector<'a> {
    pub fn new(samples: &'a [Complex32]) -> Self {
        let window: Vec<f32> = (0..LEN)
            .map(|n| (0.5 - 0.5 * (TAU * (n as f64 + 0.5) / LEN as f64).cos()) as f32)
            .collect();
        let fft = FftPlanner::new().plan_fft_forward(LEN);
        let spectra = samples
            .windows(LEN)
            .step_by(HOP)
            .map(|part| {
                let mut buffer: Vec<_> = part.iter().zip(&window).map(|(x, w)| x * w).collect();
                fft.process(&mut buffer);
                buffer.iter().map(|x| x.norm_sqr()).collect()
            })
            .collect();
        Self {
            samples,
            window,
            spectra,
        }
    }

    /// Looks for signals not more than `range` Hz from the frequencies `carriers`. Gives each one with
    /// the number of its carrier.
    pub fn find(&self, carriers: &[f64], range: f64) -> Vec<(usize, Finding)> {
        let found = carriers.iter().enumerate();
        let found: Vec<_> = found
            .filter_map(|(n, &carrier)| Some((n, self.find_one(carrier, range)?)))
            .collect();
        let is_copy = |n: usize, power: f64| {
            found.iter().any(|(other, (stronger, _))| {
                (carriers[n] - carriers[*other]).abs() < COPY_DISTANCE
                    && power < COPY_POWER * stronger
            })
        };
        let real = found.iter().filter(|(n, (power, _))| !is_copy(*n, *power));
        real.map(|(n, (_, finding))| (*n, finding.clone()))
            .collect()
    }

    /// Gives the power and the frequencies.
    fn find_one(&self, carrier: f64, range: f64) -> Option<(f64, Finding)> {
        let bursts = in_time(self.bursts(carrier, range));
        let middle = median(bursts.iter().map(|b| b.frequency))?;
        let good = bursts
            .iter()
            .filter(|b| (b.frequency - middle).abs() < TOLERANCE);
        let frequencies: Vec<f64> = good.clone().map(|b| b.frequency - GSM_TONE).collect();
        let part = median(good.clone().map(|b| b.part))?;
        let power = median(good.map(|b| b.power))?;
        let finding = Finding {
            frequencies,
            quality: part,
        };
        (finding.frequencies.len() >= MIN_BURSTS).then_some((power, finding))
    }

    fn bursts(&self, carrier: f64, range: f64) -> Vec<Burst> {
        let index = |frequency: f64| (frequency / BIN).round() as i32;
        let line = |k: i32| k.rem_euclid(LEN as i32) as usize;
        let tone = carrier + GSM_TONE;
        let mut groups: Vec<(usize, usize, Burst)> = Vec::new();
        for (n, spectrum) in self.spectra.iter().enumerate() {
            let sum = |from: i32, to: i32| -> f64 {
                (from..=to).map(|k| f64::from(spectrum[line(k)])).sum()
            };
            // One line more on each side shows if the highest value is out of the range.
            let peak = (index(tone - range) - 1..=index(tone + range) + 1)
                .max_by(|&a, &b| spectrum[line(a)].total_cmp(&spectrum[line(b)]));
            let Some(peak) = peak else { continue };
            let (low, high) = (peak - LOBE as i32, peak + LOBE as i32);
            let all = sum(
                index(carrier - HALF_CHANNEL),
                index(carrier + HALF_CHANNEL).max(high),
            );
            let power = sum(low, high);
            let part = power / all.max(1e-30);
            if part < MIN_PART {
                continue;
            }
            let burst = Burst {
                start: n * HOP,
                power,
                part,
                frequency: f64::from(peak) * BIN,
            };
            match groups.last_mut() {
                Some((_, last, best)) if *last + 1 == n => {
                    *last = n;
                    if part > best.part {
                        *best = burst;
                    }
                }
                _ => groups.push((n, n, burst)),
            }
        }
        groups
            .into_iter()
            .filter(|(first, last, _)| last - first < MAX_WINDOWS)
            .filter_map(|(_, _, burst)| {
                let frequency = self.exact_frequency(&burst);
                // The edge of a different signal has no highest value in the range.
                ((frequency - tone).abs() < range).then_some(Burst { frequency, ..burst })
            })
            .collect()
    }

    /// Frequency with the highest power, near the highest line of the spectrum.
    fn exact_frequency(&self, burst: &Burst) -> f64 {
        const STEPS: usize = 22;
        let part = &self.samples[burst.start..burst.start + LEN];
        let power = |frequency: f64| {
            let (sin, cos) = (-TAU * frequency / SAMPLE_RATE).sin_cos();
            let (mut re, mut im) = (1.0, 0.0);
            let mut sum = (0.0, 0.0);
            for (x, &w) in part.iter().zip(&self.window) {
                let (i, q, w) = (f64::from(x.re), f64::from(x.im), f64::from(w));
                sum.0 += w * (i * re - q * im);
                sum.1 += w * (i * im + q * re);
                (re, im) = (re * cos - im * sin, re * sin + im * cos);
            }
            sum.0 * sum.0 + sum.1 * sum.1
        };
        let (mut low, mut high) = (burst.frequency - BIN, burst.frequency + BIN);
        for _ in 0..STEPS {
            let third = (high - low) / 3.0;
            if power(low + third) < power(high - third) {
                low += third;
            } else {
                high -= third;
            }
        }
        (low + high) / 2.0
    }
}

/// The largest group of bursts with the distances of the control channel.
fn in_time(bursts: Vec<Burst>) -> Vec<Burst> {
    /// Error of the start in frames.
    const TOLERANCE: f64 = 0.08;
    let fits = |a: &Burst, b: &Burst| {
        let seconds = a.start.abs_diff(b.start) as f64 / SAMPLE_RATE;
        let frames = seconds / GSM_FRAME;
        // The bursts are in the frames 0, 10, 20, 30 and 40 of 51.
        let place = frames.round() as u32 % 51;
        (frames - frames.round()).abs() < TOLERANCE
            && matches!(place, 0 | 10 | 11 | 20 | 21 | 30 | 31 | 40 | 41)
    };
    let group = |first: &Burst| -> Vec<Burst> {
        bursts.iter().filter(|b| fits(first, b)).copied().collect()
    };
    bursts
        .iter()
        .map(group)
        .max_by_key(Vec::len)
        .unwrap_or_default()
}
