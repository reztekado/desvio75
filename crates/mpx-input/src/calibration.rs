//! Calibration of the input level with a signal generator.
//!
//! The *correction* of a gain setting is the input level in dBµV minus the reading in dBFS.
//! One generator level cannot measure all gains, because the range of the 8-bit converter is too
//! small. Thus there are some sweeps with different levels, which have gains in common.

use crate::Error;
use crate::level::{ToneReading, measure_tone};
use crate::tuner::Tuner;
use mpx_dsp::Kernels;
use std::fmt;

/// Reading of the first suitable gain in the next sweep.
const HIGH_READING: f64 = -4.0;
const LOW_READING: f64 = -23.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalibrationError {
    /// No gain gave a valid reading.
    NoReading,
    /// The sweep has no gain in common with the sweeps before it.
    NoOverlap,
}

impl fmt::Display for CalibrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoReading => "no gain setting gave a valid reading",
            Self::NoOverlap => "this level has no gain setting in common with the levels before it",
        })
    }
}

impl std::error::Error for CalibrationError {}

/// Measures the level of a tone with each gain, from the lowest to the highest gain. A gain
/// without a valid reading is `None`.
pub fn sweep_gains(
    tuner: &mut dyn Tuner,
    kernels: &Kernels,
    carrier: f64,
    mut progress: impl FnMut(usize, &ToneReading),
) -> Result<Vec<Option<f64>>, Error> {
    let count = tuner.gains().len();
    let mut readings = vec![None; count];
    for (index, result) in readings.iter_mut().enumerate() {
        tuner.set_gain(index)?;
        tuner.settle()?;
        let reading = measure_tone(tuner, kernels, carrier)?;
        progress(index, &reading);
        if reading.problem().is_none() {
            *result = Some(reading.dbfs);
        } else if reading.adc.clipped() > 0 {
            // All higher gains are also too high.
            break;
        }
    }
    Ok(readings)
}

/// Result of one sweep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SweepResult {
    /// Gains that were measured for the first time.
    pub new_gains: usize,
    /// Level step of the generator that the receiver measured, minus the nominal step, in dB.
    /// `None` for the first sweep.
    pub step_error: Option<f64>,
    /// Highest difference between the common gains in dB. It shows the linearity.
    pub spread: f64,
}

/// Puts the sweeps together.
#[derive(Clone, Debug)]
pub struct GainTableBuilder {
    nominal: Vec<f64>,
    corrections: Vec<Option<f64>>,
}

impl GainTableBuilder {
    /// `nominal` is the list of the nominal gains in dB.
    pub fn new(nominal: &[f64]) -> Self {
        Self {
            nominal: nominal.to_vec(),
            corrections: vec![None; nominal.len()],
        }
    }

    /// Adds a sweep. `input` is the level at the receiver in dBµV. The first sweep sets the
    /// absolute level. The others are aligned to it, thus a step error of the generator has no
    /// effect.
    pub fn add_sweep(
        &mut self,
        input: f64,
        readings: &[Option<f64>],
    ) -> Result<SweepResult, CalibrationError> {
        let new: Vec<Option<f64>> = readings.iter().map(|r| r.map(|r| input - r)).collect();
        if new.iter().all(Option::is_none) {
            return Err(CalibrationError::NoReading);
        }
        let differences: Vec<f64> = self
            .corrections
            .iter()
            .zip(&new)
            .filter_map(|(old, new)| Some(new.as_ref()? - old.as_ref()?))
            .collect();
        let is_first = self.corrections.iter().all(Option::is_none);
        if differences.is_empty() && !is_first {
            return Err(CalibrationError::NoOverlap);
        }
        let mean = differences.iter().sum::<f64>() / differences.len().max(1) as f64;
        let mut new_gains = 0;
        for (correction, new) in self.corrections.iter_mut().zip(new) {
            if correction.is_none() && new.is_some() {
                *correction = new.map(|new| new - mean);
                new_gains += 1;
            }
        }
        Ok(SweepResult {
            new_gains,
            step_error: (!is_first).then_some(-mean),
            spread: differences
                .iter()
                .map(|d| (d - mean).abs())
                .fold(0.0, f64::max),
        })
    }

    /// Input levels in dBµV that can measure more gains, with the best one first. The list is
    /// empty if all gains are measured, or before the first sweep.
    pub fn next_inputs(&self) -> Vec<f64> {
        let known = |index: &Option<f64>| index.is_some();
        let first = self.corrections.iter().position(known);
        let last = self.corrections.iter().rposition(known);
        // The known gain at the edge must also be in the next sweep.
        let input = |index: usize, reading: f64| Some(self.corrections[index]? + reading);
        let for_lower = first
            .filter(|&first| first > 0)
            .and_then(|first| input(first, HIGH_READING));
        let for_higher = last
            .filter(|&last| last + 1 < self.corrections.len())
            .and_then(|last| input(last, LOW_READING));
        for_lower.into_iter().chain(for_higher).collect()
    }

    pub fn corrections(&self) -> &[Option<f64>] {
        &self.corrections
    }

    /// The measured gain in the center of a level, for the measurements at other frequencies.
    pub fn gain_for(&self, input: f64) -> Option<usize> {
        const CENTER: f64 = -10.0;
        let distance = |index: usize| {
            let correction = self.corrections[index]?;
            Some((input - correction - CENTER).abs())
        };
        (0..self.nominal.len())
            .filter_map(|index| Some((index, distance(index)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }
}
