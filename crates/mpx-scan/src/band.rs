//! Scan of the FM band with the names of all stations.
//!
//! A fast survey finds the carriers. Then the receiver records groups of stations that are near each
//! other, and all stations of a group are measured at the same time.

use crate::db;
use crate::snapshot::{BIN, FLAT_RANGE, Snapshot, lower_gain};
use mpx_dsp::frontend::INPUT_RATE;
use mpx_dsp::{FrontEndConfig, Kernels};
use mpx_input::profile::LevelCalibration;
use mpx_input::{Error, Tuner, select_gain};
use mpx_meter::{Analyzer, AnalyzerConfig};
use serde::{Deserialize, Serialize};
use std::thread::{self, JoinHandle};

/// Distance between the possible frequencies of the stations.
const RASTER: f64 = 100e3;
/// Distance between two positions of the receiver in the survey.
const SURVEY_STEP: f64 = 1.6e6;
/// Part of a channel that shows the station, and not its neighbours.
const CORE: f64 = 80e3;
/// Lowest level of a station above the noise in [`CORE`], in dB.
const MIN_RATIO: f64 = 8.0;
/// Distance between a station and the center of the receiver. The DC error is at the center.
const OFFSETS: (f64, f64) = (200e3, 850e3);
/// Largest frequency error of a real station.
const MAX_CARRIER_OFFSET: f64 = 20e3;
/// Distance between two points of the curve.
const CURVE_STEP: f64 = 20e3;
/// Two stations with a higher correlation have the same audio.
const SAME_AUDIO: f64 = 0.8;
/// Crystal of the dongle. It makes carriers at multiples of the half frequency.
const DONGLE_CLOCK: f64 = 14.4e6;

/// Selections of the user.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanPlan {
    pub start_mhz: f64,
    pub stop_mhz: f64,
    /// Time for each group of stations. A longer time finds more names.
    pub seconds: f64,
}

impl Default for ScanPlan {
    /// The FM band with the extended range of Brazil.
    fn default() -> Self {
        Self {
            start_mhz: 76.1,
            stop_mhz: 108.0,
            seconds: 5.0,
        }
    }
}

impl ScanPlan {
    pub fn check(&self) -> Result<(), Error> {
        const RANGE: std::ops::RangeInclusive<f64> = 64.0..=108.0;
        if !(RANGE.contains(&self.start_mhz) && RANGE.contains(&self.stop_mhz)) {
            return Err("the scan is possible from 64 to 108 MHz".into());
        }
        if self.stop_mhz - self.start_mhz < 0.1 {
            return Err("the end of the scan must be higher than its start".into());
        }
        if !(2.0..=30.0).contains(&self.seconds) {
            return Err("the time for each group must be from 2 to 30 s".into());
        }
        Ok(())
    }

    fn range(&self) -> (f64, f64) {
        let raster = |mhz: f64| (mhz * 1e6 / RASTER).round() * RASTER;
        (raster(self.start_mhz), raster(self.stop_mhz))
    }
}

/// Data of the receiver.
#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    pub correct_rtl_filter: bool,
    pub clock_ppm: f64,
    /// Index of the gain. `None` for the best one at each position.
    pub gain: Option<usize>,
    pub level: Option<LevelCalibration>,
    /// Loss before the receiver in dB.
    pub loss_db: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Station {
    pub frequency_mhz: f64,
    /// Level relative to the full range of the converter, minus the gain, in dB.
    pub level: f64,
    /// Level at the antenna connector, if the receiver is calibrated.
    pub dbuv: Option<f64>,
    pub carrier_to_noise: Option<f64>,
    /// Frequency error of the carrier in Hz.
    pub carrier_offset: f64,
    pub is_stereo: bool,
    /// Highest peak deviation in Hz.
    pub peak: f64,
    pub pilot: f64,
    pub rds: f64,
    pub pi: Option<u16>,
    pub ps: Option<String>,
    pub pty: Option<u8>,
    pub radio_text: Option<String>,
    /// True if the receiver makes this signal from other stations. `None` if this is not known.
    pub is_receiver_product: Option<bool>,
    /// Frequency of a stronger station with the same audio at the same time, in MHz.
    pub same_audio_mhz: Option<f64>,
    /// True if the converter had too much level.
    pub is_overloaded: bool,
}

