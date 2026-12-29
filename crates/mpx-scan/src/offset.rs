//! Search for the best frequency offset of a station.
//!
//! The mirror frequency of the tuner and the interference of the dongle depend on the offset. Thus the
//! same station can have a different quality at each position in the receiver range.

use mpx_dsp::{FrontEndConfig, Kernels};
use mpx_input::{AdcMeter, Error, HIGHEST_PEAK, Tuner, select_gain};
use mpx_meter::{Analyzer, AnalyzerConfig};
use serde::Serialize;

/// Offsets of the search in kHz, in addition to the present one.
const OFFSETS: [f64; 8] = [-750.0, -600.0, -450.0, -300.0, 300.0, 450.0, 600.0, 750.0];
/// The second round goes back, thus a slow change of the reception has the same effect on all.
const ROUNDS: usize = if cfg!(test) { 1 } else { 2 };
const SECONDS: f64 = 3.0;
/// Blocks of the receiver for each call of `advance`.
const BLOCKS: usize = 10;
const BLOCK_SECONDS: f64 = 65_536.0 / 2.0 / mpx_dsp::frontend::INPUT_RATE;
/// Smaller differences are not important.
const NOISE_TOLERANCE: f64 = 1.0;
const AM_TOLERANCE: f64 = 2.0;

/// Mean values of all rounds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct OffsetPoint {
    pub offset_khz: f64,
    pub gain: f64,
    pub carrier_to_noise: Option<f64>,
    /// AM noise with de-emphasis in dB. It also shows a carrier in the channel.
    pub am_noise_db: Option<f64>,
    /// Part of the RDS blocks with errors, from 0 to 1.
    pub rds_errors: Option<f64>,
    pub is_overloaded: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct OffsetResult {
    pub is_complete: bool,
    pub points: Vec<OffsetPoint>,
    /// `None` without a station.
    pub best_khz: Option<f64>,
    /// The offset before the test, and true if a different one is not better.
    pub current_khz: f64,
    pub current_is_good: bool,
}

/// Sum of the results at one offset.
#[derive(Clone, Copy, Debug, Default)]
struct Sums {
    gain: Option<usize>,
    noise: (f64, f64),
    am: (f64, f64),
    rds: (f64, f64),
    is_overloaded: bool,
}

fn add(sum: &mut (f64, f64), value: Option<f64>) {
    if let Some(value) = value {
        *sum = (sum.0 + value, sum.1 + 1.0);
    }
}

fn mean((sum, count): (f64, f64)) -> Option<f64> {
    (count > 0.0).then_some(sum / count)
}

/// Measurement at one offset.
struct Active {
    analyzer: Box<Analyzer>,
    adc: AdcMeter,
    seconds: f64,
}

pub struct OffsetSearch {
    kernels: Kernels,
    /// Frequency of the station in Hz.
    station: f64,
    front_end: FrontEndConfig,
    /// Gain that the user selected.
    gain: Option<usize>,
    offsets: Vec<f64>,
    sums: Vec<Sums>,
    /// Number of the complete measurements.
    done: usize,
    active: Option<Active>,
    result: OffsetResult,
}

impl OffsetSearch {
    /// `front_end` has the present offset and the channel filter. Without a `gain`, each offset has
    /// its own best one, as in the normal operation.
    pub fn new(
        kernels: Kernels,
        station: f64,
        front_end: FrontEndConfig,
        gain: Option<usize>,
    ) -> Self {
        let current_khz = front_end.carrier_offset / 1e3;
        let mut offsets = OFFSETS.to_vec();
        if !offsets.contains(&current_khz) {
            offsets.push(current_khz);
        }
        // A wide channel filter does not permit the largest offsets.
        offsets.retain(|khz| {
            let carrier_offset = khz * 1e3;
            let config = FrontEndConfig {
                carrier_offset,
                ..front_end
            };
            config.check().is_ok()
        });
        offsets.sort_by(f64::total_cmp);
        Self {
            kernels,
            station,
            front_end,
            gain,
            sums: vec![Sums::default(); offsets.len()],
            offsets,
            done: 0,
            active: None,
            result: OffsetResult {
                current_khz,
                ..Default::default()
            },
        }
    }

    fn total(&self) -> usize {
        ROUNDS * self.offsets.len()
    }

    pub fn progress(&self) -> f64 {
        let part = self.active.as_ref().map_or(0.0, |a| a.seconds / SECONDS);
        (self.done as f64 + part.min(1.0)) / self.total() as f64
    }

    pub fn result(&self) -> &OffsetResult {
        &self.result
    }

    /// Does a small part of the search. Gives true at the end.
    pub fn advance(&mut self, tuner: &mut dyn Tuner) -> Result<bool, Error> {
        if self.done == self.total() {
            return Ok(true);
        }
        let count = self.offsets.len();
        let place = self.done % count;
        let index = if (self.done / count).is_multiple_of(2) {
            place
        } else {
            count - 1 - place
        };
        let mut active = match self.active.take() {
            Some(active) => active,
            None => self.start(tuner, index)?,
        };
        for _ in 0..BLOCKS {
            let block = tuner.read()?;
            active.adc.add(&block);
            active.analyzer.process_u8(&block);
            active.seconds += BLOCK_SECONDS;
        }
        if active.seconds < SECONDS {
            self.active = Some(active);
            return Ok(false);
        }
        self.finish(tuner, index, &active);
        self.done += 1;
        let is_complete = self.done == self.total();
        if is_complete {
            self.result.is_complete = true;
            self.decide();
        }
        Ok(is_complete)
    }

