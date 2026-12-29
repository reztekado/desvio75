//! Search for the harmonics of a station.
//!
//! The harmonic with the number n has n times the deviation. Thus the deviation of the pilot shows
//! that a signal is really a harmonic of the station, and not a different transmitter.

use crate::snapshot::{FLAT_RANGE, Snapshot, lower_gain};
use crate::{db, snapshot::BIN};
use mpx_dsp::Kernels;
use mpx_dsp::filter::LowPass;
use mpx_dsp::fir::Fir;
use mpx_dsp::frontend::INPUT_RATE;
use mpx_dsp::nco::Mixer;
use mpx_dsp::tone::measure_tone;
use mpx_input::{Error, Tuner, select_gain};
use serde::Serialize;
use std::f64::consts::TAU;

/// Above this number, the harmonic can be wider than the range of the receiver.
const LAST: u32 = 10;
/// Highest frequency of the search in Hz.
const MAX_FREQUENCY: f64 = 1.1e9;
/// Blocks of the receiver for each measurement: 0.55 s.
const BLOCKS: usize = 40;
const PILOT: f64 = 19e3;
/// A pilot with a lower deviation is not sure.
const MIN_PILOT: f64 = 2e3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HarmonicOrigin {
    /// There is no signal above the noise.
    None,
    /// The pilot has the correct deviation, thus this is a harmonic of the station.
    Station,
    /// The dongle makes the harmonic itself.
    Receiver,
    /// There is a signal, but it is a different transmitter, or too weak for a decision.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Harmonic {
    pub number: u32,
    pub frequency_mhz: f64,
    pub origin: HarmonicOrigin,
    /// Level relative to the station in dB. If there is no signal, this is the lowest level that
    /// the receiver can find.
    pub level: f64,
    /// Deviation of the pilot divided by that of the station. It must be equal to `number`.
    pub pilot_ratio: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct HarmonicResult {
    pub frequency_mhz: f64,
    pub is_complete: bool,
    /// The station itself is too weak, thus there are no results.
    pub is_too_weak: bool,
    pub harmonics: Vec<Harmonic>,
}

/// The station itself.
#[derive(Clone, Copy)]
struct Fundamental {
    /// Level minus the gain in dB.
    level: f64,
    pilot: Option<f64>,
}

pub struct HarmonicSearch {
    kernels: Kernels,
    frequency: f64,
    correct_rtl_filter: bool,
    fundamental: Option<Fundamental>,
    result: HarmonicResult,
}

/// Half of the bandwidth of a harmonic.
fn half_width(number: u32) -> f64 {
    (f64::from(number) * 75e3 + 55e3).min(FLAT_RANGE - BIN)
}

impl HarmonicSearch {
    pub fn new(kernels: Kernels, frequency: f64, correct_rtl_filter: bool) -> Self {
        Self {
            kernels,
            frequency,
            correct_rtl_filter,
            fundamental: None,
            result: HarmonicResult {
                frequency_mhz: frequency / 1e6,
                ..Default::default()
            },
        }
    }

    fn last(&self) -> u32 {
        LAST.min((MAX_FREQUENCY / self.frequency) as u32)
    }

    pub fn progress(&self) -> f64 {
        let done = self.result.harmonics.len() + usize::from(self.fundamental.is_some());
        done as f64 / f64::from(self.last())
    }

    pub fn result(&self) -> &HarmonicResult {
        &self.result
    }

    /// Measures the station or the next harmonic. Gives true at the end.
    pub fn advance(&mut self, tuner: &mut dyn Tuner) -> Result<bool, Error> {
        let Some(fundamental) = self.fundamental else {
            let reading = self.measure(tuner, 1)?;
            if reading.ratio < 20.0 {
                self.result.is_too_weak = true;
                return Ok(true);
            }
            self.fundamental = Some(Fundamental {
                level: reading.level,
                pilot: reading.pilot,
            });
            return Ok(false);
        };
        let number = self.result.harmonics.len() as u32 + 2;
        if number <= self.last() {
            let reading = self.measure(tuner, number)?;
            let harmonic = self.evaluate(number, &reading, fundamental);
            self.result.harmonics.push(harmonic);
            return Ok(false);
        }
        self.result.is_complete = true;
        Ok(true)
    }

    fn evaluate(&self, number: u32, reading: &Reading, station: Fundamental) -> Harmonic {
        /// Level above the noise in the full bandwidth.
        const MIN_RATIO: f64 = 2.0;
        const PILOT_TOLERANCE: f64 = 0.15;
        let pilot_ratio = reading
            .pilot
            .zip(station.pilot)
            .map(|(harmonic, station)| harmonic / station);
        let expected = f64::from(number);
        let is_harmonic = pilot_ratio.is_some_and(|r| (r / expected - 1.0).abs() < PILOT_TOLERANCE);
        let origin = if reading.ratio < MIN_RATIO {
            HarmonicOrigin::None
        } else if reading.is_receiver_product == Some(true) {
            HarmonicOrigin::Receiver
        } else if is_harmonic {
            HarmonicOrigin::Station
        } else {
            HarmonicOrigin::Unknown
        };
        Harmonic {
            number,
            frequency_mhz: f64::from(number) * self.frequency / 1e6,
            origin,
            level: if origin == HarmonicOrigin::None {
                reading.noise + db(10f64.powf(MIN_RATIO / 10.0) - 1.0) - station.level
            } else {
                reading.level - station.level
            },
            pilot_ratio: (origin != HarmonicOrigin::None)
                .then_some(pilot_ratio)
                .flatten(),
        }
    }

    fn measure(&self, tuner: &mut dyn Tuner, number: u32) -> Result<Reading, Error> {
        let frequency = f64::from(number) * self.frequency;
        let half = half_width(number);
        // If possible, the DC error of the receiver is outside the signal.
        let offset = (FLAT_RANGE - half - BIN).max(0.0);
        let center = tuner.set_center(frequency - offset)?;
        let index = select_gain(tuner)?;
        let gain = tuner.gains()[index];
        let blocks = (0..BLOCKS)
            .map(|_| tuner.read())
            .collect::<Result<Vec<_>, Error>>()?;
        let normal = Snapshot::of(&blocks, center, gain, self.correct_rtl_filter);
        let width = 2.0 * half;
        let total = normal.power(frequency, width).unwrap_or(0.0);
        let noise = normal.noise(width);
        let ratio = db(total / noise);
        // The noise has a large effect on a wide signal, thus the FM demodulator needs more level.
        let pilot = (ratio >= 13.0)
            .then(|| self.pilot(&blocks, frequency - center, half))
            .filter(|&pilot| pilot >= MIN_PILOT);
        Ok(Reading {
            level: db((total - noise).max(0.0)) - gain,
            noise: db(noise) - gain,
            ratio,
            pilot,
            is_receiver_product: self.check_product(tuner, &normal, frequency, width)?,
        })
    }

    /// Compares the change of the level with that of the gain, because there is no other signal.
    fn check_product(
        &self,
        tuner: &mut dyn Tuner,
        normal: &Snapshot,
        frequency: f64,
        width: f64,
    ) -> Result<Option<bool>, Error> {
        /// The nominal gains are not exact, thus the limit is higher than in the scan.
        const MIN_EXCESS: f64 = 7.0;
        const MIN_RATIO: f64 = 6.0;
        let Some(gain) = lower_gain(tuner, normal.gain)? else {
            return Ok(None);
        };
        let quieter = Snapshot::take(tuner, normal.center, gain, self.correct_rtl_filter)?;
        let level = |snapshot: &Snapshot| {
            let power = snapshot.power(frequency, width)? - snapshot.noise(width);
            Some(db(power.max(0.0)))
        };
        let (Some(before), Some(after)) = (level(normal), level(&quieter)) else {
            return Ok(None);
        };
        let expected = before + gain - normal.gain;
        let is_visible = expected - db(quieter.noise(width)) >= MIN_RATIO;
        Ok(is_visible.then_some(expected - after > MIN_EXCESS))
    }

    /// Deviation of the pilot in Hz.
    fn pilot(&self, blocks: &[Vec<u8>], offset: f64, half: f64) -> f64 {
        const PARTS: usize = 10;
        let taps = LowPass {
            sample_rate: INPUT_RATE,
            pass: half,
            stop: (half + 100e3).min(INPUT_RATE / 2.0),
            attenuation: 60.0,
        }
        .design();
        let mut mixer = Mixer::new(self.kernels, -offset, INPUT_RATE);
        let mut filters = [0, 1].map(|_| Fir::new(self.kernels, &taps));
        let mut frequencies = Vec::new();
        let mut last = [0.0f32; 2];
        let mut filtered = [Vec::new(), Vec::new()];
        for block in blocks {
            let count = block.len() / 2;
            let (mut i, mut q) = (vec![0.0; count], vec![0.0; count]);
            self.kernels.convert_u8(block, &mut i, &mut q);
            mixer.process(&mut i, &mut q);
            filters[0].process(&i, &mut filtered[0]);
            filters[1].process(&q, &mut filtered[1]);
            for (&i, &q) in filtered[0].iter().zip(&filtered[1]) {
                let [last_i, last_q] = last;
                let angle = (q * last_i - i * last_q).atan2(i * last_i + q * last_q);
                frequencies.push(angle * (INPUT_RATE / TAU) as f32);
                last = [i, q];
            }
        }
        // The frequency of the pilot is not exact, thus the parts must be short.
        let parts = frequencies.chunks_exact(frequencies.len() / PARTS);
        parts
            .map(|part| measure_tone(part, PILOT, INPUT_RATE).0)
            .sum::<f64>()
            / PARTS as f64
    }
}

struct Reading {
    /// Level and noise in the bandwidth of the signal, minus the gain, in dB.
    level: f64,
    noise: f64,
    /// Signal and noise relative to the noise in dB.
    ratio: f64,
    /// Deviation of the pilot in Hz.
    pilot: Option<f64>,
    is_receiver_product: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;
    use mpx_input::SimulatedTuner;
    use mpx_sim::{MpxConfig, Preset};

    /// The signal of a harmonic.
    fn multiplied(factor: f64) -> MpxConfig {
        let mut mpx = Preset::find("station").unwrap().config();
        for tone in mpx.left.iter_mut().chain(&mut mpx.right) {
            tone.deviation *= factor;
        }
        mpx.pilot.as_mut().unwrap().deviation *= factor;
        mpx.rds[0].deviation *= factor;
        mpx
    }

    #[test]
    fn harmonics_are_different_from_other_transmitters() {
        let station = 104.5e6;
        let mut tuner = SimulatedTuner::new(station, 80.0, multiplied(1.0))
            .with_station(2.0 * station, 35.0, multiplied(2.0))
            // A different FM transmitter.
            .with_station(3.0 * station, 40.0, multiplied(1.0));
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut search = HarmonicSearch::new(kernels, station, false);
        while !search.advance(&mut tuner).unwrap() {}
        let result = search.result();
        for harmonic in &result.harmonics {
            println!("{harmonic:?}");
        }
        assert_eq!(result.harmonics.len(), 9);
        let [second, third, fourth] = [0, 1, 2].map(|n| result.harmonics[n]);
        assert_eq!(second.origin, HarmonicOrigin::Station);
        // The response of the simulated tuner changes by 0.04 dB/MHz.
        assert!((second.level + 45.0 - 4.18).abs() < 3.0, "{second:?}");
        assert!((second.pilot_ratio.unwrap() - 2.0).abs() < 0.1);
        assert_eq!(third.origin, HarmonicOrigin::Unknown);
        assert_eq!(fourth.origin, HarmonicOrigin::None);
        assert!(fourth.level < -60.0, "{fourth:?}");
    }
}