/// A carrier without FM, or at an unusual frequency.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Carrier {
    pub frequency_mhz: f64,
    pub level: f64,
    /// True for the harmonics of the dongle crystal.
    pub is_dongle_clock: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ScanResult {
    pub start_mhz: f64,
    pub stop_mhz: f64,
    pub is_complete: bool,
    pub stations: Vec<Station>,
    pub carriers: Vec<Carrier>,
    /// Levels in 20 kHz, minus the gain, in dB.
    pub curve: Vec<f32>,
    pub curve_step_mhz: f64,
}

/// Stations that the receiver gets at the same time.
struct Group {
    center: f64,
    stations: Vec<f64>,
}

type Worker = JoinHandle<Vec<Station>>;

pub struct BandScan {
    kernels: Kernels,
    plan: ScanPlan,
    options: ScanOptions,
    survey: Vec<Snapshot>,
    /// `None` during the survey.
    groups: Option<Vec<Group>>,
    next_group: usize,
    worker: Option<Worker>,
    result: ScanResult,
}

impl BandScan {
    /// Part of the survey in the progress.
    const SURVEY_PART: f64 = 0.15;

    pub fn new(kernels: Kernels, plan: ScanPlan, options: ScanOptions) -> Self {
        Self {
            kernels,
            options,
            survey: Vec::new(),
            groups: None,
            next_group: 0,
            worker: None,
            result: ScanResult {
                start_mhz: plan.start_mhz,
                stop_mhz: plan.stop_mhz,
                curve_step_mhz: CURVE_STEP / 1e6,
                ..Default::default()
            },
            plan,
        }
    }

    pub fn progress(&self) -> f64 {
        match &self.groups {
            None => Self::SURVEY_PART * self.survey.len() as f64 / self.positions() as f64,
            Some(groups) => {
                let part = self.next_group as f64 / groups.len().max(1) as f64;
                Self::SURVEY_PART + (1.0 - Self::SURVEY_PART) * part
            }
        }
    }

    /// Results until now.
    pub fn result(&self) -> &ScanResult {
        &self.result
    }

    fn positions(&self) -> usize {
        let (start, stop) = self.plan.range();
        ((stop - start + RASTER) / SURVEY_STEP).ceil() as usize
    }

    /// Does the next step. Gives true at the end.
    pub fn advance(&mut self, tuner: &mut dyn Tuner) -> Result<bool, Error> {
        if self.groups.is_none() {
            // The center is between two possible stations.
            let first = self.plan.range().0 - RASTER / 2.0 + SURVEY_STEP / 2.0;
            let position = first + self.survey.len() as f64 * SURVEY_STEP;
            let (center, gain) = self.tune(tuner, position)?;
            let correct = self.options.correct_rtl_filter;
            self.survey
                .push(Snapshot::take(tuner, center, gain, correct)?);
            if self.survey.len() == self.positions() {
                self.end_survey();
            }
            return Ok(false);
        }
        let group = self
            .groups
            .as_mut()
            .and_then(|groups| groups.get_mut(self.next_group))
            .map(|group| (group.center, std::mem::take(&mut group.stations)));
        let Some((center, stations)) = group else {
            self.collect()?;
            self.find_carriers();
            self.result.is_complete = true;
            return Ok(true);
        };
        let recording = self.record(tuner, center, stations)?;
        self.next_group += 1;
        // Only one recording waits, because it needs much memory.
        self.collect()?;
        let kernels = self.kernels;
        self.worker = Some(thread::spawn(move || recording.measure(kernels)));
        Ok(false)
    }

    /// Sets the frequency and the gain. Gives the exact center and the nominal gain.
    fn tune(&self, tuner: &mut dyn Tuner, position: f64) -> Result<(f64, f64), Error> {
        let center = tuner.set_center(position)?;
        let index = match self.options.gain {
            Some(index) => {
                tuner.set_gain(index)?;
                tuner.settle()?;
                index
            }
            None => select_gain(tuner)?,
        };
        Ok((center, tuner.gains()[index]))
    }

