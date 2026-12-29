//! Control of a receiver.

use crate::Error;
use crate::level::AdcMeter;
use mpx_dsp::frontend::INPUT_RATE;
use mpx_rtlsdr::{BLOCK_LEN, Device, DeviceInfo, LinkReport};

/// A receiver with a sample rate of 2.4 MS/s.
pub trait Tuner {
    /// Sets the frequency in Hz at the center of the receiver signal. Gives the real frequency,
    /// which can be different by some hundred hertz.
    fn set_center(&mut self, frequency: f64) -> Result<f64, Error>;

    /// Nominal gains in dB, from the lowest to the highest.
    fn gains(&self) -> &[f64];

    /// Selects one of the values of [`Self::gains`].
    fn set_gain(&mut self, index: usize) -> Result<(), Error>;

    /// The next block of interleaved 8-bit I/Q samples.
    fn read(&mut self) -> Result<Vec<u8>, Error>;

    /// Removes the samples that the receiver made before the last change of its settings.
    fn settle(&mut self) -> Result<(), Error>;

    /// Error of the receiver clock in parts per million. The next call of [`Self::set_center`]
    /// uses it.
    fn set_clock_error(&mut self, ppm: f64);

    /// Duration of the samples that were lost, in seconds.
    fn lost_seconds(&self) -> f64 {
        0.0
    }

    /// Sends a counter instead of the signal. [`crate::ConnectionTest`] uses it.
    fn set_test_mode(&mut self, _on: bool) -> Result<(), Error> {
        Err("this receiver has no test mode".into())
    }

    /// Quality of the USB connection. `None` for a simulated receiver.
    fn link(&self) -> Option<LinkReport> {
        None
    }

    /// Starts the measurement of the USB connection again.
    fn reset_link(&mut self) {}

    /// Tells a simulated receiver which signal the user must connect during a calibration. This
    /// has no effect on a real receiver.
    fn simulate_generator(&mut self, _frequency: f64, _input_dbuv: f64) {}
}

const _: () = assert!(mpx_rtlsdr::SAMPLE_RATE as f64 == INPUT_RATE);

/// RTL-SDR dongle.
#[derive(Debug)]
pub struct RtlSdr {
    device: Device,
    gains: Vec<f64>,
    /// Error of the clock in parts per million.
    ppm: f64,
}

impl RtlSdr {
    /// Blocks that can contain old samples: the block that the USB driver fills, and the
    /// samples in the dongle. The others give the tuner time for the change.
    const SETTLING_BLOCKS: usize = 4;

    pub fn open(info: &DeviceInfo) -> Result<Self, Error> {
        const START_FREQUENCY: u32 = 100_000_000;
        let device = Device::open(info.index, START_FREQUENCY)?;
        let gains = device
            .gains()
            .iter()
            .map(|&g| f64::from(g) / 10.0)
            .collect();
        Ok(Self {
            device,
            gains,
            ppm: 0.0,
        })
    }

    /// Supplies 4.5 V to the antenna connector, for an antenna amplifier.
    pub fn set_bias_tee(&mut self, on: bool) -> Result<(), Error> {
        Ok(self.device.set_bias_tee(on)?)
    }
}

impl Tuner for RtlSdr {
    fn set_center(&mut self, frequency: f64) -> Result<f64, Error> {
        // With a clock that is too fast, the tuner receives a frequency that is too high.
        let frequency = corrected_frequency(frequency, self.ppm);
        let real = self.device.set_frequency(frequency.round() as u32)?;
        Ok(real * (1.0 + self.ppm * 1e-6))
    }

    fn gains(&self) -> &[f64] {
        &self.gains
    }

    fn set_gain(&mut self, index: usize) -> Result<(), Error> {
        let gain = (self.gains[index] * 10.0).round() as i32;
        Ok(self.device.set_gain(gain)?)
    }

    fn read(&mut self) -> Result<Vec<u8>, Error> {
        Ok(self.device.read()?)
    }

    fn settle(&mut self) -> Result<(), Error> {
        self.device.discard_waiting();
        for _ in 0..Self::SETTLING_BLOCKS {
            self.device.read()?;
        }
        Ok(())
    }

    fn set_clock_error(&mut self, ppm: f64) {
        self.ppm = ppm;
    }

    fn set_test_mode(&mut self, on: bool) -> Result<(), Error> {
        Ok(self.device.set_test_mode(on)?)
    }

    fn link(&self) -> Option<LinkReport> {
        Some(self.device.link())
    }

    fn reset_link(&mut self) {
        self.device.reset_link();
    }

    fn lost_seconds(&self) -> f64 {
        (self.device.lost_blocks() * BLOCK_LEN as u64 / 2) as f64 / INPUT_RATE
    }
}

/// Highest converter peak in dBFS that keeps a distance to the limit.
pub const HIGHEST_PEAK: f64 = -3.0;

/// Finds the best gain: the highest one that keeps a distance to the limit of the converter.
/// Gives the index of the gain. The tuner uses this gain after the call.
pub fn select_gain(tuner: &mut dyn Tuner) -> Result<usize, Error> {
    let middle = tuner.gains().len() / 2;
    select_gain_from(tuner, middle)
}

/// The same, but the first measurement uses the gain `index`. This is faster for a similar signal.
pub fn select_gain_from(tuner: &mut dyn Tuner, mut index: usize) -> Result<usize, Error> {
    const TARGET_PEAK: f64 = -5.0;
    const MEASURE_BLOCKS: usize = 8;
    const MAX_STEPS: usize = 12;

    let gains = tuner.gains().to_vec();
    if gains.is_empty() {
        return Err("the receiver has no gain settings".into());
    }
    // The lowest gain that was too high.
    let mut limit = gains.len();
    for _ in 0..MAX_STEPS {
        tuner.set_gain(index)?;
        tuner.settle()?;
        let mut adc = AdcMeter::default();
        for _ in 0..MEASURE_BLOCKS {
            adc.add(&tuner.read()?);
        }
        let peak = adc.peak_dbfs();
        let is_too_high = peak > HIGHEST_PEAK;
        if is_too_high {
            limit = limit.min(index);
        }
        // The real level of a signal above the limit is not known, thus the step is larger.
        let change = if adc.clipped() > 0 {
            -10.0
        } else {
            TARGET_PEAK - peak
        };
        let wanted = gains[index] + change;
        let next = gains[..limit]
            .iter()
            .rposition(|&gain| gain <= wanted)
            .unwrap_or(0);
        if next == index || (index == 0 && is_too_high) {
            break;
        }
        // The nominal gains are not exact. A change to a lower gain is necessary only if the
        // level is too high.
        if next < index && !is_too_high {
            break;
        }
        index = next;
    }
    tuner.set_gain(index)?;
    tuner.settle()?;
    Ok(index)
}

/// Frequency that a dongle must get to receive at `frequency`, if its clock has an error.
pub(crate) fn corrected_frequency(frequency: f64, ppm: f64) -> f64 {
    frequency / (1.0 + ppm * 1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A station at 100 MHz appeared 214 Hz too high with a clock error of -2.14 ppm.
    #[test]
    fn clock_error_has_the_correct_sign() {
        let ppm = -2.14;
        let real = |setting: f64| setting * (1.0 + ppm * 1e-6);
        let (station, center) = (100e6, 99.7e6);
        let without_correction = station - real(center) - 300e3;
        assert!((without_correction - 213.4).abs() < 0.1);
        let with_correction = station - real(corrected_frequency(center, ppm)) - 300e3;
        assert!(with_correction.abs() < 1e-3);
    }
}
