//! FM modulator that makes receiver samples.

use crate::mpx::{MpxConfig, MpxGenerator};
use crate::noise::Random;
use std::f64::consts::TAU;

/// White noise that is added to the receiver signal.
#[derive(Clone, Copy, Debug)]
pub struct Noise {
    /// Ratio of the carrier power to the noise power in `bandwidth`, in dB.
    pub cnr: f64,
    pub bandwidth: f64,
    pub seed: u64,
}

#[derive(Clone, Debug)]
pub struct FmConfig {
    pub sample_rate: f64,
    /// Frequency of the carrier relative to the center of the receiver signal.
    pub carrier_offset: f64,
    /// Carrier level. 0 dBFS uses the full range of the converter.
    pub level_dbfs: f64,
    pub noise: Option<Noise>,
    pub mpx: MpxConfig,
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

        let mut sample = [self.amplitude * cos, self.amplitude * sin];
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