    /// The part of the survey with the best data for a frequency.
    fn nearest(&self, frequency: f64) -> Option<&Snapshot> {
        self.survey.iter().min_by(|a, b| {
            let distance = |s: &Snapshot| (s.center - frequency).abs();
            distance(a).total_cmp(&distance(b))
        })
    }

    /// Level minus the gain in dB, and the level above the noise.
    fn level(&self, frequency: f64, width: f64) -> Option<(f64, f64)> {
        let snapshot = self.nearest(frequency)?;
        let power = snapshot.power(frequency, width)?;
        Some((db(power) - snapshot.gain, db(power / snapshot.noise(width))))
    }

    fn end_survey(&mut self) {
        let (start, stop) = self.plan.range();
        let count = ((stop - start) / CURVE_STEP).round() as usize;
        self.result.curve = (0..=count)
            .map(|n| start + n as f64 * CURVE_STEP)
            .map(|f| self.level(f, CURVE_STEP).map_or(-150.0, |l| l.0) as f32)
            .collect();
        let raster = |n: i64| start + n as f64 * RASTER;
        let count = ((stop - start) / RASTER).round() as i64;
        let level = |n: i64| self.level(raster(n), CORE);
        let stations: Vec<f64> = (0..=count)
            .filter(|&n| {
                let Some((here, ratio)) = level(n) else {
                    return false;
                };
                let is_highest =
                    [n - 1, n + 1].map(|n| level(n).is_none_or(|(beside, _)| here >= beside));
                ratio >= MIN_RATIO && is_highest == [true; 2]
            })
            .map(raster)
            .collect();
        self.groups = Some(make_groups(&stations));
    }

    /// Records a group, and then a short part with a lower gain.
    fn record(
        &self,
        tuner: &mut dyn Tuner,
        center: f64,
        stations: Vec<f64>,
    ) -> Result<Recording, Error> {
        let (center, gain) = self.tune(tuner, center)?;
        let correct = self.options.correct_rtl_filter;
        let mut blocks = Vec::new();
        let mut bytes = 0;
        while bytes < (self.plan.seconds * INPUT_RATE * 2.0) as usize {
            let block = tuner.read()?;
            bytes += block.len();
            blocks.push(block);
        }
        let quieter = match lower_gain(tuner, gain)? {
            Some(gain) => Some(Snapshot::take(tuner, center, gain, correct)?),
            None => None,
        };
        Ok(Recording {
            blocks,
            center,
            gain,
            stations,
            quieter,
            options: self.options.clone(),
        })
    }

    /// Waits for the results of the last group.
    fn collect(&mut self) -> Result<(), Error> {
        if let Some(worker) = self.worker.take() {
            let stations = worker
                .join()
                .map_err(|_| "the measurement of the stations stopped with an error")?;
            self.result.stations.extend(stations);
            let frequency = |s: &Station| s.frequency_mhz;
            self.result
                .stations
                .sort_by(|a, b| frequency(a).total_cmp(&frequency(b)));
        }
        Ok(())
    }

