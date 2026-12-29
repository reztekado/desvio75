//! Finds the synchronization signals of LTE base stations, and measures their frequency.
//!
//! The primary synchronization signal gives the time and an approximate frequency. Then the cyclic
//! prefix of all symbols gives the exact frequency: it is a copy of the end of the symbol, thus the
//! phase between the two parts depends only on the frequency.

use super::{Finding, SAMPLE_RATE};
use mpx_dsp::mobile::{LTE_PREFIX, LTE_ROOTS, LTE_SLOT, LTE_SPACING, lte_sync};
use rustfft::num_complex::{Complex32, Complex64};
use rustfft::{Fft, FftPlanner};
use std::f64::consts::TAU;
use std::ops::RangeInclusive;
use std::sync::Arc;

/// Samples of a symbol without its prefix.
const SYMBOL: usize = (SAMPLE_RATE / LTE_SPACING) as usize;
const SLOT: usize = (SAMPLE_RATE * LTE_SLOT) as usize;
/// Distance of the synchronization signals.
const HALF_FRAME: usize = 10 * SLOT;
/// Synchronization signals in one part of the signal.
const PERIODS: usize = 5;
/// Samples that one measurement needs.
pub const PART: usize = PERIODS * HALF_FRAME + SYMBOL;
const FFT: usize = 2048;
/// Correlation values from each FFT.
const STEP: usize = FFT - SYMBOL + 1;
/// Difference between the frequencies of the search. It is half of a subcarrier.
const FREQUENCY_STEP: f64 = LTE_SPACING / 2.0;
/// Mean part of the power that agrees with the synchronization signal. For noise, it is 0.006.
const MIN_SYNC: f64 = 0.06;
/// Agreement of the prefixes with the ends of their symbols, from 0 to 1.
const MIN_PREFIX: f64 = 0.12;

/// One possible synchronization signal.
struct Pattern {
    /// Number of the carrier in the list of the detector.
    carrier: usize,
    frequency: f64,
    /// Conjugate spectrum of the signal.
    spectrum: Vec<Complex32>,
}

/// One result of a part of the signal.
#[derive(Clone, Copy, Debug)]
struct Match {
    pattern: usize,
    /// Start of the first synchronization signal.
    start: usize,
    sync: f64,
}

pub struct LteDetector {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    carriers: Vec<f64>,
    patterns: Vec<Pattern>,
}

impl LteDetector {
    /// Looks for signals not more than `range` Hz from the frequencies `carriers`.
    pub fn new(carriers: Vec<f64>, range: f64) -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(FFT);
        let steps = (range / FREQUENCY_STEP).ceil() as i32;
        let mut patterns = Vec::new();
        for (carrier, &center) in carriers.iter().enumerate() {
            for step in -steps..=steps {
                let frequency = center + f64::from(step) * FREQUENCY_STEP;
                for root in LTE_ROOTS {
                    let mut spectrum = sync_wave(root, frequency);
                    spectrum.resize(FFT, Complex32::default());
                    forward.process(&mut spectrum);
                    spectrum.iter_mut().for_each(|x| *x = x.conj());
                    patterns.push(Pattern {
                        carrier,
                        frequency,
                        spectrum,
                    });
                }
            }
        }
        Self {
            forward,
            inverse: planner.plan_fft_inverse(FFT),
            carriers,
            patterns,
        }
    }

    pub fn carriers(&self) -> &[f64] {
        &self.carriers
    }

    /// Gives the strongest signal and the number of its carrier. The first part of the samples finds
    /// it, and each part gives one value of the frequency.
    pub fn find(&self, samples: &[Complex32]) -> Option<(usize, Finding)> {
        let mut parts = samples.as_chunks::<PART>().0.iter();
        let first = Part::new(parts.next()?, self);
        let mut matches: Vec<Match> = (0..self.patterns.len())
            .map(|pattern| first.best_match(pattern))
            .filter(|m| m.sync >= MIN_SYNC)
            .collect();
        let highest = matches.iter().map(|m| m.sync).fold(0.0, f64::max);
        // A wrong frequency can have almost the same agreement, but then the time is wrong and the
        // prefixes do not agree.
        matches.retain(|m| m.sync > 0.4 * highest);
        let (sync, prefix, best) = matches
            .into_iter()
            .map(|m| (m.sync, first.prefix(&m), m))
            .max_by(|a, b| (a.0 * a.1.0).total_cmp(&(b.0 * b.1.0)))?;
        if prefix.0 < MIN_PREFIX {
            return None;
        }
        let mut frequencies = vec![prefix.1];
        for samples in parts {
            let part = Part::new(samples, self);
            let found = part.best_match(best.pattern);
            let (agreement, frequency) = part.prefix(&found);
            if found.sync >= MIN_SYNC && agreement >= MIN_PREFIX {
                frequencies.push(frequency);
            }
        }
        let finding = Finding {
            frequencies,
            quality: sync,
        };
        Some((self.patterns[best.pattern].carrier, finding))
    }
}

