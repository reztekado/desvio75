//! Punch: how strong the listener feels the beats of the music.
//!
//! The method is that of S. Fenton and H. Lee, University of Huddersfield: "Towards a Perceptual Model
//! of 'Punch' in Musical Signals" (AES 139, 2015), and of A. Parker, S. Fenton and H. Lee, "Development
//! of a Real-Time Punch Meter Plugin" (2018). The papers do not have all values. The others come from
//! the presentation and the videos of the Perceptual Punch Tool v1.1 of the authors. The high-pass
//! filter of 59 Hz and [`TRANSIENT_THRESHOLD`] are not proven.

use crate::FULL_DEVIATION;
use crate::biquad::Biquad;
use crate::window::Window;
use mpx_dsp::resample::Resampler;
use mpx_dsp::transient::TransientFilter;
use serde::Serialize;

/// The frames of the method have a fixed number of samples at this rate.
const RATE: u32 = 44_100;
/// 100 ms, with an overlap of 50%.
const FRAME: usize = 4410;
const HOP: usize = FRAME / 2;
/// The scores of 7 s.
const SCORES: usize = 141;
/// Position of the 95th percentile in the sorted scores.
const P95: usize = 134;
/// Range of the scores in dB.
const LOWEST: f64 = -100.0;
const HIGHEST: f64 = 0.0;
/// Loudness of the music in the listening tests in LUFS.
const REFERENCE_LOUDNESS: f64 = -23.0;
/// A transient is a change of more than this number of times the mean change.
const TRANSIENT_THRESHOLD: f32 = 6.75;
const BANDS: [f64; 5] = [62.5, 125.0, 250.0, 500.0, 1000.0];

/// Results of the last 7 s for a loudness of -23 LUFS.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PunchReport {
    /// Mean value of the scores in dB.
    pub mean: f64,
    /// The highest 5% of the scores are above this value in dB.
    pub p95: f64,
    /// `p95` in percent of `mean`, with the negative sign of the original program. A value nearer to
    /// 0 is more punch.
    pub p95m: Option<f64>,
}

/// Finds the start of a sound in one octave band.
#[derive(Clone, Debug)]
struct Onsets {
    /// Number of the band, starting with 1.
    band: usize,
    /// Energies of the last frames.
    energies: Window<f64>,
    /// Fine energies of this frame, and the last ones of the frame before.
    fine: [f64; FINE_HISTORY],
    envelope: f64,
}

/// Samples for one fine energy, and their number in one frame.
const FINE: usize = 63;
const FINE_HISTORY: usize = FINE + FINE / 2;
/// Frames for the threshold of the energy, with the new frame.
const THRESHOLD_FRAMES: usize = 5;

impl Onsets {
    fn new(band: usize) -> Self {
        Self {
            band,
            energies: Window::new(THRESHOLD_FRAMES),
            fine: [0.0; FINE_HISTORY],
            envelope: 0.0,
        }
    }

    /// Energy of the frame, weighted for the punch. It is zero without the start of a sound.
    fn weigh(&mut self, frame: &[f32]) -> f64 {
        let energy = |samples: &[f32]| samples.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        self.fine.copy_within(FINE.., 0);
        for (fine, part) in self.fine[FINE / 2..].iter_mut().zip(frame.chunks(FINE)) {
            *fine = energy(part);
        }
        let envelope = self.fine.map(|energy| {
            // Time constants of 150 ms for the rise and 15 ms for the fall.
            const RISE: f64 = 0.990_521_4;
            const FALL: f64 = 0.909_156_4;
            let factor = if self.envelope > energy { FALL } else { RISE };
            self.envelope = energy + (self.envelope - energy) * factor;
            self.envelope
        });

        let total = energy(frame);
        self.energies.push(total);
        if total <= self.threshold() {
            return 0.0;
        }
        // The 2019 paper has this weight without the 1. The videos agree only with the sum.
        let weight = 0.954 - 0.171 * self.band as f64 - 0.088 * onset_step(&envelope);
        total / frame.len() as f64 * (1.0 + weight)
    }

