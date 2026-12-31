//! Clarity and loudness of speech.
//!
//! The method for the clarity is LEAP: R. Huber, C. Spille and B. T. Meyer, "Single-ended prediction of
//! listening effort based on automatic speech recognition" (Interspeech 2017), and R. Huber et al.,
//! "Improvement of broadcast speech intelligibility based on instantaneous listening effort"
//! (DAGA 2021). A network gives the probability of each speech sound. With clear speech, these change
//! quickly. Music or noise makes them similar at all times.

mod detector;
mod network;
mod phones;

use crate::loudness::lufs;
use crate::window::Window;
use crate::{BLOCKS_PER_SECOND, FULL_DEVIATION};
use detector::{Detector, DetectorNetwork};
use mpx_dsp::resample::Resampler;
use network::Tensors;
use phones::{PHONES, PhoneMeter, PhoneNetwork};
use serde::Serialize;
use std::ops::RangeInclusive;
use std::sync::Arc;

/// The networks need this sample rate.
const RATE: u32 = 16_000;
/// Time of the mean values.
const SECONDS: usize = 10;
/// Speech in this time that is necessary for a result.
const MIN_SPEECH: usize = 2;
/// The results stay for this time after the end of the speech.
const HOLD: usize = 2;

/// Trained networks for the measurement of speech.
#[derive(Clone, Debug)]
pub struct SpeechNetworks {
    detector: Arc<DetectorNetwork>,
    phones: Arc<PhoneNetwork>,
}

impl SpeechNetworks {
    /// `None` if the contents of the file are not correct.
    pub fn read(file: &[u8]) -> Option<Self> {
        let tensors = Tensors::read(file)?;
        Some(Self {
            detector: Arc::new(DetectorNetwork::read(&tensors)?),
            phones: Arc::new(PhoneNetwork::read(&tensors)?),
        })
    }
}

/// Mean values of the speech in the last 10 s.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SpeechReport {
    /// From 0% to 100%.
    pub clarity: f64,
    /// Loudness of the parts with speech in LUFS.
    pub loudness: f64,
}

/// Mean value of the last seconds, only from the parts with speech.
#[derive(Clone, Debug)]
struct SpeechMean {
    /// `None` for a part without speech.
    values: Window<Option<f64>>,
}

impl SpeechMean {
    fn new(values_per_second: f64) -> Self {
        Self {
            values: Window::new((values_per_second * SECONDS as f64) as usize),
        }
    }

    fn mean(&self) -> Option<f64> {
        let part = |seconds: usize| self.values.capacity() * seconds / SECONDS;
        let is_active = self.values.iter().rev().take(part(HOLD)).flatten().count() > 0;
        let count = self.values.iter().flatten().count();
        let sum: f64 = self.values.iter().flatten().sum();
        (is_active && count >= part(MIN_SPEECH)).then(|| sum / count as f64)
    }
}

/// Probabilities of the speech sounds at one time.
#[derive(Clone, Copy, Debug)]
struct Moment {
    phones: [f32; PHONES],
    logarithms: [f32; PHONES],
}

impl Moment {
    fn new(phones: [f32; PHONES]) -> Self {
        /// Smaller probabilities have no effect.
        const FLOOR: f32 = 1e-4;
        let phones = phones.map(|x| x.max(FLOOR));
        Self {
            phones,
            logarithms: phones.map(f32::ln),
        }
    }

    /// Kullback-Leibler divergence in both directions.
    fn distance(&self, other: &Self) -> f64 {
        let term = |n: usize| {
            (self.phones[n] - other.phones[n]) * (self.logarithms[n] - other.logarithms[n])
        };
        f64::from((0..PHONES).map(term).sum::<f32>())
    }
}

/// Mean distance of the speech sounds in 0.36 s to 0.81 s, as a value from 0% to 100%.
///
/// In a test with 64 mixes of speech and music or noise, the mean distance was 7.1 with a voice 20 dB
/// above the background, 5.3 with 4 dB and 3.1 with −5 dB. The scale gives 54% for 4 dB, which is the
/// lowest difference that the television companies in the United Kingdom permit.
fn clarity(distance: f64) -> f64 {
    const RANGE: [f64; 2] = [1.8, 8.3];
    let [low, high] = RANGE;
    (100.0 * (distance - low) / (high - low)).clamp(0.0, 100.0)
}

/// Steps of 30 ms between the speech sounds that the meter compares.
const LAGS: RangeInclusive<usize> = 12..=27;