/// The synchronization signal with a frequency offset. Its energy is 1.
fn sync_wave(root: u32, frequency: f64) -> Vec<Complex32> {
    let subcarriers: Vec<_> = lte_sync(root).collect();
    let scale = 1.0 / (subcarriers.len() as f64 * SYMBOL as f64).sqrt();
    (0..SYMBOL)
        .map(|n| {
            let time = n as f64 / SAMPLE_RATE;
            let sum: Complex64 = subcarriers
                .iter()
                .map(|&(k, value)| {
                    let turns = (f64::from(k) * LTE_SPACING + frequency) * time;
                    value * Complex64::from_polar(scale, TAU * turns)
                })
                .sum();
            Complex32::new(sum.re as f32, sum.im as f32)
        })
        .collect()
}

/// Samples with their spectra, for the correlation with many patterns.
struct Part<'a> {
    detector: &'a LteDetector,
    samples: &'a [Complex32],
    spectra: Vec<Vec<Complex32>>,
    /// Reciprocal of the energy of one symbol from each sample.
    weights: Vec<f32>,
}

impl<'a> Part<'a> {
    fn new(samples: &'a [Complex32], detector: &'a LteDetector) -> Self {
        let spectra = (0..PERIODS * HALF_FRAME)
            .step_by(STEP)
            .map(|start| {
                let end = samples.len().min(start + FFT);
                let mut buffer = samples[start..end].to_vec();
                buffer.resize(FFT, Complex32::default());
                detector.forward.process(&mut buffer);
                buffer
            })
            .collect();
        let power = |n: usize| f64::from(samples[n].norm_sqr());
        let mut energy: f64 = (0..SYMBOL).map(power).sum();
        let scale = 1.0 / (FFT * FFT) as f64;
        let weights = (0..PERIODS * HALF_FRAME)
            .map(|n| {
                let weight = scale / energy.max(1e-9);
                energy += power(n + SYMBOL) - power(n);
                weight as f32
            })
            .collect();
        Self {
            detector,
            samples,
            spectra,
            weights,
        }
    }

    /// Time with the best agreement. The mean of all periods decreases the effect of noise.
    fn best_match(&self, pattern: usize) -> Match {
        let spectrum = &self.detector.patterns[pattern].spectrum;
        let mut mean = vec![0.0f32; HALF_FRAME];
        let mut buffer = vec![Complex32::default(); FFT];
        let mut scratch =
            vec![Complex32::default(); self.detector.inverse.get_inplace_scratch_len()];
        let parts = self.spectra.iter().zip(self.weights.chunks(STEP));
        for (number, (block, weights)) in parts.enumerate() {
            for ((out, x), p) in buffer.iter_mut().zip(block).zip(spectrum) {
                *out = x * p;
            }
            self.detector
                .inverse
                .process_with_scratch(&mut buffer, &mut scratch);
            for (n, (x, weight)) in buffer.iter().zip(weights).enumerate() {
                mean[(number * STEP + n) % HALF_FRAME] += x.norm_sqr() * weight;
            }
        }
        let best = mean.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1));
        let (start, &sum) = best.unwrap_or((0, &0.0));
        Match {
            pattern,
            start,
            sync: f64::from(sum) / PERIODS as f64,
        }
    }

    /// Agreement of the prefixes with the ends of their symbols, and the exact frequency.
    fn prefix(&self, found: &Match) -> (f64, f64) {
        /// The other samples can contain an echo of the symbol before.
        const USED: RangeInclusive<usize> = 2..=9;
        /// These samples have no copy. But all samples of a sine wave have one.
        const OTHER: RangeInclusive<usize> = 80..=87;
        const SYMBOLS: usize = 7;
        const LENGTH: f64 = SYMBOL as f64 + SAMPLE_RATE * LTE_PREFIX;
        // The synchronization signal is the last symbol of its slot.
        let end = (found.start + SYMBOL) % SLOT;
        let mut sums = [Complex64::default(); 2];
        let mut energy = 0.0;
        for slot_end in (end..=self.samples.len()).step_by(SLOT) {
            for symbol in 0..SYMBOLS {
                let start = slot_end as f64 - SYMBOL as f64 - symbol as f64 * LENGTH;
                let first = start.round() as usize;
                if start < *OTHER.end() as f64 || first + SYMBOL > self.samples.len() {
                    break;
                }
                for (sum, places) in sums.iter_mut().zip([USED, OTHER]) {
                    for n in places.map(|n| first - n) {
                        let (a, b) = (self.samples[n], self.samples[n + SYMBOL]);
                        let product = a.conj() * b;
                        *sum += Complex64::new(product.re.into(), product.im.into());
                        energy += f64::from(a.norm_sqr() + b.norm_sqr()) / 4.0;
                    }
                }
            }
        }
        let [sum, other] = sums;
        // The phase repeats with each subcarrier. The synchronization signal gives the correct one.
        let approximate = self.detector.patterns[found.pattern].frequency;
        let turns = sum.arg() / TAU - approximate / LTE_SPACING;
        let frequency = approximate + (turns - turns.round()) * LTE_SPACING;
        ((sum.norm() - other.norm()) / energy.max(1e-9), frequency)
    }
}