    /// Sum of the mean and the median of the last energies. Slide 11 of the presentation shows it.
    fn threshold(&self) -> f64 {
        let mut sorted = [0.0; THRESHOLD_FRAMES];
        for (sorted, energy) in sorted.iter_mut().zip(self.energies.iter()) {
            *sorted = energy;
        }
        sorted.sort_by(f64::total_cmp);
        let mean = sorted.iter().sum::<f64>() / THRESHOLD_FRAMES as f64;
        mean + sorted[THRESHOLD_FRAMES / 2]
    }
}

/// Step from 1 for a fast start to 6 for a slow one.
fn onset_step(envelope: &[f64]) -> f64 {
    /// Part of the highest value at the start of the sound.
    const START: f64 = 0.01;
    let first_highest = |best: usize, n: usize| {
        if envelope[n] > envelope[best] {
            n
        } else {
            best
        }
    };
    let peak = (0..envelope.len()).fold(0, first_highest);
    let start = (1..peak)
        .rev()
        .find(|&n| envelope[n] <= START * envelope[peak] && envelope[n] <= envelope[n - 1])
        .unwrap_or(1);
    if peak == start {
        return 5.0;
    }
    let Some(steps) = peak.checked_sub(start) else {
        return 6.0;
    };
    let milliseconds = (1e3 * (steps * FINE) as f64 / f64::from(RATE)).round();
    match milliseconds as u32 {
        0..5 => 1.0,
        5..10 => 2.0,
        10..20 => 3.0,
        20..60 => 4.0,
        60..=70 => 5.0,
        _ => 6.0,
    }
}

#[derive(Clone, Debug)]
struct Band {
    filter: [Biquad; 3],
    samples: Vec<f32>,
    onsets: Onsets,
}

#[derive(Clone, Debug)]
pub struct PunchMeter {
    /// `None` if the sample rate is not possible.
    resampler: Option<Resampler>,
    transients: TransientFilter,
    loudness_filter: [Biquad; 2],
    bands: Vec<Band>,
    /// Scores in dB at the present level, or `None` for a frame without the start of a sound.
    scores: Window<Option<f64>>,
}

impl PunchMeter {
    pub fn new(sample_rate: f64) -> Self {
        const AUDIO_BANDWIDTH: f64 = 15e3;
        let rate = f64::from(RATE);
        Self {
            resampler: Resampler::new(sample_rate as u32, RATE, AUDIO_BANDWIDTH),
            transients: TransientFilter::new(TRANSIENT_THRESHOLD),
            loudness_filter: [
                Biquad::high_shelf(rate, 1000.0, 10.0),
                Biquad::high_pass(rate, 59.0),
            ],
            bands: BANDS
                .into_iter()
                .zip(1..)
                .map(|(center, band)| Band {
                    filter: Biquad::octave(rate, center),
                    samples: Vec::new(),
                    onsets: Onsets::new(band),
                })
                .collect(),
            scores: Window::new(SCORES),
        }
    }

    pub fn reset(&mut self) {
        self.scores.clear();
    }

    /// The samples are deviations in Hz.
    pub fn process(&mut self, [left, right]: [&[f32]; 2]) {
        let Some(resampler) = &mut self.resampler else {
            return;
        };
        let scale = 0.5 / FULL_DEVIATION as f32;
        let mono: Vec<f32> = left
            .iter()
            .zip(right)
            .map(|(l, r)| (l + r) * scale)
            .collect();
        let mut audio = Vec::new();
        resampler.process(&mono, &mut audio);
        let mut transients = Vec::new();
        self.transients.process(&audio, &mut transients);
        for x in transients {
            let filters = self.loudness_filter.iter_mut();
            let x = filters.fold(f64::from(x), |x, filter| filter.next(x));
            for band in &mut self.bands {
                let filters = band.filter.iter_mut();
                let x = filters.fold(x, |x, filter| filter.next(x));
                band.samples.push(x as f32);
            }
            if self.bands[0].samples.len() == FRAME {
                self.add_score();
            }
        }
    }

    fn add_score(&mut self) {
        let mut sum = 0.0;
        for band in &mut self.bands {
            sum += band.onsets.weigh(&band.samples);
            band.samples.drain(..HOP);
        }
        self.scores
            .push((sum > 0.0).then(|| 10.0 * sum.log10() - 0.691));
    }

