//! Subcarriers with frequency modulation (SCA).

use crate::BLOCKS_PER_SECOND;
use crate::window::Window;
use mpx_dsp::filter::LowPass;
use mpx_dsp::fir::Fir;
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::{Kernels, Subband, SubbandConfig};
use serde::Serialize;
use std::f64::consts::{PI, TAU};

#[derive(Clone, Copy, Debug)]
pub struct ScaConfig {
    /// From 41 kHz to 92 kHz.
    pub frequency: f64,
    /// Distance from the subcarrier to the end of the filter, from 1 kHz to 16 kHz.
    pub half_bandwidth: f64,
    /// Highest audio frequency, from 1 kHz to 8 kHz.
    pub audio_bandwidth: f64,
}

impl Default for ScaConfig {
    fn default() -> Self {
        Self {
            frequency: 67e3,
            // A wider filter would also receive a part of the RDS signal.
            half_bandwidth: 7.5e3,
            audio_bandwidth: 5e3,
        }
    }
}

impl ScaConfig {
    pub fn is_valid(&self) -> bool {
        (41e3..=92e3).contains(&self.frequency)
            && (1e3..=16e3).contains(&self.half_bandwidth)
            && (1e3..=8e3).contains(&self.audio_bandwidth)
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct ScaReport {
    /// Nominal frequency of the subcarrier.
    pub frequency: f64,
    /// Deviation of the main carrier that the subcarrier causes.
    pub injection: f64,
    /// Difference between the measured and the nominal frequency.
    pub offset: f64,
    /// Peak deviation of the subcarrier.
    pub modulation: f64,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    amplitude: f64,
    offset: f64,
    low: f64,
    high: f64,
}

#[derive(Clone, Debug)]
pub struct ScaMeter {
    config: ScaConfig,
    kernels: Kernels,
    band: Subband,
    /// Starts with the last sample of the previous block.
    samples: [Vec<f32>; 2],
    frequency: Vec<f32>,
    filter: Fir,
    audio: Vec<f32>,
    magnitude: Vec<f32>,
    blocks: Window<Block>,
}

impl ScaMeter {
    pub fn new(kernels: Kernels, config: ScaConfig) -> Self {
        assert!(config.is_valid(), "SCA settings are out of range");
        let band = Subband::new(
            kernels,
            SubbandConfig {
                center: config.frequency,
                pass: config.half_bandwidth,
                stop: config.half_bandwidth + 1.5e3,
                stages: 2,
            },
            MPX_RATE,
        );
        let rate = band.rate();
        // Also corrects the loss of the phase-difference demodulator.
        let taps = LowPass {
            sample_rate: rate,
            pass: config.audio_bandwidth,
            stop: config.audio_bandwidth + 2e3,
            attenuation: 80.0,
        }
        .design_shaped(|f| {
            let x = PI * f / rate;
            if x == 0.0 { 1.0 } else { x / x.sin() }
        });
        Self {
            config,
            kernels,
            band,
            samples: [vec![0.0], vec![0.0]],
            frequency: Vec::new(),
            filter: Fir::new(kernels, &taps),
            audio: Vec::new(),
            magnitude: Vec::new(),
            blocks: Window::new(BLOCKS_PER_SECOND),
        }
    }

    pub fn process(&mut self, mpx: &[f32]) {
        self.band.process(mpx);
        let count = self.band.output()[0].len();
        for (samples, new) in self.samples.iter_mut().zip(self.band.output()) {
            samples.drain(..samples.len() - 1);
            samples.extend_from_slice(new);
        }
        let [i, q] = &self.samples;
        self.frequency.resize(count, 0.0);
        self.magnitude.resize(count, 0.0);
        let gain = (self.band.rate() / TAU) as f32;
        self.kernels.discriminate(i, q, gain, &mut self.frequency);
        self.kernels
            .magnitude(&i[1..], &q[1..], &mut self.magnitude);
        self.filter.process(&self.frequency, &mut self.audio);
        let mean = |x: &[f32]| self.kernels.stats(x).sum / count as f64;
        let [low, high] = self.kernels.curve_range(&self.audio).map(f64::from);
        self.blocks.push(Block {
            amplitude: 2.0 * mean(&self.magnitude),
            offset: mean(&self.audio),
            low,
            high,
        });
    }

    pub fn report(&self) -> ScaReport {
        let offset = self.blocks.mean_of(|b| b.offset).unwrap_or(0.0);
        ScaReport {
            frequency: self.config.frequency,
            injection: self.blocks.mean_of(|b| b.amplitude).unwrap_or(0.0),
            offset,
            modulation: self
                .blocks
                .max_of(|b| (b.high - offset).max(offset - b.low))
                .unwrap_or(0.0),
        }
    }
}
