//! Tests of a receiver that interrupt the measurements.
//!
//! Each call of `advance` does a small part of the test, thus the program can react to commands.

use crate::signal_meter::SignalMeter;
use crate::tuner::HIGHEST_PEAK;
use crate::{Error, Tuner};
use mpx_dsp::Kernels;
use mpx_dsp::frontend::INPUT_RATE;
use serde::Serialize;

/// Looks for lost samples. The receiver sends a counter instead of the signal.
#[derive(Default)]
pub struct ConnectionTest {
    lost_before: Option<f64>,
    checker: CounterChecker,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConnectionResult {
    pub seconds: f64,
    /// Positions where the counter is not correct.
    pub errors: u64,
    /// Lost time because the program was too slow.
    pub lost_seconds: f64,
}

/// Compares bytes with a counter from 0 to 255.
#[derive(Default)]
struct CounterChecker {
    next: Option<u8>,
    bytes: u64,
    errors: u64,
}

impl CounterChecker {
    fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if self.next.is_some_and(|next| next != byte) {
                self.errors += 1;
            }
            self.next = Some(byte.wrapping_add(1));
        }
        self.bytes += bytes.len() as u64;
    }

    fn seconds(&self) -> f64 {
        self.bytes as f64 / 2.0 / INPUT_RATE
    }
}

impl ConnectionTest {
    const SECONDS: f64 = 10.0;

    pub fn progress(&self) -> f64 {
        (self.checker.seconds() / Self::SECONDS).min(1.0)
    }

    /// Gives the result at the end of the test.
    pub fn advance(&mut self, tuner: &mut dyn Tuner) -> Result<Option<ConnectionResult>, Error> {
        let lost_before = match self.lost_before {
            Some(lost) => lost,
            None => {
                tuner.set_test_mode(true)?;
                tuner.settle()?;
                *self.lost_before.insert(tuner.lost_seconds())
            }
        };
        self.checker.add(&tuner.read()?);
        if self.checker.seconds() < Self::SECONDS {
            return Ok(None);
        }
        tuner.set_test_mode(false)?;
        tuner.settle()?;
        Ok(Some(ConnectionResult {
            seconds: self.checker.seconds(),
            errors: self.checker.errors,
            lost_seconds: tuner.lost_seconds() - lost_before,
        }))
    }
}