#[derive(Clone, Debug)]
pub struct SpeechMeter {
    resampler: Resampler,
    detector: Detector,
    phones: PhoneMeter,
    /// Samples that the detector has not used yet.
    samples: Vec<f32>,
    /// Decisions of the detector for the last steps.
    decisions: Window<bool>,
    /// The last moments, with `None` for a time without speech.
    moments: Window<Option<Moment>>,
    distance: SpeechMean,
    power: SpeechMean,
}

impl SpeechMeter {
    /// `None` if the sample rate is not possible.
    pub fn new(networks: &SpeechNetworks, sample_rate: f64) -> Option<Self> {
        const BANDWIDTH: f64 = 7.6e3;
        let phones = PhoneMeter::new(Arc::clone(&networks.phones));
        let rate = f64::from(RATE);
        Some(Self {
            resampler: Resampler::new(sample_rate as u32, RATE, BANDWIDTH)?,
            detector: Detector::new(Arc::clone(&networks.detector)),
            samples: Vec::new(),
            decisions: Window::new(phones.delay() / detector::STEP + 3),
            moments: Window::new(LAGS.end() + 1),
            distance: SpeechMean::new(rate / phones::STEP as f64),
            power: SpeechMean::new(BLOCKS_PER_SECOND as f64),
            phones,
        })
    }

    /// Processes a block of 50 ms. The samples are deviations in Hz, and `power` is the power of the
    /// block for the loudness.
    pub fn process(&mut self, [left, right]: [&[f32]; 2], power: f64) {
        let scale = 0.5 / FULL_DEVIATION as f32;
        let mono = left.iter().zip(right).map(|(l, r)| (l + r) * scale);
        let mono: Vec<f32> = mono.collect();
        let mut audio = Vec::new();
        self.resampler.process(&mono, &mut audio);
        self.find_speech(&audio);
        // The detector uses 32 ms for a decision, thus the last one is for this block.
        let is_speech = self.decisions.iter().next_back() == Some(true);
        self.power.values.push(is_speech.then_some(power));

        let delay = self.phones.delay();
        self.phones.process(&audio, |phones, newer| {
            // The detector has not used the last samples yet.
            let age = (newer + delay).saturating_sub(self.samples.len());
            let decision = self.decisions.iter().rev().nth(age / detector::STEP);
            let moment = (decision == Some(true)).then(|| Moment::new(phones));
            self.moments.push(moment);
            let distance = moment.and_then(|now| {
                let before = self.moments.iter().rev().enumerate();
                let (count, sum) = before
                    .filter(|(lag, _)| LAGS.contains(lag))
                    .filter_map(|(_, moment)| moment)
                    .map(|moment| now.distance(&moment))
                    .fold((0, 0.0), |(count, sum), x| (count + 1, sum + x));
                (count > 0).then(|| sum / f64::from(count))
            });
            self.distance.values.push(distance);
        });
    }

    fn find_speech(&mut self, audio: &[f32]) {
        const THRESHOLD: f32 = 0.5;
        self.samples.extend_from_slice(audio);
        let (steps, rest) = self.samples.as_chunks::<{ detector::STEP }>();
        for step in steps {
            self.decisions.push(self.detector.next(step) > THRESHOLD);
        }
        self.samples = rest.to_vec();
    }

    /// `None` without speech.
    pub fn report(&self) -> Option<SpeechReport> {
        Some(SpeechReport {
            clarity: clarity(self.distance.mean()?),
            loudness: self.power.mean().map(lufs).filter(|x| x.is_finite())?,
        })
    }

