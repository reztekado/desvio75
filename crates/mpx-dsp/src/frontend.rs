//! From receiver samples to the MPX signal.
//!
//! ```text
//! 2.4 MS/s I/Q -> frequency shift -> 1.2 MS/s wide I/Q -> channel filter -> 600 kS/s
//!              -> phase difference -> correction filter -> 300 kS/s MPX in Hz
//! ```

use crate::filter::LowPass;
use crate::fir::{Decimator, Interpolator};
use crate::kernels::Kernels;
use crate::nco::Mixer;
use std::f64::consts::{PI, TAU};

/// Sample rate of the receiver.
pub const INPUT_RATE: f64 = 2.4e6;
/// Sample rate of the wide signal. ITU-R SM.1268 needs 1 MS/s or more for reflections.
pub const WIDE_RATE: f64 = INPUT_RATE / 2.0;
/// Sample rate of the FM demodulator.
pub const CHANNEL_RATE: f64 = WIDE_RATE / 2.0;
/// Sample rate of the MPX signal.
pub const MPX_RATE: f64 = CHANNEL_RATE / 2.0;
/// Highest frequency of the MPX signal that is measured with full accuracy.
pub const MPX_BANDWIDTH: f64 = 100e3;

/// End of the flat range of the wide signal.
const WIDE_PASS: f64 = 300e3;
const CHANNEL_TRANSITION: f64 = 50e3;
const MPX_TRANSITION: f64 = 20e3;
const ATTENUATION: f64 = 90.0;

#[derive(Clone, Copy, Debug)]
pub struct FrontEndConfig {
    /// Frequency of the carrier in the receiver signal. A value that is not zero keeps the DC
    /// error of the receiver out of the channel.
    pub carrier_offset: f64,
    /// Width of the flat range of the channel filter. A narrow filter decreases the peaks: at
    /// 250 kHz, a fully modulated stereo signal reads up to 0.7% of 75 kHz too low. At 300 kHz,
    /// the error is 0.1% or less. Use a lower value only if there is a strong adjacent station.
    pub bandwidth: f64,
}

impl Default for FrontEndConfig {
    fn default() -> Self {
        Self {
            carrier_offset: 300e3,
            bandwidth: 300e3,
        }
    }
}

impl FrontEndConfig {
    pub const MIN_BANDWIDTH: f64 = 50e3;
    pub const MAX_BANDWIDTH: f64 = 400e3;
}

/// Changes receiver samples into the MPX signal.
#[derive(Clone, Debug)]
pub struct FrontEnd {
    kernels: Kernels,
    mixer: Mixer,
    wide_filter: [Decimator; 2],
    channel_filter: [Decimator; 2],
    mpx_filter: Decimator,
    input: [Vec<f32>; 2],
    wide: [Vec<f32>; 2],
    /// Starts with the last sample of the previous block.
    channel: [Vec<f32>; 2],
    frequency: Vec<f32>,
}

impl FrontEnd {
    pub fn new(kernels: Kernels, config: FrontEndConfig) -> Self {
        assert!(
            (FrontEndConfig::MIN_BANDWIDTH..=FrontEndConfig::MAX_BANDWIDTH)
                .contains(&config.bandwidth),
            "channel bandwidth is out of range"
        );
        let wide = LowPass {
            sample_rate: INPUT_RATE,
            pass: WIDE_PASS,
            stop: WIDE_RATE - WIDE_PASS,
            attenuation: ATTENUATION,
        };
        let channel = LowPass {
            sample_rate: WIDE_RATE,
            pass: config.bandwidth / 2.0,
            stop: config.bandwidth / 2.0 + CHANNEL_TRANSITION,
            attenuation: ATTENUATION,
        };
        let mpx = LowPass {
            sample_rate: CHANNEL_RATE,
            pass: MPX_BANDWIDTH,
            stop: MPX_BANDWIDTH + MPX_TRANSITION,
            attenuation: ATTENUATION,
        };
        // A phase difference is the mean frequency during one sample. This decreases high
        // frequencies by sin(x)/x, and the filter increases them by the same quantity.
        let correction = |f: f64| {
            let x = PI * f / CHANNEL_RATE;
            if x == 0.0 { 1.0 } else { x / x.sin() }
        };
        let pair = |taps: Vec<f64>| [0, 1].map(|_| Decimator::new(kernels, &taps));
        Self {
            kernels,
            mixer: Mixer::new(kernels, -config.carrier_offset, INPUT_RATE),
            wide_filter: pair(wide.design()),
            channel_filter: pair(channel.design()),
            mpx_filter: Decimator::new(kernels, &mpx.design_shaped(correction)),
            input: Default::default(),
            wide: Default::default(),
            channel: [vec![0.0], vec![0.0]],
            frequency: Vec::new(),
        }
    }

    /// Processes interleaved 8-bit receiver samples. Adds the MPX signal, in Hz of deviation,
    /// to the end of `mpx`.
    pub fn process_u8(&mut self, input: &[u8], mpx: &mut Vec<f32>) {
        let [i, q] = &mut self.input;
        i.resize(input.len() / 2, 0.0);
        q.resize(input.len() / 2, 0.0);
        self.kernels.convert_u8(input, i, q);
        self.run(mpx);
    }

    /// Processes samples from -1 to +1.
    pub fn process_iq(&mut self, input: [&[f32]; 2], mpx: &mut Vec<f32>) {
        for (buffer, input) in self.input.iter_mut().zip(input) {
            buffer.clear();
            buffer.extend_from_slice(input);
        }
        self.run(mpx);
    }

    /// The wide I/Q signal of the last block, at [`WIDE_RATE`], with the carrier at 0 Hz.
    pub fn wide(&self) -> [&[f32]; 2] {
        [&self.wide[0], &self.wide[1]]
    }

    fn run(&mut self, mpx: &mut Vec<f32>) {
        let [i, q] = &mut self.input;
        self.mixer.process(i, q);
        for n in 0..2 {
            self.wide[n].clear();
            self.wide_filter[n].process(&self.input[n], &mut self.wide[n]);
            self.channel_filter[n].process(&self.wide[n], &mut self.channel[n]);
        }
        let last = self.channel[0].len() - 1;
        self.frequency.resize(last, 0.0);
        let hz_per_radian = (CHANNEL_RATE / TAU) as f32;
        let [i, q] = &mut self.channel;
        self.kernels
            .discriminate(i, q, hz_per_radian, &mut self.frequency);
        i.drain(..last);
        q.drain(..last);
        self.mpx_filter.process(&self.frequency, mpx);
    }
}

/// Interpolator for the detection of the true peaks of the MPX signal.
pub fn peak_interpolator(kernels: Kernels) -> Interpolator {
    let taps = LowPass {
        sample_rate: MPX_RATE * Interpolator::FACTOR as f64,
        pass: MPX_BANDWIDTH + MPX_TRANSITION,
        stop: MPX_RATE - MPX_BANDWIDTH - MPX_TRANSITION,
        attenuation: ATTENUATION,
    }
    .design();
    Interpolator::new(kernels, &taps)
}