    /// Looks for narrow signals that are not a part of a station.
    fn find_carriers(&mut self) {
        /// Bandwidth of the search, and of the surroundings.
        const NARROW: f64 = 4e3;
        const AROUND: f64 = 100e3;
        const MIN_CARRIER_RATIO: f64 = 15.0;
        const STATION_RANGE: f64 = 170e3;
        let (start, stop) = self.plan.range();
        let is_station = |frequency: f64| {
            let mut stations = self.result.stations.iter();
            stations.any(|s| (s.frequency_mhz * 1e6 - frequency).abs() < STATION_RANGE)
        };
        let level = |frequency: f64| {
            let snapshot = self.nearest(frequency)?;
            // The DC error of the receiver is not a carrier.
            if (frequency - snapshot.center).abs() < 10e3 {
                return None;
            }
            let power = snapshot.power(frequency, NARROW)?;
            let around = snapshot
                .power(frequency, AROUND)
                .map_or(snapshot.noise(AROUND), |all| all - power);
            let mean = around * NARROW / (AROUND - NARROW);
            let ratio = db(power / mean.max(snapshot.noise(NARROW)));
            (ratio >= MIN_CARRIER_RATIO).then_some((power, snapshot.gain))
        };
        let count = ((stop - start) / BIN) as i64;
        let mut best: Option<(f64, f64, f64)> = None;
        let mut carriers = Vec::new();
        for n in 0..=count {
            let frequency = start + n as f64 * BIN;
            let found = level(frequency).filter(|_| !is_station(frequency));
            // Only the highest value of connected ones is the carrier.
            match (found, best) {
                (Some((power, gain)), None) => best = Some((frequency, power, gain)),
                (Some((power, gain)), Some((_, highest, _))) if power > highest => {
                    best = Some((frequency, power, gain));
                }
                (None, Some((frequency, power, gain))) => {
                    let multiple = (frequency / DONGLE_CLOCK).round() * DONGLE_CLOCK;
                    carriers.push(Carrier {
                        frequency_mhz: frequency / 1e6,
                        level: db(power) - gain,
                        is_dongle_clock: (frequency - multiple).abs() < 10e3,
                    });
                    best = None;
                }
                _ => {}
            }
        }
        self.result.carriers = carriers;
    }
}

/// Finds positions of the receiver, each one with as many stations as possible.
fn make_groups(stations: &[f64]) -> Vec<Group> {
    let mut rest = stations.to_vec();
    let mut groups = Vec::new();
    let is_covered = |center: f64, station: f64| {
        let distance = (station - center).abs();
        (OFFSETS.0..=OFFSETS.1).contains(&distance)
    };
    while let Some(&first) = rest.first() {
        // All lower stations are complete, thus the center is usually above the first one.
        let covered = |center: f64| rest.iter().filter(|&&s| is_covered(center, s)).count();
        let steps = (OFFSETS.1 / RASTER) as i64;
        let center = (-steps..=steps)
            .map(|n| first + RASTER / 2.0 + n as f64 * RASTER)
            .filter(|&center| is_covered(center, first))
            .max_by_key(|&center| covered(center))
            .unwrap_or(first + RASTER / 2.0 + 2.0 * RASTER);
        let (stations, others) = rest.into_iter().partition(|&s| is_covered(center, s));
        rest = others;
        groups.push(Group { center, stations });
    }
    groups
}

/// Samples of a group of stations.
struct Recording {
    blocks: Vec<Vec<u8>>,
    center: f64,
    gain: f64,
    stations: Vec<f64>,
    /// Spectrum with a lower gain.
    quieter: Option<Snapshot>,
    options: ScanOptions,
}

impl Recording {
    fn measure(&self, kernels: Kernels) -> Vec<Station> {
        let threads = thread::available_parallelism().map_or(1, usize::from);
        let mut results = Vec::new();
        for part in self.stations.chunks(threads) {
            thread::scope(|scope| {
                let measure = |&frequency| scope.spawn(move || self.station(kernels, frequency));
                let workers: Vec<_> = part.iter().map(measure).collect();
                for worker in workers {
                    match worker.join() {
                        Ok(result) => results.extend(result),
                        Err(panic) => std::panic::resume_unwind(panic),
                    }
                }
            });
        }
        self.find_same_audio(&mut results);
        self.find_products(&mut results);
        results.into_iter().map(|(station, _)| station).collect()
    }