    pub fn reset(&mut self) {
        self.distance.values.clear();
        self.power.values.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loudness::LoudnessMeter;
    use mpx_dsp::{Kernels, SimdLevel};
    use std::f64::consts::TAU;

    const AUDIO_RATE: f64 = 75e3;

    fn networks() -> SpeechNetworks {
        let file = include_bytes!("../../../../packaging/speech/speech.safetensors");
        SpeechNetworks::read(file).unwrap()
    }

    /// Portuguese speech of 6 s at 16 kHz. See packaging/speech/README.md for its source.
    fn speech() -> Vec<f32> {
        let samples = include_bytes!("test/speech.wav")[44..].as_chunks::<2>().0;
        let value = |&x| f32::from(i16::from_le_bytes(x)) / 32_768.0;
        samples.iter().map(value).collect()
    }

    /// The values are from the original networks with ONNX Runtime and a Kaldi calculation in Python.
    #[test]
    fn networks_give_the_original_results() {
        let (networks, speech) = (networks(), speech());
        let mut detector = Detector::new(Arc::clone(&networks.detector));
        let steps = speech.as_chunks::<{ detector::STEP }>().0;
        let found: Vec<f32> = steps.iter().map(|step| detector.next(step)).collect();
        for (n, expected) in [
            (45, 0.054),
            (46, 0.212),
            (47, 0.565),
            (48, 0.96),
            (56, 0.996),
        ] {
            assert!(
                (found[n] - expected).abs() < 0.002,
                "{} {expected}",
                found[n]
            );
        }
        assert_eq!(found.iter().filter(|&&x| x > 0.5).count(), 144);

        let mut meter = PhoneMeter::new(Arc::clone(&networks.phones));
        let mut results = Vec::new();
        for part in speech.chunks(777) {
            meter.process(part, |phones, _| results.push(phones));
        }
        // The first results belong to the time before the first sample.
        let results = &results[results.len() - (speech.len() / phones::STEP - 6)..];
        let best = |phones: &[f32; PHONES]| {
            let (n, x) = phones
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            (n, *x)
        };
        let results: Vec<_> = results.iter().map(best).collect();
        let sounds = [27, 27, 27, 1, 23, 23, 27, 27, 21, 2, 2, 29, 29, 29, 29, 3];
        let start = results
            .windows(sounds.len())
            .position(|part| part.iter().map(|x| x.0).eq(sounds))
            .unwrap();
        for (n, expected) in [0.928, 0.905, 0.624, 0.645, 0.266, 0.68, 0.579, 0.521]
            .into_iter()
            .enumerate()
        {
            let value = results[start + n].1;
            assert!((value - expected).abs() < 0.005, "{value} {expected}");
        }
    }

    /// Measures some seconds of the speech and a background. Both are functions of the time.
    fn measure(seconds: usize, signal: impl Fn(f64) -> f64) -> Vec<Option<SpeechReport>> {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut loudness = LoudnessMeter::new(kernels, AUDIO_RATE);
        let mut meter = SpeechMeter::new(&networks(), AUDIO_RATE).unwrap();
        let measure = |second: usize| {
            for block in 0..BLOCKS_PER_SECOND {
                let sample = |n: usize| {
                    let time = second as f64 + (block * 3750 + n) as f64 / AUDIO_RATE;
                    (FULL_DEVIATION * signal(time)) as f32
                };
                let audio: Vec<f32> = (0..3750).map(sample).collect();
                loudness.process([&audio, &audio]);
                meter.process([&audio, &audio], loudness.last_power());
            }
            meter.report()
        };
        (0..seconds).map(measure).collect()
    }

    /// The speech without an end, with a linear interpolation.
    fn voice() -> impl Fn(f64) -> f64 {
        let speech = speech();
        move |time| {
            let position = time * f64::from(RATE);
            let sample = |n: usize| f64::from(speech[n % speech.len()]);
            let (n, part) = (position as usize, position.fract());
            sample(n) * (1.0 - part) + sample(n + 1) * part
        }
    }

    /// Some tones with a slow vibration, as the sound of an organ.
    fn music(time: f64) -> f64 {
        [
            131.0, 165.0, 196.0, 262.0, 330.0, 523.0, 784.0, 1175.0, 2093.0,
        ]
        .iter()
        .map(|f| (TAU * f * time + 2.0 * (TAU * 5.0 * time).sin()).sin())
        .sum::<f64>()
            / 9.0
    }

    #[test]
    fn background_decreases_the_clarity() {
        let voice = voice();
        let clarity = |level: f64| {
            let report = measure(12, |time| voice(time) + level * music(time));
            report[11].map_or(0.0, |x| x.clarity)
        };
        let values = [0.0, 0.1, 0.3, 0.8].map(clarity);
        println!("{values:?}");
        assert!(values[0] > 70.0 && values[3] < 50.0);
        assert!(values.is_sorted_by(|a, b| a > b));
    }

    #[test]
    fn results_need_speech() {
        let voice = voice();
        let report = measure(20, |time| {
            if time < 8.0 {
                voice(time)
            } else {
                0.5 * music(time)
            }
        });
        println!("{report:?}");
        assert!(report[0].is_none() && report[7].is_some());
        // The loudness is that of the speech, without the pauses.
        let loudness = report[7].unwrap().loudness;
        assert!((-25.0..-22.0).contains(&loudness), "{loudness}");
        // The values stay for some time, and then disappear.
        assert!(report[8].is_some() && report[12].is_none() && report[19].is_none());
    }
}
