//! Guided calibration of the input level with a signal generator.
//!
//! The user or the program sets the generator, and the program measures. Part 1 measures all gains at one
//! frequency with some levels. Part 2 measures the frequency response with one level.

use crate::calibration::GainTableBuilder;
use crate::level::{ToneReading, measure_tone};
use crate::profile::{FrequencyPoint, LevelCalibration};
use crate::tuner::Tuner;
use crate::{DBUV_MINUS_DBM, Error};
use mpx_dsp::{FrontEndConfig, Kernels};
use serde::{Deserialize, Serialize};

/// A signal generator that the program controls.
pub trait Generator: Send {
    /// Gives a sine wave. The output is stable at the end of this function.
    fn set(&mut self, frequency_mhz: f64, level_dbm: f64) -> Result<(), Error>;
}

/// Frequencies, and data of the generator and its connection.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct LevelPlan {
    /// Frequency for the measurement of all gains.
    pub frequency_mhz: f64,
    /// Frequencies for the frequency response.
    pub points_mhz: Vec<f64>,
    /// Loss of the attenuator and the cable between the generator and the receiver.
    pub loss_db: f64,
    /// Uncertainty of the generator level.
    pub uncertainty_db: f64,
    /// First level of the generator.
    pub start_dbm: f64,
    pub lowest_dbm: f64,
    pub highest_dbm: f64,
}

impl Default for LevelPlan {
    /// Levels of the low output of a tinySA Basic.
    fn default() -> Self {
        Self {
            frequency_mhz: 98.0,
            points_mhz: vec![88.0, 93.0, 98.0, 103.0, 108.0],
            loss_db: 10.0,
            uncertainty_db: 2.0,
            start_dbm: -50.0,
            lowest_dbm: -76.0,
            highest_dbm: -6.0,
        }
    }
}

impl LevelPlan {
    fn check(&self) -> Result<(), Error> {
        let frequencies = || self.points_mhz.iter().chain([&self.frequency_mhz]);
        if !frequencies().all(|mhz| (24.0..=1700.0).contains(mhz)) {
            return Err("the frequency must be from 24 to 1700 MHz".into());
        }
        if self.points_mhz.is_empty() {
            return Err("the frequency response needs at least one frequency".into());
        }
        if !(0.0..=100.0).contains(&self.loss_db) || !(0.0..=20.0).contains(&self.uncertainty_db) {
            return Err(
                "the loss must be from 0 to 100 dB, and the uncertainty from 0 to 20 dB".into(),
            );
        }
        let is_level = |dbm: f64| (-150.0..=30.0).contains(&dbm);
        if !is_level(self.lowest_dbm)
            || !is_level(self.highest_dbm)
            || self.lowest_dbm >= self.highest_dbm
            || !(self.lowest_dbm..=self.highest_dbm).contains(&self.start_dbm)
        {
            return Err("the first level must be between the lowest and the highest level".into());
        }
        Ok(())
    }

    /// Level at the receiver in dBµV.
    fn to_input(&self, dbm: f64) -> f64 {
        dbm + DBUV_MINUS_DBM - self.loss_db
    }

