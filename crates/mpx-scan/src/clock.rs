//! Measures the clock error of the receiver with base stations of mobile networks.
//!
//! The standards 3GPP TS 45.010 and TS 36.104 permit an error of only 0.05 ppm for large base stations,
//! and up to 0.25 ppm for small ones. Thus more than one station must give the same result.

mod gsm;
mod lte;

use gsm::GsmDetector;
use lte::LteDetector;
use mpx_input::{Error, Tuner, clock_error, select_gain_from};
use rustfft::num_complex::Complex32;
use serde::Serialize;

const SAMPLE_RATE: f64 = mpx_dsp::frontend::INPUT_RATE;
const MHZ: f64 = 1e6;
/// Downlink ranges in MHz that the tuner R820T can receive, and true if GSM is possible.
const BANDS: [(f64, f64, bool); 4] = [
    // LTE bands 12, 13, 14, 17, 20, 28 and 29.
    (717.0, 821.0, false),
    // LTE bands 5, 18, 19 and 26. GSM 850 is only in the upper part.
    (859.0, 869.0, false),
    (869.0, 894.0, true),
    // Band 8.
    (925.0, 960.0, true),
];
/// All carriers are on a multiple of this frequency in Hz.
const GSM_RASTER: f64 = 200e3;
const LTE_RASTER: f64 = 100e3;
/// Width of the part of the receiver range that one step uses.
const STEP: f64 = 1e6;
/// Largest clock error of the search in ppm, relative to the stored one.
const MAX_ERROR: f64 = 28.0;
/// Two LTE signals cannot have a smaller distance.
const LTE_DISTANCE: f64 = 600e3;
/// Number of receiver blocks for the search and for the exact measurement.
const LTE_BLOCKS: usize = 2;
const GSM_BLOCKS: usize = 12;
const EXACT_BLOCKS: usize = if cfg!(test) { 20 } else { 40 };
/// Number of the best stations of each network for the exact measurement.
const MAX_STATIONS: usize = 6;
/// Part of the time for the search.
const SEARCH_PART: f64 = 0.9;

/// Largest difference between good stations in ppm.
const AGREEMENT: f64 = 0.15;
/// Error of a base station in ppm. Many small ones have this limit.
const STATION_ERROR: f64 = 0.1;
const MIN_VALUES: usize = 3;
/// Largest uncertainty of the mean value of a station in ppm.
const MAX_SPREAD: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MobileNetwork {
    Gsm,
    Lte,
}

/// Result of a detector.
#[derive(Clone, Debug)]
struct Finding {
    /// Measured frequencies of the carrier relative to the center of the receiver, in Hz.
    frequencies: Vec<f64>,
    /// Higher for a better signal. Different networks have different scales.
    quality: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ClockStation {
    pub network: MobileNetwork,
    pub frequency_mhz: f64,
    /// Clock error of the receiver, if the frequency of this station is exact.
    pub clock_ppm: f64,
    /// Uncertainty of the measurement, without the error of the station.
    pub spread_ppm: f64,
    /// True if the station has the same result as the largest group.
    pub agrees: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ClockResult {
    pub is_complete: bool,
    pub stations: Vec<ClockStation>,
    pub clock_ppm: Option<f64>,
    pub uncertainty_ppm: Option<f64>,
    /// True if two or more carriers and most of all stations agree.
    pub is_sure: bool,
}

/// Carrier that the search found.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    network: MobileNetwork,
    frequency: f64,
    quality: f64,
}

pub struct ClockSearch {
    lte: LteDetector,
    /// Clock error that the receiver corrects.
    ppm: f64,
    /// Center frequencies, and true if GSM is possible.
    centers: Vec<(f64, bool)>,
    gain: Option<usize>,
    candidates: Vec<Candidate>,
    /// Number of the complete parts of the search and of the exact measurement.
    done: usize,
    result: ClockResult,
}

impl ClockSearch {
    /// `ppm` is the clock error that the receiver corrects now.
    pub fn new(ppm: f64) -> Self {
        let centers = BANDS.iter().flat_map(|&(low, high, has_gsm)| {
            let count = ((high - low) * MHZ / STEP).round() as usize;
            (0..count).map(move |n| (low * MHZ + (n as f64 + 0.5) * STEP, has_gsm))
        });
        // The first and the last carrier are also in the range of the next step.
        let count = (STEP / LTE_RASTER / 2.0) as i32;
        let carriers = (-count..=count).map(|n| f64::from(n) * LTE_RASTER);
        Self {
            lte: LteDetector::new(carriers.collect(), MAX_ERROR * 0.8e3),
            ppm,
            centers: centers.collect(),
            gain: None,
            candidates: Vec::new(),
            done: 0,
            result: ClockResult::default(),
        }
    }

