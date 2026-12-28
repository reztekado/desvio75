//! Sends test signals through the full receiver path and compares the results.

use crate::fm::{AmTone, Echo, FmConfig, FmGenerator, Noise};
use crate::mpx::MpxConfig;
use mpx_dsp::frontend::{INPUT_RATE, MPX_RATE, peak_interpolator};
use mpx_dsp::{FrontEnd, FrontEndConfig, Kernels};

/// Deviation of the reference tone for the MPX power in ITU-R BS.412.
const POWER_REFERENCE: f64 = 19e3;
/// Time that the filters need before the results are valid.
const SETTLING_TIME: f64 = 0.01;

/// How the receiver samples are made.
#[derive(Clone, Copy, Debug)]
pub struct Receiver {
    /// 8-bit samples as from an RTL-SDR. If false, the samples have no quantization error.
    pub eight_bit: bool,
    pub level_dbfs: f64,
    pub noise: Option<Noise>,
    pub echo: Option<Echo>,
    pub am: Option<AmTone>,
    pub front_end: FrontEndConfig,
}

impl Receiver {
    /// A receiver without errors.
    pub fn ideal() -> Self {
        Self {
            eight_bit: false,
            level_dbfs: 0.0,
            noise: None,
            echo: None,
            am: None,
            front_end: FrontEndConfig::default(),
        }
    }

    /// An RTL-SDR with a strong and clean signal.
    pub fn rtl_sdr() -> Self {
        Self {
            eight_bit: true,
            level_dbfs: -3.0,
            ..Self::ideal()
        }
    }

    /// Calls `receive` with blocks of the receiver samples.
    pub fn play(&self, mpx: &MpxConfig, seconds: f64, mut receive: impl FnMut(Samples)) {
        const BLOCK: usize = 16_384;
        let mut generator = FmGenerator::new(&FmConfig {
            sample_rate: INPUT_RATE,
            carrier_offset: self.front_end.carrier_offset,
            level_dbfs: self.level_dbfs,
            noise: self.noise,
            echo: self.echo,
            am: self.am,
            mpx: mpx.clone(),
        });
        let blocks = (seconds * INPUT_RATE / BLOCK as f64).ceil() as usize;
        let mut bytes = vec![0; 2 * BLOCK];
        let (mut i, mut q) = (vec![0.0; BLOCK], vec![0.0; BLOCK]);
        for _ in 0..blocks {
            if self.eight_bit {
                generator.fill_u8(&mut bytes);
                receive(Samples::Bytes(&bytes));
            } else {
                generator.fill_iq(&mut i, &mut q);
                receive(Samples::Iq([&i, &q]));
            }
        }
    }

    /// The MPX signal after the receiver, in Hz at [`MPX_RATE`].
    pub fn receive(&self, mpx: &MpxConfig, kernels: Kernels, seconds: f64) -> Vec<f32> {
        let mut front_end = FrontEnd::new(kernels, self.front_end);
        let mut output = Vec::new();
        self.play(mpx, seconds + SETTLING_TIME, |samples| match samples {
            Samples::Bytes(bytes) => front_end.process_u8(bytes, &mut output),
            Samples::Iq(iq) => front_end.process_iq(iq, &mut output),
        });
        output.drain(..(SETTLING_TIME * MPX_RATE) as usize);
        output.truncate((seconds * MPX_RATE).round() as usize);
        output
    }
}

/// A block of receiver samples.
#[derive(Clone, Copy, Debug)]
pub enum Samples<'a> {
    /// Interleaved unsigned 8-bit samples.
    Bytes(&'a [u8]),
    /// Separate I and Q samples from -1 to +1.
    Iq([&'a [f32]; 2]),
}

/// Basic results of an MPX signal. All deviations are in Hz.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    /// Mean frequency. This is the carrier offset.
    pub mean: f64,
    pub positive_peak: f64,
    pub negative_peak: f64,
    /// Power relative to a sine wave with a deviation of 19 kHz, in dB.
    pub power_dbr: f64,
}

impl Reading {
    pub fn new(mpx: &[f32], kernels: Kernels) -> Self {
        let stats = kernels.stats(mpx);
        let count = mpx.len() as f64;
        let mean = stats.sum / count;
        let variance = (stats.sum_squares / count - mean * mean).max(0.0);

        let mut fine = Vec::new();
        peak_interpolator(kernels).process(mpx, &mut fine);
        // The interpolator starts with an empty buffer, which causes a transient.
        let [min, max] = kernels.curve_range(&fine[fine.len() / 100..]);
        Self {
            mean,
            positive_peak: f64::from(max) - mean,
            negative_peak: mean - f64::from(min),
            power_dbr: 10.0 * (2.0 * variance / POWER_REFERENCE.powi(2)).log10(),
        }
    }

    pub fn peak(&self) -> f64 {
        self.positive_peak.max(self.negative_peak)
    }
}