    /// Measures one station. `None` if it is not one. The second result is its audio.
    fn station(&self, kernels: Kernels, frequency: f64) -> Option<(Station, Vec<f32>)> {
        /// The comparison of the audio needs only low frequencies.
        const AUDIO_STEP: usize = 10;
        let config = AnalyzerConfig {
            front_end: FrontEndConfig {
                carrier_offset: frequency - self.center,
                // The adjacent stations can be strong.
                bandwidth: 200e3,
                correct_rtl_filter: self.options.correct_rtl_filter,
            },
            clock_ppm: self.options.clock_ppm,
            ..Default::default()
        };
        let mut analyzer = Analyzer::new(kernels, &config);
        let mut audio = Vec::new();
        for block in &self.blocks {
            analyzer.process_u8_with(block, |signals| {
                let parts = signals.channels[2].as_chunks::<AUDIO_STEP>().0.iter();
                audio.extend(parts.map(|part| part.iter().sum::<f32>() / AUDIO_STEP as f32));
            });
        }
        let report = analyzer.report();
        let reflection = report.reflection?;
        let carrier_offset = report.carrier_offset?;
        if !reflection.carrier_present || carrier_offset.abs() > MAX_CARRIER_OFFSET {
            return None;
        }
        let input = self.options.level.as_ref().and_then(|level| {
            level.input_level(
                reflection.level_dbfs,
                self.gain,
                frequency,
                self.options.loss_db,
            )
        });
        let data = report.rds.data;
        let station = Station {
            frequency_mhz: (frequency / 1e4).round() / 100.0,
            level: reflection.level_dbfs - self.gain,
            dbuv: input.map(|level| level.dbuv),
            carrier_to_noise: report.carrier_to_noise,
            carrier_offset,
            is_stereo: report.pilot.present,
            peak: report.deviation.hold,
            pilot: report.pilot.deviation,
            rds: report.rds.deviation,
            pi: data.pi,
            ps: data.ps,
            pty: data.pty,
            radio_text: data.radio_text,
            ..Default::default()
        };
        Some((station, audio))
    }

    fn find_same_audio(&self, results: &mut [(Station, Vec<f32>)]) {
        for n in 0..results.len() {
            let (station, audio) = &results[n];
            let stronger = results
                .iter()
                .filter(|(other, _)| other.level > station.level)
                .find(|(_, other)| correlation(audio, other).abs() > SAME_AUDIO);
            results[n].0.same_audio_mhz = stronger.map(|(other, _)| other.frequency_mhz);
        }
    }

    fn find_products(&self, results: &mut [(Station, Vec<f32>)]) {
        let correct = self.options.correct_rtl_filter;
        // The last blocks are the nearest ones in time.
        let last = &self.blocks[self.blocks.len().saturating_sub(8)..];
        let normal = Snapshot::of(last, self.center, self.gain, correct);
        let strongest = results
            .iter()
            .map(|(station, _)| station)
            .max_by(|a, b| a.level.total_cmp(&b.level))
            .map(|station| (station.frequency_mhz * 1e6, CORE));
        for (station, _) in results {
            station.is_overloaded = normal.clipped;
            if let (Some(quieter), Some(reference)) = (&self.quieter, strongest) {
                let frequency = station.frequency_mhz * 1e6;
                station.is_receiver_product =
                    normal.is_receiver_product(quieter, frequency, CORE, reference);
            }
        }
    }
}

/// Correlation of two signals from -1 to +1. Silence has no correlation.
fn correlation(a: &[f32], b: &[f32]) -> f64 {
    let len = a.len().min(b.len());
    let mean = |x: &[f32]| x[..len].iter().map(|&x| f64::from(x)).sum::<f64>() / len.max(1) as f64;
    let (mean_a, mean_b) = (mean(a), mean(b));
    let (mut aa, mut bb, mut ab) = (0.0, 0.0, 0.0);
    for (&a, &b) in a.iter().zip(b) {
        let (a, b) = (f64::from(a) - mean_a, f64::from(b) - mean_b);
        aa += a * a;
        bb += b * b;
        ab += a * b;
    }
    // An RMS value of 100 Hz is silence.
    if aa.min(bb) < 1e4 * len as f64 {
        0.0
    } else {
        ab / (aa * bb).sqrt()
    }
}

