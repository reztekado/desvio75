//! Stereo decoder and the levels of the audio channels.

use crate::pilot::PhaseModel;
use crate::window::Window;
use crate::{BLOCKS_PER_SECOND, FULL_DEVIATION, rms_to_db};
use mpx_dsp::filter::{LowPass, gain_at};
use mpx_dsp::fir::{Fir, Interpolator};
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::{Kernels, Subband, SubbandConfig};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, TAU};

const AUDIO_BANDWIDTH: f64 = 15e3;
const SUBCARRIER: f64 = 38e3;
/// Window of the level bars, 600 ms. A VU meter needs a similar time to show a change.
const BAR_BLOCKS: usize = BLOCKS_PER_SECOND * 6 / 10;
/// Decrease of the peak in dB per second: 20 dB in 1.7 s, as in IEC 60268-18.
const PEAK_DECAY: f64 = 20.0 / 1.7;

/// Time constant of the de-emphasis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Deemphasis {
    /// Europe and most other countries.
    Us50,
    /// America and South Korea.
    #[default]
    Us75,
}

impl Deemphasis {
    pub fn time_constant(self) -> f64 {
        match self {
            Self::Us50 => 50e-6,
            Self::Us75 => 75e-6,
        }
    }

    /// Filter with the amplitude response of the analog filter, for signals to `pass`.
    pub(crate) fn taps(self, sample_rate: f64, pass: f64) -> Vec<f64> {
        let filter = LowPass {
            sample_rate,
            pass,
            stop: pass * 1.1,
            attenuation: 90.0,
        };
        let shape = |f: f64| 1.0 / (1.0 + (TAU * f * self.time_constant()).powi(2)).sqrt();
        // The limited length of the filter makes the curve a little too smooth. The second
        // design corrects this error.
        let first = filter.design_shaped(shape);
        filter.design_shaped(|f| {
            let measured = f.min(pass);
            shape(f) * shape(measured) / gain_at(&first, measured, sample_rate)
        })
    }
}

