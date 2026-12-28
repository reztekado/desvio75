//! Levels of the receiver signal in dBFS.
//!
//! 0 dBFS is a complex sine wave that uses the full range of the converter.

use crate::Error;
use crate::tuner::Tuner;
use mpx_dsp::Kernels;
use mpx_dsp::frontend::INPUT_RATE;
use mpx_dsp::spectrum::PowerSpectrum;

/// Load of the converter.
#[derive(Clone, Copy, Debug, Default)]
pub struct AdcMeter {
    /// Highest distance from the center, from 0 to 127.
    peak: u8,
    clipped: u64,
    samples: u64,
}

impl AdcMeter {
    pub fn add(&mut self, bytes: &[u8]) {
        // 127 and 128 are the values next to the center.
        let distance = |&x: &u8| if x > 127 { x - 128 } else { 127 - x };
        self.peak = bytes.iter().map(distance).fold(self.peak, u8::max);
        self.clipped += bytes.iter().filter(|x| matches!(x, 0 | 255)).count() as u64;
        self.samples += bytes.len() as u64;
    }

    /// Highest value in dB relative to the full range.
    pub fn peak_dbfs(&self) -> f64 {
        20.0 * ((f64::from(self.peak) + 0.5) / 127.5).log10()
    }

    /// Number of samples at the limits of the converter.
    pub fn clipped(&self) -> u64 {
        self.clipped
    }

    /// Part of the samples at the limits, from 0 to 1.
    pub fn clipped_fraction(&self) -> f64 {
        self.clipped as f64 / self.samples.max(1) as f64
    }
}

/// Measurement of a tone from a signal generator.
#[derive(Clone, Copy, Debug)]
pub struct ToneReading {
    pub dbfs: f64,
    /// Difference from the expected frequency in Hz.
    pub offset: f64,
    /// Ratio of the tone to all other signals in 300 kHz, in dB.
    pub snr: f64,
    /// Highest difference between parts of the measurement, in dB.
    pub instability: f64,
    pub adc: AdcMeter,
}

impl ToneReading {
    /// Below this level, the steps of the 8-bit converter cause an error.
    pub const MIN_DBFS: f64 = -25.0;
    pub const MAX_DBFS: f64 = -2.0;
    const MIN_SNR: f64 = 15.0;
    const MAX_INSTABILITY: f64 = 0.2;

    /// Tells why the reading cannot be used for a calibration.
    pub fn problem(&self) -> Option<&'static str> {
        if self.adc.clipped() > 0 || self.dbfs > Self::MAX_DBFS {
            Some("the level is too high for the converter")
        } else if self.snr < Self::MIN_SNR {
            Some("there is no clear tone")
        } else if self.dbfs < Self::MIN_DBFS {
            Some("the level is too low")
        } else if self.instability > Self::MAX_INSTABILITY {
            Some("the level is not stable")
        } else {
            None
        }
    }
}

/// Measures the strongest tone near `carrier`, the expected frequency relative to the center.
pub fn measure_tone(
    tuner: &mut dyn Tuner,
    kernels: &Kernels,
    carrier: f64,
) -> Result<ToneReading, Error> {
    const LEN: usize = 32_768;
    const PARTS: usize = 4;
    const PART_SAMPLES: usize = 4 * LEN;
    const SEARCH_RANGE: f64 = 50e3;
    const NOISE_RANGE: f64 = 150e3;

    let bin_width = INPUT_RATE / LEN as f64;
    let bin_of = |frequency: f64| (frequency / bin_width).round() as i64;
    let mut adc = AdcMeter::default();
    let mut readings = Vec::with_capacity(PARTS);
    for _ in 0..PARTS {
        let mut spectrum = PowerSpectrum::new(LEN);
        let mut count = 0;
        while count < PART_SAMPLES {
            let block = tuner.read()?;
            adc.add(&block);
            let len = block.len() / 2;
            let (mut i, mut q) = (vec![0.0; len], vec![0.0; len]);
            kernels.convert_u8(&block, &mut i, &mut q);
            for (&i, &q) in i.iter().zip(&q) {
                spectrum.push(i, q);
            }
            count += len;
        }
        let power = spectrum.mean().ok_or("the receiver gave no samples")?;
        let at = |bin: i64| power[bin.rem_euclid(LEN as i64) as usize];
        let sum = |center: i64, distance: i64| -> f64 {
            (center - distance..=center + distance).map(at).sum()
        };
        let (center, range) = (bin_of(carrier), bin_of(SEARCH_RANGE));
        let peak = (center - range..=center + range)
            .max_by(|&a, &b| at(a).total_cmp(&at(b)))
            .unwrap_or(center);
        // The tone of a simple generator is not perfectly narrow.
        let tone = sum(peak, 4 * PowerSpectrum::LOBE as i64);
        let other = (sum(center, bin_of(NOISE_RANGE)) - tone).max(f64::MIN_POSITIVE);
        readings.push((tone, other, (peak as f64 * bin_width) - carrier));
    }

    let mean =
        |value: fn(&(f64, f64, f64)) -> f64| readings.iter().map(value).sum::<f64>() / PARTS as f64;
    let db = |power: f64| 10.0 * power.log10();
    let level = mean(|r| r.0);
    Ok(ToneReading {
        dbfs: db(level),
        offset: mean(|r| r.2),
        snr: db(level / mean(|r| r.1)),
        instability: readings
            .iter()
            .map(|r| db(r.0 / level).abs())
            .fold(0.0, f64::max),
        adc,
    })
}
