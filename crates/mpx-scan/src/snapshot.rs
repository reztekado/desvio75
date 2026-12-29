//! Spectrum of a short part of the receiver signal.

use crate::db;
use mpx_dsp::frontend::{INPUT_RATE, rtl_filter_gain};
use mpx_dsp::spectrum::PowerSpectrum;
use mpx_input::{AdcMeter, Error, Tuner};

/// Distance between two values of the spectrum in Hz.
pub const BIN: f64 = 1e3;
const FFT_LEN: usize = (INPUT_RATE / BIN) as usize;
/// The filters of the receiver are flat in this distance from the center, after the correction.
pub const FLAT_RANGE: f64 = 950e3;
/// Blocks of the receiver for one spectrum: 0.11 s.
const BLOCKS: usize = 8;

/// A signal that decreases by this value more than the others with a lower gain comes from the
/// receiver itself.
const EXCESS_DROP: f64 = 5.0;
/// Change of the gain for this check.
const GAIN_STEP: f64 = 6.0;
/// The level must be this value above the noise for a check of the change.
const MIN_RATIO: f64 = 8.0;

pub struct Snapshot {
    /// Exact frequency at the center of the receiver.
    pub center: f64,
    /// Nominal gain in dB.
    pub gain: f64,
    pub clipped: bool,
    /// Power of each frequency. The sum is the mean power, relative to the full range.
    power: Vec<f64>,
    /// Mean noise power of one value of `power`.
    noise: f64,
}

impl Snapshot {
    /// Measures with the present settings of the receiver.
    pub fn take(
        tuner: &mut dyn Tuner,
        center: f64,
        gain: f64,
        correct_rtl_filter: bool,
    ) -> Result<Self, Error> {
        let blocks = (0..BLOCKS)
            .map(|_| tuner.read())
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Self::of(&blocks, center, gain, correct_rtl_filter))
    }

    pub fn of(blocks: &[Vec<u8>], center: f64, gain: f64, correct_rtl_filter: bool) -> Self {
        let mut adc = AdcMeter::default();
        let mut spectrum = PowerSpectrum::new(FFT_LEN);
        for block in blocks {
            adc.add(block);
            for &[i, q] in block.as_chunks::<2>().0 {
                let value = |x: u8| (f32::from(x) - 127.5) / 127.5;
                spectrum.push(value(i), value(q));
            }
        }
        let mut power = spectrum.mean().unwrap_or_else(|| vec![0.0; FFT_LEN]);
        if correct_rtl_filter {
            for (n, power) in power.iter_mut().enumerate() {
                let bin = if n < FFT_LEN / 2 {
                    n as f64
                } else {
                    n as f64 - FFT_LEN as f64
                };
                *power /= rtl_filter_gain(bin * BIN).powi(2);
            }
        }
        let mut snapshot = Self {
            center,
            gain,
            clipped: adc.clipped() > 0,
            power,
            noise: 0.0,
        };
        snapshot.noise = snapshot.lowest_level();
        snapshot
    }

    fn at(&self, bin: i64) -> f64 {
        self.power[bin.rem_euclid(FFT_LEN as i64) as usize]
    }

    /// Mean value of the quiet parts of the spectrum.
    fn lowest_level(&self) -> f64 {
        const GROUP: i64 = 10;
        const POSITION: f64 = 0.1;
        let end = (FLAT_RANGE / BIN) as i64;
        let mut groups: Vec<f64> = (-end..end)
            .step_by(GROUP as usize)
            .map(|first| {
                let sum: f64 = (first..first + GROUP).map(|bin| self.at(bin)).sum();
                sum / GROUP as f64
            })
            .collect();
        groups.sort_by(f64::total_cmp);
        groups[(groups.len() as f64 * POSITION) as usize]
    }

    /// Power in a range, without the DC error of the receiver. `None` outside the usable range.
    pub fn power(&self, frequency: f64, width: f64) -> Option<f64> {
        let offset = frequency - self.center;
        if offset.abs() + width / 2.0 > FLAT_RANGE + BIN {
            return None;
        }
        let bin = |offset: f64| (offset / BIN).round() as i64;
        let bins = bin(offset - width / 2.0)..=bin(offset + width / 2.0);
        let lobe = PowerSpectrum::LOBE as i64;
        Some(
            bins.filter(|bin| bin.abs() > lobe)
                .map(|bin| self.at(bin))
                .sum(),
        )
    }

    /// Noise in this bandwidth.
    pub fn noise(&self, width: f64) -> f64 {
        self.noise * (width / BIN + 1.0)
    }

    /// Finds out if the receiver itself makes a signal. `quieter` is the same spectrum with a lower
    /// gain, and `reference` is a real signal. `None` if the signal is too weak for a decision.
    ///
    /// A mixing product of strong stations decreases more than the stations.
    pub fn is_receiver_product(
        &self,
        quieter: &Self,
        frequency: f64,
        width: f64,
        reference: (f64, f64),
    ) -> Option<bool> {
        let level = |snapshot: &Self, (frequency, width)| {
            let signal = snapshot.power(frequency, width)? - snapshot.noise(width);
            Some(signal.max(0.0))
        };
        let change = level(quieter, reference)? / level(self, reference)?;
        let expected = level(self, (frequency, width))? * change;
        if db(expected / quieter.noise(width)) < MIN_RATIO {
            return None;
        }
        Some(db(expected / level(quieter, (frequency, width))?) > EXCESS_DROP)
    }
}