/// Levels of one audio channel during the last second.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct LevelReport {
    /// Peak deviation, without de-emphasis.
    pub peak: f64,
    /// RMS level in dB relative to a sine wave with 75 kHz deviation, without de-emphasis.
    pub rms_db: f64,
    /// RMS level with de-emphasis.
    pub rms_deemphasized_db: f64,
    /// RMS level of the last 600 ms with de-emphasis, for level bars.
    pub bar_db: f64,
    /// Peak with de-emphasis in dB relative to 75 kHz, with an instant rise and a slow decrease.
    pub peak_deemphasized_db: f64,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct StereoReport {
    pub left: LevelReport,
    pub right: LevelReport,
    /// (L+R)/2: deviation that the main channel causes.
    pub sum: LevelReport,
    /// (L-R)/2: deviation that the stereo channel causes.
    pub difference: LevelReport,
    /// Level of the lower one of L and R relative to the higher one, in dB. This is the
    /// separation only if the station sends a test signal in one channel.
    pub separation_db: f64,
    /// Level of the lower one of L+R and L-R relative to the higher one, in dB.
    pub crosstalk_db: f64,
    /// Correlation of L and R, from -1 to +1. `None` if there is no audio.
    pub correlation: Option<f64>,
    /// Phase of the 38 kHz subcarrier relative to the second harmonic of the pilot. `None` if
    /// there is not sufficient stereo audio.
    pub subcarrier_phase: Option<f64>,
    /// Level of the remaining 38 kHz subcarrier in dB relative to 75 kHz deviation.
    pub subcarrier_db: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Level {
    peak: f64,
    square: f64,
    square_deemphasized: f64,
    peak_deemphasized: f64,
}

/// Measures one audio channel.
#[derive(Clone, Debug)]
struct Channel {
    kernels: Kernels,
    samples: Vec<f32>,
    interpolator: Interpolator,
    fine: Vec<f32>,
    deemphasis: Fir,
    deemphasized: Vec<f32>,
    /// Peak with de-emphasis, which decreases slowly.
    held: f64,
}

impl Channel {
    fn new(kernels: Kernels, deemphasis: &[f64], rate: f64) -> Self {
        Self {
            kernels,
            samples: Vec::new(),
            interpolator: Interpolator::for_band(kernels, rate, AUDIO_BANDWIDTH * 1.3),
            fine: Vec::new(),
            deemphasis: Fir::new(kernels, deemphasis),
            deemphasized: Vec::new(),
            held: 0.0,
        }
    }

    fn measure(&mut self) -> Level {
        self.interpolator.process(&self.samples, &mut self.fine);
        self.deemphasis
            .process(&self.samples, &mut self.deemphasized);
        let peak = |samples: &[f32]| {
            let [low, high] = self.kernels.curve_range(samples).map(f64::from);
            high.max(-low)
        };
        let decay = 10f64.powf(-PEAK_DECAY / BLOCKS_PER_SECOND as f64 / 20.0);
        self.held = peak(&self.deemphasized).max(self.held * decay);
        let mean_square = |x: &[f32]| self.kernels.stats(x).sum_squares / x.len().max(1) as f64;
        Level {
            peak: peak(&self.fine),
            square: mean_square(&self.samples),
            square_deemphasized: mean_square(&self.deemphasized),
            peak_deemphasized: self.held,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Block {
    /// L, R, (L+R)/2 and (L-R)/2.
    levels: [Level; 4],
    /// Mean value of L * R.
    product: f64,
    /// Mean value of the complex 38 kHz sub-band and of its square.
    carrier: [f64; 2],
    carrier_square: [f64; 2],
}

/// Gives (L+R)/2 and (L-R)/2 from the MPX signal.
#[derive(Clone, Debug)]
pub(crate) struct StereoDecoder {
    main: Subband,
    stereo: Subband,
}

impl StereoDecoder {
    pub fn new(kernels: Kernels, pass: f64, stop: f64) -> Self {
        let band = |center| {
            let config = SubbandConfig {
                center,
                pass,
                stop,
                stages: 2,
            };
            Subband::new(kernels, config, MPX_RATE)
        };
        Self {
            main: band(0.0),
            stereo: band(SUBCARRIER),
        }
    }

    pub fn rate(&self) -> f64 {
        self.main.rate()
    }

    /// Gives (L+R)/2, (L-R)/2 and the 38 kHz signal with a phase error of 90° for each sample.
    /// Without a pilot, L and R are equal, as in a radio. `start` is the time of the first sample
    /// of this decoder on the time axis of the pilot, and must be a multiple of the block time.
    /// Then the oscillators of the pilot and of this decoder agree.
    pub fn process(
        &mut self,
        mpx: &[f32],
        pilot: Option<PhaseModel>,
        start: f64,
        mut output: impl FnMut(f64, f64, f64),
    ) {
        self.main.process(mpx);
        self.stereo.process(mpx);
        let [i, q] = self.stereo.output();
        for (n, &sum) in self.main.output()[0].iter().enumerate() {
            let [difference, quadrature] = pilot.map_or([0.0; 2], |pilot| {
                // The pilot is sin(p) and the subcarrier is sin(2 p). The sub-bands show each
                // sine wave with a phase of -90 degrees.
                let time = start + self.stereo.time_of(n);
                let (sin, cos) = (2.0 * pilot.angle_at(time) + FRAC_PI_2).sin_cos();
                let (i, q) = (2.0 * f64::from(i[n]), 2.0 * f64::from(q[n]));
                [i * cos + q * sin, q * cos - i * sin]
            });
            output(f64::from(sum), difference, quadrature);
        }
    }
}

#[derive(Clone, Debug)]
pub struct StereoMeter {
    decoder: StereoDecoder,
    channels: [Channel; 4],
    quadrature: Vec<f32>,
    blocks: Window<Block>,
}

impl StereoMeter {
    pub fn new(kernels: Kernels, deemphasis: Deemphasis) -> Self {
        let decoder = StereoDecoder::new(kernels, AUDIO_BANDWIDTH, 18.9e3);
        let rate = decoder.rate();
        let taps = deemphasis.taps(rate, AUDIO_BANDWIDTH);
        Self {
            decoder,
            channels: std::array::from_fn(|_| Channel::new(kernels, &taps, rate)),
            quadrature: Vec::new(),
            blocks: Window::new(BLOCKS_PER_SECOND),
        }
    }

    pub fn process(&mut self, mpx: &[f32], pilot: Option<PhaseModel>) {
        for channel in &mut self.channels {
            channel.samples.clear();
        }
        self.quadrature.clear();

        let mut carrier = [0.0; 2];
        let mut carrier_square = [0.0; 2];
        let mut product = 0.0;
        let channels = &mut self.channels;
        let samples = &mut self.quadrature;
        self.decoder.process(mpx, pilot, 0.0, |m, s, quadrature| {
            samples.push(quadrature as f32);
            carrier[0] += s;
            carrier[1] += quadrature;
            carrier_square[0] += s * s - quadrature * quadrature;
            carrier_square[1] += 2.0 * s * quadrature;
            let (left, right) = (m + s, m - s);
            product += left * right;
            for (channel, value) in channels.iter_mut().zip([left, right, m, s]) {
                channel.samples.push(value as f32);
            }
        });
        let count = self.channels[0].samples.len();
        let mean = |x: f64| x / count as f64;
        self.blocks.push(Block {
            levels: self.channels.each_mut().map(Channel::measure),
            product: mean(product),
            carrier: carrier.map(mean),
            carrier_square: carrier_square.map(mean),
        });
    }

    /// L and R of the last block with de-emphasis.
    pub fn audio(&self) -> [&[f32]; 2] {
        let [left, right, ..] = &self.channels;
        [&left.deemphasized, &right.deemphasized]
    }

    /// L, R, (L+R)/2 and (L-R)/2 of the last block without de-emphasis.
    pub fn channels(&self) -> [&[f32]; 4] {
        self.channels.each_ref().map(|channel| &channel.samples[..])
    }

    /// The 38 kHz signal of the last block with a phase error of 90°. It is zero if the phase of the
    /// subcarrier is correct.
    pub fn quadrature(&self) -> &[f32] {
        &self.quadrature
    }

    /// Sample rate of the audio signals.
    pub fn audio_rate(&self) -> f64 {
        self.decoder.rate()
    }

    pub fn report(&self) -> StereoReport {
        let mean = |value: &dyn Fn(Block) -> f64| self.blocks.mean_of(value).unwrap_or(0.0);
        let square = |channel: usize| mean(&|b| b.levels[channel].square);
        let levels = |channel: usize| self.blocks.iter().rev().map(move |b| b.levels[channel]);
        let bar = |channel: usize| {
            let last = levels(channel).take(BAR_BLOCKS);
            let sum: f64 = last.map(|level| level.square_deemphasized).sum();
            rms_to_db((sum / BAR_BLOCKS as f64).sqrt())
        };
        let held = |channel: usize| {
            let peak = levels(channel).next().map_or(0.0, |l| l.peak_deemphasized);
            20.0 * (peak / FULL_DEVIATION).log10()
        };
        let level = |channel: usize| LevelReport {
            peak: self
                .blocks
                .max_of(|b| b.levels[channel].peak)
                .unwrap_or(0.0),
            rms_db: rms_to_db(square(channel).sqrt()),
            rms_deemphasized_db: rms_to_db(mean(&|b| b.levels[channel].square_deemphasized).sqrt()),
            bar_db: bar(channel),
            peak_deemphasized_db: held(channel),
        };
        // The lower level relative to the higher level.
        let ratio = |a: f64, b: f64| 10.0 * (a.min(b) / a.max(b)).log10();

        let audio_power = (square(0) * square(1)).sqrt();
        let [re, im] = [0, 1].map(|n| mean(&|b| b.carrier_square[n]));
        // The square of the sub-band has a stable direction only if there is a stereo signal.
        let strength = re.hypot(im);
        let carrier = [0, 1].map(|n| mean(&|b| b.carrier[n]));
        StereoReport {
            left: level(0),
            right: level(1),
            sum: level(2),
            difference: level(3),
            separation_db: ratio(square(0), square(1)),
            crosstalk_db: ratio(square(2), square(3)),
            correlation: (audio_power > 100.0).then(|| mean(&|b| b.product) / audio_power),
            subcarrier_phase: (strength > 500f64.powi(2)).then(|| im.atan2(re).to_degrees() / 2.0),
            subcarrier_db: rms_to_db(carrier[0].hypot(carrier[1]) / 2f64.sqrt()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;

    #[test]
    fn level_bars_have_the_correct_ballistics() {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut meter = StereoMeter::new(kernels, Deemphasis::Us75);
        // A mono signal of 400 Hz. The de-emphasis decreases it by 0.15 dB.
        let mut play = |blocks: usize, deviation: f64| {
            for _ in 0..blocks {
                let sample = |n: i32| (TAU * 400.0 * f64::from(n) / MPX_RATE).sin();
                let mpx: Vec<f32> = (0..15_000)
                    .map(|n| (deviation * sample(n)) as f32)
                    .collect();
                meter.process(&mpx, None);
            }
            meter.report().left
        };
        let near = |value: f64, expected: f64| {
            assert!((value - expected).abs() < 0.1, "{value} is not {expected}");
        };
        let steady = play(40, 37.5e3);
        near(steady.bar_db, -6.17);
        near(steady.peak_deemphasized_db, -6.17);
        // After 300 ms without a signal, the half of the window is empty.
        let half = play(6, 0.0);
        near(half.bar_db, -6.17 - 3.01);
        // The first of these blocks has the end of the tone, because the filters have a delay.
        near(half.peak_deemphasized_db, -6.17 - 20.0 / 1.7 * 0.25);
        assert!(play(7, 0.0).bar_db < -60.0);
        // The peak rises immediately, and the bar needs 600 ms.
        let start = play(2, 75e3);
        near(start.peak_deemphasized_db, -0.15);
        assert!(start.bar_db < -7.0);
        near(play(11, 75e3).bar_db, -0.15);
    }
}