    /// `loudness` is the integrated loudness in LUFS. `None` until 7 s are complete.
    pub fn report(&self, loudness: Option<f64>) -> Option<PunchReport> {
        let gain = REFERENCE_LOUDNESS - loudness?;
        if !self.scores.is_full() {
            return None;
        }
        // The thresholds are relative, thus a gain changes only the scores.
        let score = |score: Option<f64>| {
            score.map_or(LOWEST, |score| (score + gain).clamp(LOWEST, HIGHEST))
        };
        let mut sorted: Vec<f64> = self.scores.iter().map(score).collect();
        sorted.sort_by(f64::total_cmp);
        let mean = sorted.iter().sum::<f64>() / SCORES as f64;
        let p95 = sorted[P95];
        Some(PunchReport {
            mean,
            p95,
            p95m: (mean < 0.0).then(|| -100.0 * p95 / mean),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loudness::LoudnessMeter;
    use mpx_dsp::{Kernels, SimdLevel};
    use std::f64::consts::TAU;

    const AUDIO_RATE: f64 = 75e3;

    /// Measures 12 s of a signal from -1 to +1.
    fn measure(signal: impl Fn(f64) -> f64) -> PunchReport {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut loudness = LoudnessMeter::new(kernels, AUDIO_RATE);
        let mut meter = PunchMeter::new(AUDIO_RATE);
        for block in 0..240 {
            let sample = |n: i32| signal(f64::from(block * 3750 + n) / AUDIO_RATE);
            let audio: Vec<f32> = (0..3750)
                .map(|n| (FULL_DEVIATION * sample(n)) as f32)
                .collect();
            loudness.process([&audio, &audio]);
            meter.process([&audio, &audio]);
        }
        let report = meter.report(loudness.report().integrated).unwrap();
        println!("{report:?}");
        report
    }

    /// Two beats in each second with a rise time in seconds.
    fn beats(frequency: f64, rise: f64) -> impl Fn(f64) -> f64 {
        move |time| {
            let part = time % 0.5;
            let envelope = (part / rise).min(1.0) * (-(part - rise).max(0.0) / 0.08).exp();
            0.5 * envelope * (TAU * frequency * time).sin()
        }
    }

    #[test]
    fn fast_beats_have_more_punch() {
        let kick = measure(beats(65.0, 0.002));
        let slow = measure(beats(65.0, 0.08));
        assert!(kick.p95 > slow.p95 + 3.0);
        // A steady tone has no transients.
        let tone = measure(|time| 0.3 * (TAU * 250.0 * time).sin());
        assert!(tone.p95 < -90.0 && tone.mean < -99.0);
        assert!(kick.p95m > slow.p95m && slow.p95m > tone.p95m);
    }

    #[test]
    fn the_level_has_no_effect() {
        let signal = beats(125.0, 0.003);
        let (high, low) = (measure(&signal), measure(|time| 0.1 * signal(time)));
        assert!((high.p95 - low.p95).abs() < 0.1);
        assert!((high.mean - low.mean).abs() < 0.1);
    }

    #[test]
    fn the_threshold_is_that_of_the_original_program() {
        // Heights in the graph on slide 11 of the presentation: the frames, and then the threshold.
        for (energies, expected) in [
            ([0.0, 358.0, 361.0, 3.0, 0.0], 148.0),
            ([2.0, 137.0, 109.0, 34.0, 4.0], 92.0),
            ([2.0, 132.0, 132.0, 1.0, 2.0], 58.0),
        ] {
            let mut onsets = Onsets::new(1);
            for energy in energies {
                onsets.energies.push(energy);
            }
            let threshold = onsets.threshold();
            assert!(
                (threshold - expected).abs() < 4.0,
                "{threshold}, {expected}"
            );
        }
    }

    #[test]
    fn onset_time_gives_the_step() {
        let step = |peak: usize| {
            let mut envelope = [0.0; FINE_HISTORY];
            envelope[10 + peak] = 1.0;
            envelope[11..10 + peak].fill(0.5);
            onset_step(&envelope)
        };
        // One place is 1.43 ms.
        assert_eq!(
            [2, 5, 10, 20, 45, 60].map(step),
            [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
        );
    }
}