    pub fn progress(&self) -> f64 {
        let part = |done: usize, all: usize| done as f64 / all.max(1) as f64;
        match self.done.checked_sub(self.centers.len()) {
            None => SEARCH_PART * part(self.done, self.centers.len()),
            Some(exact) => SEARCH_PART + (1.0 - SEARCH_PART) * part(exact, self.candidates.len()),
        }
    }

    pub fn result(&self) -> &ClockResult {
        &self.result
    }

    /// Does a small part of the search. Gives true at the end.
    pub fn advance(&mut self, tuner: &mut dyn Tuner) -> Result<bool, Error> {
        if let Some(&(center, has_gsm)) = self.centers.get(self.done) {
            self.search(tuner, center, has_gsm)?;
            self.done += 1;
            if self.done == self.centers.len() {
                self.select();
            }
            return Ok(false);
        }
        let number = self.done - self.centers.len();
        if let Some(&candidate) = self.candidates.get(number) {
            if let Some(station) = self.measure(tuner, candidate)? {
                self.result.stations.push(station);
                self.result.decide();
            }
            self.done += 1;
            return Ok(false);
        }
        self.result.is_complete = true;
        Ok(true)
    }

    /// Gives the real center frequency and the samples.
    fn receive(
        &mut self,
        tuner: &mut dyn Tuner,
        center: f64,
        blocks: usize,
    ) -> Result<(f64, Vec<Complex32>), Error> {
        let real = tuner.set_center(center)?;
        let start = self.gain.unwrap_or(tuner.gains().len() / 2);
        self.gain = Some(select_gain_from(tuner, start)?);
        let mut bytes = Vec::new();
        for _ in 0..blocks {
            bytes.extend(tuner.read()?);
        }
        Ok((real, without_mean(&bytes)))
    }

    fn search(&mut self, tuner: &mut dyn Tuner, center: f64, has_gsm: bool) -> Result<(), Error> {
        let blocks = if has_gsm { GSM_BLOCKS } else { LTE_BLOCKS };
        let (real, samples) = self.receive(tuner, center, blocks)?;
        if let Some((carrier, finding)) = self.lte.find(&samples[..lte::PART]) {
            self.candidates.push(Candidate {
                network: MobileNetwork::Lte,
                frequency: center + self.lte.carriers()[carrier],
                quality: finding.quality,
            });
        }
        if !has_gsm {
            return Ok(());
        }
        let detector = GsmDetector::new(&samples);
        let first = ((center - STEP / 2.0) / GSM_RASTER).ceil() as i64;
        let carriers: Vec<f64> = (first..)
            .map(|n| n as f64 * GSM_RASTER)
            .take_while(|f| *f < center + STEP / 2.0)
            .collect();
        let offsets: Vec<f64> = carriers.iter().map(|f| f - real).collect();
        let found = detector.find(&offsets, MAX_ERROR * center * 1e-6);
        let candidates = found.into_iter().map(|(n, finding)| Candidate {
            network: MobileNetwork::Gsm,
            frequency: carriers[n],
            quality: finding.quality,
        });
        self.candidates.extend(candidates);
        Ok(())
    }

    /// Keeps the best stations of each network.
    fn select(&mut self) {
        self.candidates
            .sort_by(|a, b| b.quality.total_cmp(&a.quality));
        let mut selected: Vec<Candidate> = Vec::new();
        for candidate in &self.candidates {
            let same = || selected.iter().filter(|c| c.network == candidate.network);
            let is_near = |c: &Candidate| (c.frequency - candidate.frequency).abs() < LTE_DISTANCE;
            // One LTE signal is visible at more than one position.
            let is_copy = candidate.network == MobileNetwork::Lte && same().any(is_near);
            if !is_copy && same().count() < MAX_STATIONS {
                selected.push(*candidate);
            }
        }
        self.candidates = selected;
    }

