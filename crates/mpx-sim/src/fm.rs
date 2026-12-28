//! FM modulator that makes receiver samples.

use crate::mpx::{MpxConfig, MpxGenerator};
use crate::noise::Random;
use crate::oscillator::Oscillator;
use std::collections::VecDeque;
use std::f64::consts::TAU;

/// White noise that is added to the receiver signal.
#[derive(Clone, Copy, Debug)]
pub struct Noise {
    /// Ratio of the carrier power to the noise power in `bandwidth`, in dB.
    pub cnr: f64,
    pub bandwidth: f64,
    pub seed: u64,
}

/// Reflected signal that is received together with the direct signal.
#[derive(Clone, Copy, Debug)]
pub struct Echo {
    /// Delay in seconds. It is rounded to a full number of samples.
    pub delay: f64,
    /// Amplitude relative to the direct signal.
    pub amplitude: f64,
    /// Phase of the reflection at the carrier frequency, in degrees. The delay causes an
    /// additional phase that changes with the frequency.
    pub phase: f64,
}

/// Unwanted amplitude modulation by a sine wave.
#[derive(Clone, Copy, Debug)]
pub struct AmTone {
    pub frequency: f64,
    /// From 0 to 1.
    pub depth: f64,
}

#[derive(Clone, Debug)]
pub struct FmConfig {
    pub sample_rate: f64,
    /// Frequency of the carrier relative to the center of the receiver signal.
    pub carrier_offset: f64,
    /// Carrier level. 0 dBFS uses the full range of the converter.
    pub level_dbfs: f64,
    pub noise: Option<Noise>,
    pub echo: Option<Echo>,
    pub am: Option<AmTone>,
    pub mpx: MpxConfig,
}

#[derive(Clone, Debug)]
struct EchoSource {
    /// The last samples of the direct signal.
    history: VecDeque<[f64; 2]>,
    /// Complex factor of the echo.
    factor: [f64; 2],
}

#[derive(Clone, Debug)]
pub struct FmGenerator {
    mpx: MpxGenerator,
    /// MPX value at the current time.
    current: f64,
    /// Turns per sample.
    carrier_step: f64,
    /// Turns, from 0 to 1.
    phase: f64,
    sample_time: f64,
    amplitude: f64,
    noise_amplitude: f64,
    random: Random,
    echo: Option<EchoSource>,
    am: Option<(f64, Oscillator)>,
}

impl FmGenerator {
    pub fn new(config: &FmConfig) -> Self {
        let mut mpx = MpxGenerator::new(&config.mpx, 2.0 * config.sample_rate);
        let amplitude = 10f64.powf(config.level_dbfs / 20.0);
        // The noise power is divided between I and Q.
        let noise_amplitude = config.noise.map_or(0.0, |noise| {
            let ratio = 10f64.powf(-noise.cnr / 10.0) * config.sample_rate / noise.bandwidth;
            amplitude * (ratio / 2.0).sqrt()
        });
        Self {
            current: mpx.next_value(),
            mpx,
            carrier_step: config.carrier_offset / config.sample_rate,
            phase: 0.0,
            sample_time: 1.0 / config.sample_rate,
            amplitude,
            noise_amplitude,
            random: Random::new(config.noise.map_or(0, |noise| noise.seed)),
            echo: config.echo.map(|echo| {
                let delay = (echo.delay * config.sample_rate).round();
                // Removes the phase that the delay causes at the carrier frequency.
                let carrier = TAU * config.carrier_offset / config.sample_rate * delay;
                let (sin, cos) = (echo.phase.to_radians() + carrier).sin_cos();
                EchoSource {
                    history: vec![[0.0; 2]; delay as usize].into(),
                    factor: [echo.amplitude * cos, echo.amplitude * sin],
                }
            }),
            am: config.am.map(|am| {
                let oscillator = Oscillator::new(am.frequency, 0.0, config.sample_rate);
                (am.depth, oscillator)
            }),
        }
    }

    /// The next I/Q sample.
    pub fn next_sample(&mut self) -> [f64; 2] {
        let (sin, cos) = (TAU * self.phase).sin_cos();
        // Simpson's rule gives the integral of the deviation. At 100 kHz and 2.4 MS/s, its error
        // is less than 2 parts per million.
        let (middle, end) = (self.mpx.next_value(), self.mpx.next_value());
        let mean = (self.current + 4.0 * middle + end) / 6.0;
        self.current = end;
        let step = mean * self.sample_time + self.carrier_step;
        self.phase = (self.phase + step).rem_euclid(1.0);

        let mut sample = [cos, sin];
        if let Some((depth, oscillator)) = &mut self.am {
            let gain = 1.0 + *depth * oscillator.next_value();
            sample = sample.map(|x| x * gain);
        }
        if let Some(EchoSource { history, factor }) = &mut self.echo {
            history.push_back(sample);
            if let Some([x, y]) = history.pop_front() {
                sample[0] += x * factor[0] - y * factor[1];
                sample[1] += x * factor[1] + y * factor[0];
            }
        }
        sample = sample.map(|x| self.amplitude * x);
        if self.noise_amplitude > 0.0 {
            for (x, noise) in sample.iter_mut().zip(self.random.gaussian_pair()) {
                *x += self.noise_amplitude * noise;
            }
        }
        sample
    }

    /// Fills separate buffers with samples that have no quantization error.
    pub fn fill_iq(&mut self, i: &mut [f32], q: &mut [f32]) {
        for (i, q) in i.iter_mut().zip(q) {
            let [x, y] = self.next_sample();
            (*i, *q) = (x as f32, y as f32);
        }
    }

    /// Fills a buffer with interleaved unsigned 8-bit samples, as from an RTL-SDR.
    pub fn fill_u8(&mut self, output: &mut [u8]) {
        for pair in output.as_chunks_mut::<2>().0 {
            // The conversion to u8 also limits the value, as a converter does.
            *pair = self
                .next_sample()
                .map(|x| (x * 127.5 + 127.5).round() as u8);
        }
    }

    /// Fills a buffer with interleaved signed 8-bit samples, as for a HackRF.
    pub fn fill_i8(&mut self, output: &mut [u8]) {
        for pair in output.as_chunks_mut::<2>().0 {
            *pair = self.next_sample().map(|x| (x * 127.0).round() as i8 as u8);
        }
    }
}