/// Selects a lower gain for [`Snapshot::is_receiver_product`]. `None` if there is no lower gain.
pub fn lower_gain(tuner: &mut dyn Tuner, gain: f64) -> Result<Option<f64>, Error> {
    let gains = tuner.gains();
    let Some(index) = gains.iter().rposition(|g| *g <= gain - GAIN_STEP) else {
        return Ok(None);
    };
    let lower = gains[index];
    tuner.set_gain(index)?;
    tuner.settle()?;
    Ok(Some(lower))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spectrum with signals of the given bins and levels in dB. The noise is -90 dB.
    fn snapshot(signals: &[(i64, f64)]) -> Snapshot {
        let power = |level: f64| 10f64.powf(level / 10.0);
        let mut spectrum = vec![power(-90.0); FFT_LEN];
        for &(bin, level) in signals {
            spectrum[bin.rem_euclid(FFT_LEN as i64) as usize] = power(level);
        }
        let mut snapshot = Snapshot {
            center: 100e6,
            gain: 20.0,
            clipped: false,
            power: spectrum,
            noise: 0.0,
        };
        snapshot.noise = snapshot.lowest_level();
        snapshot
    }

    #[test]
    fn mixing_products_are_found() {
        let before = snapshot(&[(300, -10.0), (500, -30.0), (700, -40.0), (-400, -72.0)]);
        // The gain is 6 dB lower. The signal at 700 kHz decreases by 18 dB.
        let after = snapshot(&[(300, -16.0), (500, -36.0), (700, -58.0), (-400, -80.0)]);
        let reference = (100.3e6, 40e3);
        let check = |frequency| before.is_receiver_product(&after, frequency, 40e3, reference);
        assert_eq!(check(100.3e6), Some(false));
        assert_eq!(check(100.5e6), Some(false));
        assert_eq!(check(100.7e6), Some(true));
        // Too weak for a decision.
        assert_eq!(check(99.6e6), None);
        // Outside the range.
        assert_eq!(check(101.5e6), None);
    }

    #[test]
    fn dc_error_is_not_a_signal() {
        let snapshot = snapshot(&[(0, -20.0), (2, -30.0)]);
        let power = snapshot.power(100e6, 40e3).unwrap();
        assert!(db(power) < -70.0);
    }
}
