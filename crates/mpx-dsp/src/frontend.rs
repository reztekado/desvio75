//! From receiver samples to the MPX signal.
//!
//! ```text
//! 2.4 MS/s I/Q -> frequency shift -> 1.2 MS/s wide I/Q -> channel filter -> 600 kS/s
//!              -> phase difference -> correction filter -> 300 kS/s MPX in Hz
//! ```

use crate::filter::LowPass;
use crate::fir::{Decimator, Fir, Interpolator};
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
    /// Corrects the frequency response of the filter in the RTL2832U chip. This is necessary for a
    /// large distance between the carrier and the center.
    pub correct_rtl_filter: bool,
}

impl Default for FrontEndConfig {
    fn default() -> Self {
        Self {
            carrier_offset: 300e3,
            bandwidth: 300e3,
            correct_rtl_filter: false,
        }
    }
}

impl FrontEndConfig {
    pub const MIN_BANDWIDTH: f64 = 50e3;
    pub const MAX_BANDWIDTH: f64 = 400e3;

    /// The channel must be in this distance from the center of the receiver signal.
    pub const RECEIVER_RANGE: f64 = 1000e3;

    /// Tells why the values cannot be used.
    pub fn check(&self) -> Result<(), String> {
        let (min, max) = (Self::MIN_BANDWIDTH / 1e3, Self::MAX_BANDWIDTH / 1e3);
        if !(min..=max).contains(&(self.bandwidth / 1e3)) {
            return Err(format!("the bandwidth must be from {min} to {max} kHz"));
        }
        let limit = (Self::RECEIVER_RANGE - self.bandwidth / 2.0) / 1e3;
        if !(-limit..=limit).contains(&(self.carrier_offset / 1e3)) {
            return Err(format!(
                "with this bandwidth, the frequency offset must be from -{limit} to {limit} kHz"
            ));
        }
        Ok(())
    }

    /// Taps of the channel filter at [`WIDE_RATE`].
    pub fn channel_taps(&self) -> Vec<f64> {
        LowPass {
            sample_rate: WIDE_RATE,
            pass: self.bandwidth / 2.0,
            stop: self.bandwidth / 2.0 + CHANNEL_TRANSITION,
            attenuation: ATTENUATION,
        }
        .design()
    }
}

impl FrontEndConfig {
    /// Loss at the carrier that the correction of the receiver filter removes, in dB.
    pub fn corrected_loss_db(&self) -> f64 {
        if self.correct_rtl_filter {
            -20.0 * rtl_filter_gain(self.carrier_offset).log10()
        } else {
            0.0
        }
    }
}

/// Gain of the filter in the RTL2832U chip. It operates at the clock frequency of 28.8 MHz, and the
/// driver sets these symmetrical coefficients (`fir_default` in `librtlsdr.c`).
pub fn rtl_filter_gain(frequency: f64) -> f64 {
    const HALF: [f64; 16] = [
        -54.0, -36.0, -41.0, -40.0, -32.0, -14.0, 14.0, 53.0, 101.0, 156.0, 215.0, 273.0, 327.0,
        372.0, 404.0, 421.0,
    ];
    const CLOCK: f64 = 28.8e6;
    let sum: f64 = HALF
        .iter()
        .rev()
        .enumerate()
        .map(|(n, tap)| tap * (TAU * frequency / CLOCK * (n as f64 + 0.5)).cos())
        .sum();
    sum / HALF.iter().sum::<f64>()
}

/// Taps that correct [`rtl_filter_gain`] at [`INPUT_RATE`].
fn rtl_correction_taps() -> Vec<f64> {
    LowPass {
        sample_rate: INPUT_RATE,
        pass: FrontEndConfig::RECEIVER_RANGE,
        stop: INPUT_RATE / 2.0,
        // This filter only corrects the response. Other filters give the attenuation.
        attenuation: 66.0,
    }
    .design_shaped(|f| 1.0 / rtl_filter_gain(f))
}

/// Changes receiver samples into the MPX signal.
#[derive(Clone, Debug)]
pub struct FrontEnd {
    kernels: Kernels,
    correction: Option<[Fir; 2]>,
    corrected: Vec<f32>,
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
        if let Err(error) = config.check() {
            panic!("{error}");
        }
        let wide = LowPass {
            sample_rate: INPUT_RATE,
            pass: WIDE_PASS,
            stop: WIDE_RATE - WIDE_PASS,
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
            correction: config.correct_rtl_filter.then(|| {
                let taps = rtl_correction_taps();
                [0, 1].map(|_| Fir::new(kernels, &taps))
            }),
            corrected: Vec::new(),
            mixer: Mixer::new(kernels, -config.carrier_offset, INPUT_RATE),
            wide_filter: pair(wide.design()),
            channel_filter: pair(config.channel_taps()),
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
        if let Some(filters) = &mut self.correction {
            for (filter, signal) in filters.iter_mut().zip(&mut self.input) {
                filter.process(signal, &mut self.corrected);
                std::mem::swap(signal, &mut self.corrected);
            }
        }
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
    Interpolator::for_band(kernels, MPX_RATE, MPX_BANDWIDTH + MPX_TRANSITION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::gain_at;

    #[test]
    fn correction_makes_the_receiver_flat() {
        let taps = rtl_correction_taps();
        let db = |gain: f64| 20.0 * gain.log10();
        // The error without the correction is important at a large offset.
        assert!(db(rtl_filter_gain(450e3) / rtl_filter_gain(750e3)) > 0.35);
        assert!((db(rtl_filter_gain(1.2e6)) + 3.0).abs() < 0.1);
        for khz in 0..=1000 {
            let f = f64::from(khz) * 1e3;
            let total = db(gain_at(&taps, f, INPUT_RATE) * rtl_filter_gain(f));
            assert!(total.abs() < 0.02, "{khz} kHz: {total} dB");
        }
    }

    #[test]
    fn wrong_values_are_rejected() {
        let check = |carrier_offset, bandwidth| {
            let config = FrontEndConfig {
                carrier_offset,
                bandwidth,
                ..Default::default()
            };
            config.check().is_ok()
        };
        assert!(check(600e3, 300e3) && check(-850e3, 300e3) && check(0.0, 50e3));
        assert!(!check(860e3, 300e3) && !check(0.0, 500e3) && !check(f64::NAN, 300e3));
    }
}
