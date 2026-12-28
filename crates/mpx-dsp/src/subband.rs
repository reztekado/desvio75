//! Receiver for one part of the MPX signal.

use crate::filter::LowPass;
use crate::fir::Decimator;
use crate::kernels::Kernels;
use crate::nco::Mixer;

const ATTENUATION: f64 = 90.0;

/// Specification of a [`Subband`]. All frequencies are in Hz.
#[derive(Clone, Copy, Debug)]
pub struct SubbandConfig {
    /// This frequency is at 0 Hz in the output.
    pub center: f64,
    /// Distance from the center to the end of the flat range.
    pub pass: f64,
    /// Distance from the center to the start of the range with full attenuation.
    pub stop: f64,
    /// Each stage divides the sample rate by two.
    pub stages: u32,
}

/// Moves a part of a real signal to 0 Hz, filters it and decreases the sample rate.
///
/// A component `a * sin(w t + p)` of the input becomes the complex value `a / 2 * exp(j (p - 90°))`.
#[derive(Clone, Debug)]
pub struct Subband {
    mixer: Mixer,
    stages: Vec<[Decimator; 2]>,
    buffers: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    rate: f64,
    /// Time of the first sample of `output`.
    time: f64,
}

impl Subband {
    pub fn new(kernels: Kernels, config: SubbandConfig, input_rate: f64) -> Self {
        let mut rate = input_rate;
        let mut delay = 0.0;
        let stages = (1..=config.stages)
            .map(|stage| {
                // Only the last stage makes the specified filter. The others prevent only that
                // unwanted signals get into the band when the rate decreases.
                let stop = if stage == config.stages {
                    config.stop
                } else {
                    rate / 2.0 - config.stop
                };
                let taps = LowPass {
                    sample_rate: rate,
                    pass: config.pass,
                    stop,
                    attenuation: ATTENUATION,
                }
                .design();
                delay += (taps.len() - 1) as f64 / 2.0 / rate;
                rate /= 2.0;
                [0, 1].map(|_| Decimator::new(kernels, &taps))
            })
            .collect();
        assert!(
            config.pass + config.stop <= rate,
            "the output rate is too low"
        );
        Self {
            mixer: Mixer::new(kernels, -config.center, input_rate),
            stages,
            buffers: Default::default(),
            output: Default::default(),
            rate,
            time: -delay,
        }
    }

    pub fn process(&mut self, input: &[f32]) {
        self.time += self.output[0].len() as f64 / self.rate;
        let [i, q] = &mut self.output;
        i.clear();
        i.extend_from_slice(input);
        q.clear();
        q.resize(input.len(), 0.0);
        self.mixer.process(i, q);
        for stage in &mut self.stages {
            std::mem::swap(&mut self.buffers, &mut self.output);
            for ((filter, input), output) in
                stage.iter_mut().zip(&self.buffers).zip(&mut self.output)
            {
                output.clear();
                filter.process(input, output);
            }
        }
    }

    /// Real and imaginary part of the samples from the last call of [`Self::process`].
    pub fn output(&self) -> [&[f32]; 2] {
        [&self.output[0], &self.output[1]]
    }

    /// Sample rate of the output.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Time of an output sample in seconds. The first input sample has the time 0. The delay of
    /// the filters is removed, thus the outputs of different sub-bands can be compared.
    pub fn time_of(&self, index: usize) -> f64 {
        self.time + index as f64 / self.rate
    }
}