const _: () = assert!(OFFSETS.1 + 100e3 <= FLAT_RANGE);

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;
    use mpx_input::SimulatedTuner;
    use mpx_sim::rds::Program;
    use mpx_sim::{MpxConfig, Preset, Tone};

    fn mpx(pi: u16, ps: &'static str, tone: f64) -> MpxConfig {
        let mut mpx = Preset::find("station").unwrap().config();
        mpx.left = vec![Tone {
            frequency: tone,
            deviation: 30e3,
        }];
        mpx.right = mpx.left.clone();
        mpx.rds[0].program = Program {
            pi,
            ps,
            ..Default::default()
        };
        mpx
    }

    #[test]
    fn all_stations_have_names() {
        let mut tuner = SimulatedTuner::new(94.5e6, 65.0, mpx(0xB001, "FIRST", 400.0))
            // At a distance of 400 kHz, and 30 dB weaker.
            .with_station(94.9e6, 35.0, mpx(0xB002, "SECOND", 1100.0))
            // The same audio as the first one.
            .with_station(95.6e6, 50.0, mpx(0xB003, "COPY", 400.0))
            .with_station(97.7e6, 45.0, mpx(0xB004, "FOURTH", 700.0))
            // A carrier without modulation, not at the frequency of a channel.
            .with_station(96.44e6, 30.0, MpxConfig::default());
        let plan = ScanPlan {
            start_mhz: 94.0,
            stop_mhz: 98.0,
            seconds: 3.0,
        };
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut scan = BandScan::new(kernels, plan, ScanOptions::default());
        let mut progress = 0.0;
        while !scan.advance(&mut tuner).unwrap() {
            assert!(scan.progress() >= progress);
            progress = scan.progress();
        }
        let result = scan.result();
        let names: Vec<_> = result
            .stations
            .iter()
            .map(|s| (s.frequency_mhz, s.pi, s.ps.as_deref().map(str::trim)))
            .collect();
        let expected = [
            (94.5, Some(0xB001), Some("FIRST")),
            (94.9, Some(0xB002), Some("SECOND")),
            (95.6, Some(0xB003), Some("COPY")),
            (97.7, Some(0xB004), Some("FOURTH")),
        ];
        assert_eq!(names, expected);
        for (station, dbuv) in result.stations.iter().zip([65.0, 35.0, 50.0, 45.0]) {
            // The nominal gains are up to 6 dB lower than the real ones.
            let input = station.level + mpx_input::simulator::FULL_SCALE_DBUV;
            assert!((-1.0..7.0).contains(&(input - dbuv)), "{input} {dbuv}");
            assert!((station.pilot - 6750.0).abs() < 100.0, "{station:?}");
            assert_eq!(station.is_receiver_product, Some(false));
        }
        assert_eq!(result.stations[1].same_audio_mhz, None);
        assert_eq!(result.stations[2].same_audio_mhz, Some(94.5));
        assert_eq!(result.carriers.len(), 1, "{:?}", result.carriers);
        assert!((result.carriers[0].frequency_mhz - 96.44).abs() < 0.0015);
        assert_eq!(result.curve.len(), 201);
    }

    #[test]
    fn groups_cover_all_stations() {
        let stations: Vec<f64> = (0..=319).map(|n| 76.1e6 + f64::from(n) * RASTER).collect();
        for step in [1, 2, 3, 4, 7, 40] {
            let wanted: Vec<f64> = stations.iter().copied().step_by(step).collect();
            let groups = make_groups(&wanted);
            let mut found: Vec<f64> = groups.iter().flat_map(|g| g.stations.clone()).collect();
            found.sort_by(f64::total_cmp);
            assert_eq!(found, wanted);
            println!("{} stations: {} groups", wanted.len(), groups.len());
            assert!(groups.len() <= 41);
        }
    }

    #[test]
    fn wrong_plans_are_rejected() {
        let check = |start_mhz, stop_mhz, seconds| {
            let plan = ScanPlan {
                start_mhz,
                stop_mhz,
                seconds,
            };
            plan.check().is_ok()
        };
        assert!(check(87.5, 108.0, 5.0) && check(76.1, 108.0, 2.0));
        assert!(!check(108.0, 87.5, 5.0) && !check(87.5, 200.0, 5.0));
        assert!(!check(87.5, 108.0, 100.0) && !check(f64::NAN, 108.0, 5.0));
    }
}