    /// Level of the generator in full dB.
    fn to_generator(&self, dbuv: f64) -> f64 {
        let dbm = dbuv - DBUV_MINUS_DBM + self.loss_db;
        dbm.round().clamp(self.lowest_dbm, self.highest_dbm)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationPart {
    Gains,
    Frequencies,
    Complete,
}

/// One measurement.
#[derive(Clone, Debug, Serialize)]
pub struct ReadingEntry {
    pub frequency_mhz: f64,
    pub gain: f64,
    pub dbfs: f64,
    pub snr: f64,
    pub offset: f64,
    /// Reason why the reading is not used.
    pub problem: Option<&'static str>,
}

/// Condition of the calibration. While `is_measuring` is false, the generator needs the frequency and
/// the level.
#[derive(Clone, Debug, Serialize)]
pub struct CalibrationProgress {
    pub part: CalibrationPart,
    pub is_measuring: bool,
    /// The program sets the generator. If this is false, the user must do this.
    pub is_automatic: bool,
    pub frequency_mhz: f64,
    pub level_dbm: f64,
    /// Readings of the last measurement in part 1, and all readings in part 2.
    pub readings: Vec<ReadingEntry>,
    pub measured_gains: usize,
    pub all_gains: usize,
    /// Result of the last measurement.
    pub message: Option<String>,
}

pub struct LevelCalibrator {
    plan: LevelPlan,
    front_end: FrontEndConfig,
    generator: Option<Box<dyn Generator>>,
    /// Last frequency and level of `generator`, and the number of attempts with them.
    attempts: Option<(CalibrationPart, f64, f64, usize)>,
    gains: Vec<f64>,
    builder: GainTableBuilder,
    /// Readings of the active sweep in dBFS.
    sweep: Vec<Option<f64>>,
    /// Levels of the generator that cannot give new results. The first one is always good.
    used_levels: Vec<f64>,
    /// Measurements without a result, one after the other.
    failures: usize,
    points: Vec<FrequencyPoint>,
    progress: CalibrationProgress,
}

impl LevelCalibrator {
    /// `gains` are the nominal gains of the receiver. The carrier has the offset of `front_end`.
    pub fn new(plan: LevelPlan, front_end: FrontEndConfig, gains: &[f64]) -> Result<Self, Error> {
        let mut plan = plan;
        plan.check()?;
        plan.points_mhz.sort_by(f64::total_cmp);
        plan.points_mhz.dedup();
        Ok(Self {
            progress: CalibrationProgress {
                part: CalibrationPart::Gains,
                is_measuring: false,
                is_automatic: false,
                frequency_mhz: plan.frequency_mhz,
                level_dbm: plan.start_dbm,
                readings: Vec::new(),
                measured_gains: 0,
                all_gains: gains.len(),
                message: None,
            },
            plan,
            front_end,
            generator: None,
            attempts: None,
            gains: gains.to_vec(),
            builder: GainTableBuilder::new(gains),
            sweep: Vec::new(),
            used_levels: Vec::new(),
            failures: 0,
            points: Vec::new(),
        })
    }

    /// Uses this generator, thus the user has nothing to do.
    pub fn with_generator(mut self, generator: Box<dyn Generator>) -> Self {
        self.generator = Some(generator);
        self.progress.is_automatic = true;
        self
    }

    /// Sets the generator for the next measurement.
    fn set_generator(&mut self) -> Result<(), Error> {
        const MAX_ATTEMPTS: usize = 3;
        let Some(generator) = &mut self.generator else {
            return Ok(());
        };
        let CalibrationProgress {
            part,
            frequency_mhz,
            level_dbm,
            ..
        } = self.progress;
        let count = match self.attempts {
            Some((old_part, frequency, level, count))
                if (old_part, frequency, level) == (part, frequency_mhz, level_dbm) =>
            {
                count + 1
            }
            _ => 1,
        };
        if count > MAX_ATTEMPTS {
            let message = self.progress.message.as_deref().unwrap_or_default();
            return Err(format!("The level calibration stopped. {message}").into());
        }
        self.attempts = Some((part, frequency_mhz, level_dbm, count));
        generator.set(frequency_mhz, level_dbm)?;
        self.begin(level_dbm)
    }

    /// True if `advance` has something to do.
    pub fn is_active(&self) -> bool {
        let progress = &self.progress;
        progress.is_measuring
            || (progress.is_automatic && progress.part != CalibrationPart::Complete)
    }

    pub fn progress(&self) -> &CalibrationProgress {
        &self.progress
    }

    /// Starts a measurement after the user has set the generator to the frequency and to
    /// `level_dbm`.
    pub fn begin(&mut self, level_dbm: f64) -> Result<(), Error> {
        if !(-150.0..=30.0).contains(&level_dbm) {
            return Err("the level of the generator must be from -150 to 30 dBm".into());
        }
        let progress = &mut self.progress;
        if progress.is_measuring || progress.part == CalibrationPart::Complete {
            return Ok(());
        }
        progress.is_measuring = true;
        progress.level_dbm = level_dbm;
        progress.message = None;
        if progress.part == CalibrationPart::Gains {
            progress.readings.clear();
            self.sweep.clear();
        }
        Ok(())
    }

    /// Sets the generator or makes one reading. Call this function again while the calibrator is active.
    pub fn advance(&mut self, tuner: &mut dyn Tuner, kernels: &Kernels) -> Result<(), Error> {
        if !self.is_active() {
            return Ok(());
        }
        if !self.progress.is_measuring {
            return self.set_generator();
        }
        match self.progress.part {
            CalibrationPart::Gains => self.advance_sweep(tuner, kernels),
            CalibrationPart::Frequencies => self.measure_point(tuner, kernels),
            CalibrationPart::Complete => Ok(()),
        }
    }

    /// The result, if the calibration is complete.
    pub fn result(&self, date: String) -> Option<LevelCalibration> {
        (self.progress.part == CalibrationPart::Complete).then(|| LevelCalibration {
            date,
            generator_uncertainty: self.plan.uncertainty_db,
            gains: self.gains.clone(),
            corrections: self.builder.corrections().to_vec(),
            points: self.points.clone(),
        })
    }

    fn input(&self) -> f64 {
        self.plan.to_input(self.progress.level_dbm)
    }

    fn tune(&self, tuner: &mut dyn Tuner) -> Result<(), Error> {
        let frequency = self.progress.frequency_mhz * 1e6;
        tuner.simulate_generator(frequency, self.input());
        tuner.set_center(frequency - self.front_end.carrier_offset)?;
        Ok(())
    }

    fn read(
        &mut self,
        tuner: &mut dyn Tuner,
        kernels: &Kernels,
        gain: usize,
    ) -> Result<ToneReading, Error> {
        tuner.set_gain(gain)?;
        tuner.settle()?;
        let mut reading = measure_tone(tuner, kernels, self.front_end.carrier_offset)?;
        self.progress.readings.push(ReadingEntry {
            frequency_mhz: self.progress.frequency_mhz,
            gain: self.gains[gain],
            dbfs: reading.dbfs,
            snr: reading.snr,
            offset: reading.offset,
            problem: reading.problem(),
        });
        // The measurements correct the filter of the receiver, thus the calibration must also do
        // this.
        reading.dbfs += self.front_end.corrected_loss_db();
        Ok(reading)
    }

    fn advance_sweep(&mut self, tuner: &mut dyn Tuner, kernels: &Kernels) -> Result<(), Error> {
        if self.sweep.is_empty() {
            self.tune(tuner)?;
        }
        let is_usable = |reading: &ToneReading| reading.problem().is_none();
        let reading = self.read(tuner, kernels, self.sweep.len())?;
        self.sweep.push(is_usable(&reading).then_some(reading.dbfs));
        if reading.adc.clipped() > 0 {
            // All higher gains are also too high.
            self.sweep.resize(self.gains.len(), None);
        }
        if self.sweep.len() == self.gains.len() {
            self.progress.is_measuring = false;
            self.finish_sweep();
        }
        Ok(())
    }

    fn finish_sweep(&mut self) {
        /// The user can forget to change the generator, thus one more attempt is necessary.
        const MAX_FAILURES: usize = 2;
        let level = self.progress.level_dbm;
        let result = self
            .builder
            .add_sweep(self.plan.to_input(level), &self.sweep);
        let message = match result {
            Ok(result) => {
                self.failures = 0;
                let mut message = format!("New gain settings: {}.", result.new_gains);
                if let Some(error) = result.step_error {
                    message += &format!(
                        " Step error of the generator: {error:+.2} dB. Linearity: {:.2} dB.",
                        result.spread
                    );
                }
                message
            }
            Err(error) => {
                let message = format!("This measurement is not used: {error}.");
                self.failures += 1;
                if self.used_levels.is_empty() || self.failures < MAX_FAILURES {
                    self.progress.message = Some(format!(
                        "{message} Check the connection, the frequency and the level."
                    ));
                    return;
                }
                // The dongle cannot measure this level, for example because of its noise.
                self.failures = 0;
                message
            }
        };
        self.used_levels.push(level);
        self.progress.measured_gains = self.builder.corrections().iter().flatten().count();
        self.select_next_level(message);
    }

    /// Continues with the next level, or with part 2 if no level can measure more gains.
    fn select_next_level(&mut self, message: String) {
        // A level that was used before cannot give new results.
        let next = self
            .builder
            .next_inputs()
            .into_iter()
            .map(|input| self.plan.to_generator(input))
            .find(|level| !self.used_levels.contains(level));
        let mut message = message;
        if let Some(next) = next {
            self.progress.level_dbm = next;
        } else {
            message += &self.missing_gains();
            // The first level has no step error, thus it is also the best level here.
            self.progress.level_dbm = self.used_levels[0];
            self.progress.frequency_mhz = self.plan.points_mhz[0];
            self.progress.part = CalibrationPart::Frequencies;
            self.progress.readings.clear();
        }
        self.progress.message = Some(message);
    }

    /// Tells which gains have no measurement, and what the user can do.
    fn missing_gains(&self) -> String {
        let corrections = self.builder.corrections();
        let mut text = String::new();
        if let Some(first) = corrections.iter().position(Option::is_some)
            && first > 0
        {
            text += &format!(
                " The program estimates the gains below {} dB, because the level is not sufficient \
                 for them. If you need them, use a smaller attenuator.",
                self.gains[first]
            );
        }
        if let Some(last) = corrections.iter().rposition(Option::is_some)
            && last + 1 < corrections.len()
        {
            text += &format!(
                " The program estimates the gains above {} dB, because the level is too high for \
                 them or too near to the noise. Only weak stations need these gains.",
                self.gains[last]
            );
        }
        text
    }

    fn measure_point(&mut self, tuner: &mut dyn Tuner, kernels: &Kernels) -> Result<(), Error> {
        self.progress.is_measuring = false;
        let input = self.input();
        let gain = self
            .builder
            .gain_for(input)
            .ok_or("no gain setting is applicable to this level")?;
        self.tune(tuner)?;
        let reading = self.read(tuner, kernels, gain)?;
        if let Some(problem) = reading.problem() {
            self.progress.message = Some(format!("This measurement is not used: {problem}."));
            return Ok(());
        }
        let gain_correction = self.builder.corrections()[gain].unwrap_or_default();
        self.points.push(FrequencyPoint {
            frequency: self.progress.frequency_mhz * 1e6,
            correction: input - reading.dbfs - gain_correction,
        });
        match self.plan.points_mhz.get(self.points.len()) {
            Some(&next) => self.progress.frequency_mhz = next,
            None => self.progress.part = CalibrationPart::Complete,
        }
        Ok(())
    }
}