    fn start(&mut self, tuner: &mut dyn Tuner, index: usize) -> Result<Active, Error> {
        let center = tuner.set_center(self.station - self.offsets[index] * 1e3)?;
        // All rounds have the same gain.
        let gain = match self.gain.or(self.sums[index].gain) {
            Some(gain) => {
                tuner.set_gain(gain)?;
                tuner.settle()?;
                gain
            }
            None => select_gain(tuner)?,
        };
        self.sums[index].gain = Some(gain);
        let config = AnalyzerConfig {
            front_end: FrontEndConfig {
                carrier_offset: self.station - center,
                ..self.front_end
            },
            ..Default::default()
        };
        Ok(Active {
            analyzer: Box::new(Analyzer::new(self.kernels, &config)),
            adc: AdcMeter::default(),
            seconds: 0.0,
        })
    }

    fn finish(&mut self, tuner: &dyn Tuner, index: usize, active: &Active) {
        let report = active.analyzer.report();
        let reflection = report.reflection.filter(|r| r.carrier_present);
        let sums = &mut self.sums[index];
        // Without a carrier, all values are only noise.
        if let Some(reflection) = reflection {
            add(&mut sums.noise, report.carrier_to_noise);
            add(&mut sums.am, Some(reflection.am_noise_db));
            if report.rds.synchronized {
                add(&mut sums.rds, report.rds.block_error_rate);
            }
        }
        sums.is_overloaded |= active.adc.clipped() > 0 || active.adc.peak_dbfs() > HIGHEST_PEAK;
        self.result.points = self
            .offsets
            .iter()
            .zip(&self.sums)
            .filter_map(|(&offset_khz, sums)| {
                Some(OffsetPoint {
                    offset_khz,
                    gain: tuner.gains()[sums.gain?],
                    carrier_to_noise: mean(sums.noise),
                    am_noise_db: mean(sums.am),
                    rds_errors: mean(sums.rds),
                    is_overloaded: sums.is_overloaded,
                })
            })
            .collect();
    }

    fn decide(&mut self) {
        let good = good_points(&self.result.points);
        let current = self.result.current_khz;
        self.result.current_is_good = good.contains(&current);
        // A small offset also permits the full emission measurement of a report.
        self.result.best_khz = good
            .into_iter()
            .min_by(|a, b| (a.abs(), -a).partial_cmp(&(b.abs(), -b)).unwrap());
    }
}

/// Offsets without an important difference from the best one.
fn good_points(points: &[OffsetPoint]) -> Vec<f64> {
    let values = |p: &OffsetPoint| Some((p.offset_khz, p.carrier_to_noise?, p.am_noise_db?));
    let usable: Vec<_> = points
        .iter()
        .filter(|p| !p.is_overloaded)
        .filter_map(values)
        .collect();
    let highest = usable.iter().map(|p| p.1).fold(f64::MIN, f64::max);
    let quiet: Vec<_> = usable
        .into_iter()
        .filter(|p| p.1 >= highest - NOISE_TOLERANCE)
        .collect();
    let lowest_am = quiet.iter().map(|p| p.2).fold(f64::MAX, f64::min);
    quiet
        .into_iter()
        .filter(|p| p.2 <= lowest_am + AM_TOLERANCE)
        .map(|p| p.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;
    use mpx_input::SimulatedTuner;
    use mpx_sim::Preset;

    fn search(tuner: &mut SimulatedTuner, offset: f64) -> OffsetResult {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let front_end = FrontEndConfig {
            carrier_offset: offset,
            ..Default::default()
        };
        let mut search = OffsetSearch::new(kernels, 104.5e6, front_end, None);
        let mut progress = 0.0;
        while !search.advance(tuner).unwrap() {
            assert!(search.progress() >= progress);
            progress = search.progress();
        }
        search.result().clone()
    }

    fn station(dbuv: f64) -> SimulatedTuner {
        let mpx = Preset::find("station").unwrap().config();
        SimulatedTuner::new(104.5e6, dbuv, mpx)
    }

    /// The dongle makes carriers in the channel at two positions.
    #[test]
    fn interference_of_the_dongle_is_avoided() {
        let mut tuner = station(60.0)
            .with_spur(357e3, -40.0)
            .with_spur(-280e3, -40.0);
        let result = search(&mut tuner, 300e3);
        for point in &result.points {
            println!("{point:?}");
        }
        assert_eq!(result.points.len(), 8);
        // At +450 kHz, the first carrier is still 93 kHz from the station.
        assert_eq!(result.best_khz, Some(-450.0));
        assert!(!result.current_is_good);
        assert!(result.is_complete);
    }

    #[test]
    fn a_different_offset_is_not_necessary_without_interference() {
        let result = search(&mut station(60.0), 500e3);
        assert_eq!(result.points.len(), 9);
        assert!(result.current_is_good);
        assert_eq!(result.best_khz, Some(300.0));
    }

    #[test]
    fn small_differences_have_no_effect() {
        let point = |offset_khz, noise, am| OffsetPoint {
            offset_khz,
            gain: 20.0,
            carrier_to_noise: Some(noise),
            am_noise_db: Some(am),
            rds_errors: Some(0.0),
            is_overloaded: false,
        };
        let mut points = [
            point(-300.0, 44.0, -50.0),
            point(300.0, 45.2, -45.0),
            point(450.0, 45.3, -51.0),
            point(600.0, 46.0, -52.0),
        ];
        assert_eq!(good_points(&points), [450.0, 600.0]);
        points[3].is_overloaded = true;
        points[2].carrier_to_noise = None;
        assert_eq!(good_points(&points), [300.0]);
        assert!(good_points(&[]).is_empty());
    }
}