/// Measures the station and the noise with all gains.
pub struct GainTest {
    meter: SignalMeter,
    /// Frequency of the station relative to the center.
    station: f64,
    points: Vec<GainPoint>,
    count: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GainPoint {
    pub gain: f64,
    pub peak_dbfs: f64,
    pub clipped_percent: f64,
    pub level_dbfs: f64,
    pub noise_dbfs: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GainResult {
    pub points: Vec<GainPoint>,
    /// Lowest gain with approximately the best distance between the station and the noise. `None`
    /// if all gains are too high for the converter.
    pub best: Option<f64>,
    /// From this gain, the noise before the converter is stronger than that of the converter.
    pub noise_limit: Option<f64>,
}

impl GainPoint {
    fn is_too_high(&self) -> bool {
        self.clipped_percent > 0.0 || self.peak_dbfs > HIGHEST_PEAK
    }

    fn ratio(&self) -> f64 {
        self.level_dbfs - self.noise_dbfs
    }
}

impl GainResult {
    fn new(points: Vec<GainPoint>) -> Self {
        /// A smaller difference is not important.
        const TOLERANCE_DB: f64 = 0.5;
        /// The sum of two equal noises is 3 dB higher.
        const NOISE_INCREASE_DB: f64 = 3.0;
        let usable = || points.iter().filter(|p| !p.is_too_high());
        let highest = usable().map(GainPoint::ratio).fold(f64::MIN, f64::max);
        let lowest_noise = points.iter().map(|p| p.noise_dbfs).fold(f64::MAX, f64::min);
        Self {
            best: usable()
                .find(|p| p.ratio() >= highest - TOLERANCE_DB)
                .map(|p| p.gain),
            noise_limit: points
                .iter()
                .find(|p| p.noise_dbfs >= lowest_noise + NOISE_INCREASE_DB)
                .map(|p| p.gain),
            points,
        }
    }
}

impl GainTest {
    /// Blocks for each gain: 0.11 s.
    const BLOCKS: usize = 8;

    pub fn new(kernels: Kernels, station: f64) -> Self {
        Self {
            meter: SignalMeter::new(kernels),
            station,
            points: Vec::new(),
            count: 0,
        }
    }

    pub fn progress(&self) -> f64 {
        self.points.len() as f64 / self.count.max(1) as f64
    }

    /// Measures with the next gain. Gives the result at the end of the test.
    pub fn advance(&mut self, tuner: &mut dyn Tuner) -> Result<Option<GainResult>, Error> {
        self.count = tuner.gains().len();
        let index = self.points.len();
        let &gain = tuner
            .gains()
            .get(index)
            .ok_or("the receiver has no gain settings")?;
        tuner.set_gain(index)?;
        tuner.settle()?;
        for _ in 0..Self::BLOCKS {
            self.meter.add(&tuner.read()?);
        }
        let report = self
            .meter
            .take(self.station)
            .ok_or("there are no samples")?;
        self.points.push(GainPoint {
            gain,
            peak_dbfs: report.converter.peak_dbfs,
            clipped_percent: report.converter.clipped_percent,
            level_dbfs: report.channel.level_dbfs,
            noise_dbfs: report.channel.noise_dbfs,
        });
        let is_complete = self.points.len() == self.count;
        Ok(is_complete.then(|| GainResult::new(std::mem::take(&mut self.points))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SimulatedTuner;
    use mpx_dsp::SimdLevel;
    use mpx_sim::Preset;

    fn tuner(dbuv: f64) -> SimulatedTuner {
        let mpx = Preset::find("station").unwrap().config();
        let mut tuner = SimulatedTuner::new(104.5e6, dbuv, mpx);
        tuner.set_center(104.2e6).unwrap();
        tuner
    }

    #[test]
    fn a_missing_sample_is_an_error() {
        let bytes: Vec<u8> = (0..=255).cycle().take(2000).collect();
        let mut checker = CounterChecker::default();
        checker.add(&bytes[..1000]);
        checker.add(&bytes[1000..]);
        assert_eq!(checker.errors, 0);
        let mut checker = CounterChecker::default();
        checker.add(&bytes[..1000]);
        checker.add(&bytes[1002..]);
        assert_eq!(checker.errors, 1);
    }

    #[test]
    fn connection_test_ends_with_the_normal_signal() {
        let mut tuner = tuner(65.0);
        let mut test = ConnectionTest::default();
        let result = loop {
            if let Some(result) = test.advance(&mut tuner).unwrap() {
                break result;
            }
        };
        assert_eq!((result.errors, result.lost_seconds), (0, 0.0));
        assert!(result.seconds >= 10.0);
        let mut checker = CounterChecker::default();
        checker.add(&tuner.read().unwrap());
        assert!(checker.errors > 1000);
    }

    /// The simulated tuner has a noise of -5 dBµV in 250 kHz, and the converter -50 dBFS.
    #[test]
    fn gain_test_finds_the_best_gain() {
        let mut tuner = tuner(40.0);
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut test = GainTest::new(kernels, 300e3);
        let result = loop {
            if let Some(result) = test.advance(&mut tuner).unwrap() {
                break result;
            }
        };
        assert_eq!(result.points.len(), tuner.gains().len());
        println!("{:?} {:?}", result.best, result.noise_limit);
        for point in &result.points {
            println!("{point:?}");
        }
        // The two noises are equal with a real gain of 92 + 5 - 50 = 47 dB, a nominal gain of 44 dB.
        assert!((42.0..48.5).contains(&result.noise_limit.unwrap()));
        let best = result.best.unwrap();
        assert!((40.0..46.0).contains(&best), "{best}");
        assert!(result.points.last().unwrap().clipped_percent > 0.0);
    }
}
