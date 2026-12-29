//! Quality of the samples from a receiver: converter, I/Q errors, noise and adjacent channels.

use crate::level::AdcMeter;
use mpx_dsp::Kernels;
use mpx_dsp::frontend::INPUT_RATE;
use mpx_dsp::spectrum::PowerSpectrum;
use serde::Serialize;

const FFT_LEN: usize = 4096;
const STEP: f64 = INPUT_RATE / FFT_LEN as f64;
/// Width of an FM channel in Hz.
const CHANNEL: f64 = 200e3;
/// The filter in the receiver decreases the level at the end of its range.
const FLAT_RANGE: f64 = 900e3;

fn db(ratio: f64) -> f64 {
    10.0 * ratio.max(1e-15).log10()
}

/// Collects samples until [`Self::take`].
pub struct SignalMeter {
    kernels: Kernels,
    adc: AdcMeter,
    counts: [[u32; 256]; 2],
    /// Sum of I multiplied by Q.
    product: f64,
    spectrum: PowerSpectrum,
    iq: [Vec<f32>; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SignalReport {
    pub converter: ConverterReport,
    pub iq: IqReport,
    pub channel: ChannelReport,
    /// Part of the samples with each value of the converter, for I and Q together.
    #[serde(skip)]
    pub histogram: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConverterReport {
    pub peak_dbfs: f64,
    pub clipped_percent: f64,
    /// Bits of the converter that the signal uses.
    pub used_bits: f64,
    /// Values that do not occur, but the values beside them do. A good converter has none.
    pub missing_values: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct IqReport {
    /// Constant part of I and Q in percent of the full range, and its level.
    pub dc_percent: [f64; 2],
    pub dc_dbfs: f64,
    /// Level of I relative to Q.
    pub gain_error_db: f64,
    /// Difference from 90° between I and Q.
    pub phase_error: f64,
    /// Distance between a signal and its image on the other side of the center.
    pub image_rejection_db: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChannelReport {
    /// Level of the station in 200 kHz.
    pub level_dbfs: f64,
    /// Lowest noise in the range of the receiver, calculated for 200 kHz.
    pub noise_dbfs: f64,
    /// Width in Hz with 99% of the power of the station.
    pub occupied_bandwidth: f64,
    /// Levels at -400, -200, +200 and +400 kHz relative to the station. `None` outside the range.
    pub adjacent_db: [Option<f64>; 4],
}

impl SignalMeter {
    pub fn new(kernels: Kernels) -> Self {
        Self {
            kernels,
            adc: AdcMeter::default(),
            counts: [[0; 256]; 2],
            product: 0.0,
            spectrum: PowerSpectrum::new(FFT_LEN),
            iq: Default::default(),
        }
    }

    /// Adds interleaved 8-bit samples.
    pub fn add(&mut self, bytes: &[u8]) {
        self.adc.add(bytes);
        for pair in bytes.as_chunks::<2>().0 {
            for (counts, &value) in self.counts.iter_mut().zip(pair) {
                counts[usize::from(value)] += 1;
            }
        }
        let [i, q] = &mut self.iq;
        i.resize(bytes.len() / 2, 0.0);
        q.resize(bytes.len() / 2, 0.0);
        self.kernels.convert_u8(bytes, i, q);
        for (&i, &q) in i.iter().zip(q.iter()) {
            self.product += f64::from(i * q);
            self.spectrum.push(i, q);
        }
    }

    /// Results of all samples since the last call. `station` is the frequency of the station
    /// relative to the center. `None` without sufficient samples.
    pub fn take(&mut self, station: f64) -> Option<SignalReport> {
        let power = self.spectrum.mean()?;
        self.spectrum.reset();
        let adc = std::mem::take(&mut self.adc);
        let counts = std::mem::replace(&mut self.counts, [[0; 256]; 2]);
        let sum: Vec<u32> = (0..256).map(|n| counts[0][n] + counts[1][n]).collect();
        let product = std::mem::take(&mut self.product);
        let total = sum.iter().map(|&n| f64::from(n)).sum::<f64>();
        Some(SignalReport {
            converter: ConverterReport {
                peak_dbfs: adc.peak_dbfs(),
                clipped_percent: 100.0 * adc.clipped_fraction(),
                used_bits: 8.0 + adc.peak_dbfs() / (20.0 * 2f64.log10()),
                missing_values: counts.iter().map(missing_values).sum(),
            },
            iq: iq_report(&counts, 2.0 * product / total),
            channel: channel_report(&power, station),
            histogram: sum.iter().map(|&n| (f64::from(n) / total) as f32).collect(),
        })
    }
}

/// Values without samples between values that occur frequently.
fn missing_values(counts: &[u32; 256]) -> usize {
    const FREQUENT: u32 = 100;
    let is_missing = |w: &&[u32]| w[1] == 0 && w[0] >= FREQUENT && w[2] >= FREQUENT;
    counts.windows(3).filter(is_missing).count()
}

/// Mean and variance of the values of one channel. The full range is from -1 to 1.
fn moments(counts: &[u32; 256]) -> (f64, f64) {
    let values = || {
        let level = |n: usize| (n as f64 - 127.5) / 127.5;
        counts
            .iter()
            .enumerate()
            .map(move |(n, &c)| (level(n), f64::from(c)))
    };
    let total: f64 = values().map(|(_, count)| count).sum();
    let mean = values().map(|(x, count)| x * count).sum::<f64>() / total;
    let square = values().map(|(x, count)| x * x * count).sum::<f64>() / total;
    (mean, square - mean * mean)
}

/// `product` is the mean of I multiplied by Q.
fn iq_report(counts: &[[u32; 256]; 2], product: f64) -> IqReport {
    let [(dc_i, i), (dc_q, q)] = [moments(&counts[0]), moments(&counts[1])];
    let covariance = product - dc_i * dc_q;
    // An image is the conjugate signal with a small amplitude. It gives the mean square of the
    // complex signal a value that is not zero.
    let image = (i - q).hypot(2.0 * covariance) / (2.0 * (i + q));
    IqReport {
        dc_percent: [100.0 * dc_i, 100.0 * dc_q],
        dc_dbfs: db(dc_i * dc_i + dc_q * dc_q),
        gain_error_db: db(i / q),
        phase_error: (covariance / (i * q).sqrt())
            .clamp(-1.0, 1.0)
            .asin()
            .to_degrees(),
        image_rejection_db: -2.0 * db(image),
    }
}

/// `power` has the power of each frequency, with 0 Hz first.
fn channel_report(power: &[f64], station: f64) -> ChannelReport {
    const GROUP: usize = 16;
    // The noise is the level of the group at this position, with the lowest level first.
    const NOISE_POSITION: f64 = 0.1;
    /// Part of the power outside the occupied bandwidth.
    const OUTSIDE: f64 = 0.01;

    let half = FFT_LEN as i64 / 2;
    let bin = |frequency: f64| (frequency / STEP).round() as i64;
    let at = |n: i64| power[n.rem_euclid(FFT_LEN as i64) as usize];
    let range = |center: f64, width: f64| {
        let (first, last) = (bin(center - width / 2.0), bin(center + width / 2.0));
        (first >= -half && last < half).then_some(first..=last)
    };
    let sum = |bins: std::ops::RangeInclusive<i64>| bins.map(at).sum::<f64>();

    let flat = bin(FLAT_RANGE);
    let mut groups: Vec<f64> = (-flat..flat)
        .step_by(GROUP)
        .map(|first| sum(first..=first + GROUP as i64 - 1) / GROUP as f64)
        .collect();
    groups.sort_by(f64::total_cmp);
    let noise = groups[(groups.len() as f64 * NOISE_POSITION) as usize];

    let level = range(station, CHANNEL).map_or(0.0, sum);
    let signal = |n: i64| (at(n) - noise).max(0.0);
    let occupied_bandwidth = range(station, 1.5 * CHANNEL).map_or(0.0, |bins| {
        let total: f64 = bins.clone().map(signal).sum();
        // Distance from one end until the first part of the power.
        let outside = |bins: &mut dyn Iterator<Item = i64>| {
            let mut below = 0.0;
            bins.take_while(|&n| {
                below += signal(n);
                below < OUTSIDE / 2.0 * total
            })
            .count()
        };
        let count = bins.clone().count();
        let used = count - outside(&mut bins.clone()) - outside(&mut bins.rev());
        used as f64 * STEP
    });
    ChannelReport {
        level_dbfs: db(level),
        noise_dbfs: db(noise * CHANNEL / STEP),
        occupied_bandwidth,
        adjacent_db: [-2.0, -1.0, 1.0, 2.0].map(|distance| {
            let bins = range(station + distance * CHANNEL, CHANNEL)?;
            Some(db(sum(bins) / level))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;
    use mpx_sim::{FmConfig, FmGenerator, Noise, Preset};

    const STATION: f64 = 300e3;

    /// A station with C/N of 40 dB in 200 kHz. `change` adds errors to the samples.
    fn measure(change: impl Fn(f64, f64) -> [f64; 2]) -> SignalReport {
        let mut generator = FmGenerator::new(&FmConfig {
            sample_rate: INPUT_RATE,
            carrier_offset: STATION,
            level_dbfs: -10.0,
            noise: Some(Noise {
                cnr: 40.0,
                bandwidth: CHANNEL,
                seed: 3,
            }),
            echo: None,
            am: None,
            mpx: Preset::find("station").unwrap().config(),
        });
        let mut bytes = vec![0; 4_800_000];
        generator.fill_u8(&mut bytes);
        for pair in bytes.as_chunks_mut::<2>().0 {
            let value = |x: u8| f64::from(x) - 127.5;
            let changed = change(value(pair[0]), value(pair[1]));
            pair.copy_from_slice(&changed.map(|x| (x + 127.5).round() as u8));
        }
        let mut meter = SignalMeter::new(Kernels::for_level(SimdLevel::highest()).unwrap());
        meter.add(&bytes);
        meter.take(STATION).unwrap()
    }

    #[track_caller]
    fn near(actual: f64, expected: f64, tolerance: f64) {
        println!("{actual:.3} (correct: {expected})");
        assert!((actual - expected).abs() <= tolerance);
    }

    #[test]
    fn a_good_receiver_has_no_errors() {
        let SignalReport {
            converter,
            iq,
            channel,
            histogram,
        } = measure(|i, q| [i, q]);
        assert_eq!(
            (converter.clipped_percent, converter.missing_values),
            (0.0, 0)
        );
        near(converter.used_bits, 8.0 + converter.peak_dbfs / 6.02, 0.01);
        near(iq.gain_error_db, 0.0, 0.05);
        near(iq.phase_error, 0.0, 0.3);
        assert!(iq.image_rejection_db > 45.0, "{iq:?}");
        near(channel.level_dbfs, -10.0, 0.1);
        near(channel.noise_dbfs, -50.0, 1.0);
        println!("{channel:?}");
        assert!((60e3..150e3).contains(&channel.occupied_bandwidth));
        for level in channel.adjacent_db {
            assert!(level.unwrap() < -30.0);
        }
        near(f64::from(histogram.iter().sum::<f32>()), 1.0, 1e-4);
    }

    #[test]
    fn errors_of_the_receiver_are_found() {
        let phase = 2f64.to_radians();
        let gain = 10f64.powf(0.5 / 20.0);
        let report = measure(|i, q| [gain * (i * phase.cos() + q * phase.sin()) + 5.0, q - 2.0]);
        near(report.iq.gain_error_db, 0.5, 0.05);
        near(report.iq.phase_error, 2.0, 0.3);
        near(report.iq.dc_percent[0], 100.0 * 5.0 / 127.5, 0.1);
        near(report.iq.dc_percent[1], -100.0 * 2.0 / 127.5, 0.1);
        // Half of the complex error: (0.0576 + 0.0349j) / 2.
        near(report.iq.image_rejection_db, 29.5, 1.0);
    }

    #[test]
    fn missing_values_of_the_converter_are_found() {
        let report = measure(|i, q| [if i == 10.5 { 11.5 } else { i }, q]);
        assert_eq!(report.converter.missing_values, 1);
    }
}