    /// Measures the exact frequency of a station.
    fn measure(
        &mut self,
        tuner: &mut dyn Tuner,
        candidate: Candidate,
    ) -> Result<Option<ClockStation>, Error> {
        let Candidate {
            network, frequency, ..
        } = candidate;
        let (finding, real) = match network {
            MobileNetwork::Gsm => {
                // The carrier has a distance to the center, because the dongle has an error there.
                let (real, samples) = self.receive(tuner, frequency - 300e3, EXACT_BLOCKS)?;
                let range = MAX_ERROR * frequency * 1e-6;
                let detector = GsmDetector::new(&samples);
                let found = detector.find(&[frequency - real], range).pop();
                (found.map(|(_, finding)| finding), real)
            }
            MobileNetwork::Lte => {
                // LTE does not use the center of its channel.
                let (real, samples) = self.receive(tuner, frequency, EXACT_BLOCKS)?;
                let found = self.lte.find(&samples);
                let found = found.filter(|&(carrier, _)| self.lte.carriers()[carrier] == 0.0);
                (found.map(|(_, finding)| finding), real)
            }
        };
        let Some(Finding { frequencies, .. }) = finding else {
            return Ok(None);
        };
        let count = frequencies.len();
        let Some(middle) = median(frequencies.iter().copied()).filter(|_| count >= MIN_VALUES)
        else {
            return Ok(None);
        };
        let square = |f: &f64| (f - middle).powi(2);
        let variance = frequencies.iter().map(square).sum::<f64>() / (count - 1) as f64;
        let spread_ppm = (variance / count as f64).sqrt() / frequency * 1e6;
        let clock_ppm = clock_error(self.ppm, real + middle - frequency, frequency);
        Ok((spread_ppm <= MAX_SPREAD).then_some(ClockStation {
            network,
            frequency_mhz: (frequency / LTE_RASTER).round() / 10.0,
            clock_ppm,
            spread_ppm,
            agrees: false,
        }))
    }
}

impl ClockResult {
    /// Finds the largest group of stations with the same result.
    fn decide(&mut self) {
        let near =
            |ppm: f64| move |station: &&ClockStation| (station.clock_ppm - ppm).abs() <= AGREEMENT;
        let stations = &self.stations;
        let count =
            |station: &&ClockStation| stations.iter().filter(near(station.clock_ppm)).count();
        let Some(center) = stations.iter().max_by_key(count).map(|s| s.clock_ppm) else {
            return;
        };
        let group = || stations.iter().filter(near(center));
        let Some(clock) = median(group().map(|s| s.clock_ppm)) else {
            return;
        };
        let distance = group().map(|s| (s.clock_ppm - clock).abs() + s.spread_ppm);
        let distance = distance.fold(0.0, f64::max);
        let size = group().count();
        self.is_sure = size >= 2 && 2 * size > stations.len();
        self.clock_ppm = Some(clock);
        self.uncertainty_ppm = Some(distance + STATION_ERROR);
        for station in &mut self.stations {
            station.agrees = near(center)(&&*station);
        }
    }
}

/// Changes the 8-bit samples to complex values, and removes the error of the converter at 0 Hz.
fn without_mean(bytes: &[u8]) -> Vec<Complex32> {
    let pairs = bytes.as_chunks::<2>().0;
    let sum = pairs.iter().fold([0u64; 2], |[i, q], &[x, y]| {
        [i + u64::from(x), q + u64::from(y)]
    });
    let [i, q] = sum.map(|sum| (sum as f64 / pairs.len().max(1) as f64) as f32);
    pairs
        .iter()
        .map(|&[x, y]| Complex32::new(f32::from(x) - i, f32::from(y) - q) / 128.0)
        .collect()
}

fn median(values: impl Iterator<Item = f64>) -> Option<f64> {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let (low, high) = (values.len().checked_sub(1)? / 2, values.len() / 2);
    Some((values[low] + values[high]) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_input::SimulatedTuner;
    use mpx_sim::{MpxConfig, Network};

    const GSM: Network = Network::Gsm;

    /// Searches only near the base stations, because a full search needs much time.
    fn search(clock_error: f64, ppm: f64, stations: &[(f64, f64, Network)]) -> ClockResult {
        let tuner = SimulatedTuner::new(100e6, 60.0, MpxConfig::default());
        let mut tuner = tuner.with_clock_error(clock_error);
        for &(frequency, dbuv, network) in stations {
            tuner = tuner.with_base_station(frequency, dbuv, network);
        }
        tuner.set_clock_error(ppm);
        let mut search = ClockSearch::new(ppm);
        search.centers.retain(|(center, _)| {
            let is_near = |s: &(f64, f64, Network)| (s.0 - center).abs() < STEP;
            stations.iter().any(is_near)
        });
        let mut progress = 0.0;
        while !search.advance(&mut tuner).unwrap() {
            assert!(search.progress() >= progress);
            progress = search.progress();
        }
        for station in &search.result.stations {
            println!("{station:?}");
        }
        search.result
    }

    fn assert_clock(result: &ClockResult, expected: f64) {
        assert!(result.is_complete);
        let clock = result.clock_ppm.unwrap();
        assert!((clock - expected).abs() < 0.02, "{clock}");
        assert!(result.uncertainty_ppm.unwrap() < 0.15);
    }

    #[test]
    fn gsm_and_lte_agree() {
        let stations = [
            (763e6, 45.0, Network::Lte { cell: 0 }),
            (870.4e6, 40.0, GSM),
            (935.4e6, 45.0, GSM),
        ];
        let result = search(-2.14, 0.0, &stations);
        assert_eq!(result.stations.len(), 3);
        assert_clock(&result, -2.14);
        assert!(result.is_sure);
    }

    /// The stored value of the receiver does not change the result.
    #[test]
    fn each_synchronization_signal_and_large_errors() {
        let stations = [
            (763.1e6, 45.0, Network::Lte { cell: 0 }),
            (788e6, 45.0, Network::Lte { cell: 1 }),
            (879.6e6, 45.0, Network::Lte { cell: 2 }),
        ];
        for (error, ppm) in [(25.0, 0.0), (-24.0, -1.0), (3.0, 3.0)] {
            let result = search(error, ppm, &stations);
            assert_eq!(result.stations.len(), 3, "{error}");
            assert_clock(&result, error);
        }
    }

    #[test]
    fn weak_signals() {
        let stations = [(791e6, 8.0, Network::Lte { cell: 0 }), (948.2e6, 12.0, GSM)];
        let result = search(1.5, 0.0, &stations);
        assert_eq!(result.stations.len(), 2);
        assert_clock(&result, 1.5);
    }

    /// One station has a wrong frequency.
    #[test]
    fn a_wrong_station_is_not_used() {
        let wrong = 935.2e6 * (1.0 + 1e-6);
        let mut stations = vec![
            (870.4e6, 45.0, GSM),
            (890.2e6, 45.0, GSM),
            (wrong, 45.0, GSM),
        ];
        let result = search(-2.0, 0.0, &stations);
        assert_clock(&result, -2.0);
        assert!(result.is_sure);
        let agrees: Vec<bool> = result.stations.iter().map(|s| s.agrees).collect();
        assert_eq!(agrees.iter().filter(|x| **x).count(), 2);

        // With only two stations, the program cannot know which one is wrong.
        stations.remove(0);
        assert!(!search(-2.0, 0.0, &stations).is_sure);
    }

    /// Noise, a sine wave without interruption and an FM signal are not base stations.
    #[test]
    fn other_signals_are_not_accepted() {
        let nothing = search(0.0, 0.0, &[(935.2e6, -60.0, GSM)]);
        assert!(nothing.stations.is_empty());
        assert_eq!(nothing.clock_ppm, None);

        let mpx = mpx_sim::Preset::find("station").unwrap().config();
        let mut tuner = SimulatedTuner::new(935.2e6, 50.0, mpx).with_station(
            935.8e6 + 67.7e3,
            50.0,
            MpxConfig::default(),
        );
        let mut search = ClockSearch::new(0.0);
        search
            .centers
            .retain(|(center, _)| (*center - 935.5e6).abs() < 1.0);
        while !search.advance(&mut tuner).unwrap() {}
        assert!(search.result.stations.is_empty());
        assert!(search.candidates.is_empty());
    }
}
