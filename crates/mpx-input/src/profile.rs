//! Stored calibration of a receiver.

use crate::{DBUV_MINUS_DBM, Error};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

/// Error of the measurement method: gain changes with frequency and temperature.
const METHOD_UNCERTAINTY: f64 = 0.5;
/// Distance from the calibrated frequencies in Hz where the calibration is still valid.
const FREQUENCY_MARGIN: f64 = 2e6;

/// Correction at one frequency.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrequencyPoint {
    /// Frequency in Hz.
    pub frequency: f64,
    /// Difference from the gain table in dB.
    pub correction: f64,
}

/// Calibration of one receiver.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// Error of the clock in parts per million.
    #[serde(default)]
    pub ppm: Option<f64>,
    #[serde(default)]
    pub level: Option<LevelCalibration>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevelCalibration {
    /// Date of the calibration.
    pub date: String,
    /// Uncertainty of the generator level in dB.
    pub generator_uncertainty: f64,
    /// Nominal gains in dB.
    pub gains: Vec<f64>,
    /// Input level in dBµV minus the reading in dBFS, for each gain.
    pub corrections: Vec<Option<f64>>,
    /// Correction for the frequency, with increasing frequencies.
    pub points: Vec<FrequencyPoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LevelStatus {
    Calibrated,
    /// The frequency or the gain is outside the calibrated range.
    Estimated,
}

/// Level at the antenna connector of the receiver.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct InputLevel {
    pub dbuv: f64,
    pub dbm: f64,
    pub status: LevelStatus,
    /// Uncertainty in dB. `None` for an estimated value.
    pub uncertainty: Option<f64>,
}

/// Condition of the signal source.
#[derive(Clone, Debug, Default, Serialize)]
pub struct InputStatus {
    /// `None` if the receiver is not calibrated.
    pub level: Option<InputLevel>,
    /// Gain of the receiver in dB.
    pub gain: Option<f64>,
    pub converter_peak_dbfs: f64,
    pub clipped_percent: f64,
    pub lost_seconds: f64,
}

impl LevelCalibration {
    /// Input level for a reading in dBFS. `external_loss` is the loss of cables and attenuators
    /// before the receiver in dB. `None` if the gain is not known.
    pub fn input_level(
        &self,
        dbfs: f64,
        gain: f64,
        frequency: f64,
        external_loss: f64,
    ) -> Option<InputLevel> {
        let index = self.gains.iter().position(|g| (g - gain).abs() < 0.05)?;
        let (gain_correction, has_gain) = match self.corrections[index] {
            Some(correction) => (correction, true),
            None => (self.estimated_correction(index)?, false),
        };
        let (point_correction, has_frequency) = self.frequency_correction(frequency);
        let dbuv = dbfs + gain_correction + point_correction + external_loss;
        let is_calibrated = has_gain && has_frequency;
        Some(InputLevel {
            dbuv,
            dbm: dbuv - DBUV_MINUS_DBM,
            status: if is_calibrated {
                LevelStatus::Calibrated
            } else {
                LevelStatus::Estimated
            },
            uncertainty: is_calibrated
                .then(|| self.generator_uncertainty.hypot(METHOD_UNCERTAINTY)),
        })
    }

    /// Uses the nearest measured gain and the nominal gain difference.
    fn estimated_correction(&self, index: usize) -> Option<f64> {
        let nearest = (0..self.gains.len())
            .filter(|&n| self.corrections[n].is_some())
            .min_by_key(|n| n.abs_diff(index))?;
        Some(self.corrections[nearest]? + self.gains[nearest] - self.gains[index])
    }

    /// Correction for a frequency, and true if the frequency is in the calibrated range.
    fn frequency_correction(&self, frequency: f64) -> (f64, bool) {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return (0.0, false);
        };
        let range = first.frequency - FREQUENCY_MARGIN..=last.frequency + FREQUENCY_MARGIN;
        let limited = frequency.clamp(first.frequency, last.frequency);
        let correction = self
            .points
            .windows(2)
            .find(|w| limited <= w[1].frequency)
            .map_or(last.correction, |w| {
                let part = (limited - w[0].frequency) / (w[1].frequency - w[0].frequency);
                w[0].correction + part * (w[1].correction - w[0].correction)
            });
        (correction, range.contains(&frequency))
    }
}

impl Profile {
    /// File of the profile with this name. Usually, the name is the serial number.
    pub fn path(name: &str) -> Result<PathBuf, Error> {
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let safe = if safe.is_empty() { "default" } else { &safe };
        Ok(config_directory()?
            .join("receivers")
            .join(format!("{safe}.json")))
    }

    /// Reads a profile. A receiver without a file has an empty profile.
    pub fn load(name: &str) -> Result<Self, Error> {
        let path = Self::path(name)?;
        match fs::read_to_string(&path) {
            Ok(text) => {
                let profile: Self = serde_json::from_str(&text)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                match &profile.level {
                    Some(level) if level.gains.len() != level.corrections.len() => {
                        Err(format!("{}: the gain table is not complete", path.display()).into())
                    }
                    _ => Ok(profile),
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display()).into()),
        }
    }

    /// Writes the profile and gives its path.
    pub fn save(&self, name: &str) -> Result<PathBuf, Error> {
        let path = Self::path(name)?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        // A new file replaces the old one only when it is complete.
        let temporary = path.with_extension("new");
        fs::write(&temporary, serde_json::to_string_pretty(self)?)?;
        fs::rename(&temporary, &path)?;
        Ok(path)
    }
}

/// Directory for the settings of this program.
pub fn config_directory() -> Result<PathBuf, Error> {
    let variable = |name| env::var_os(name).filter(|value| !value.is_empty());
    let base = if cfg!(windows) {
        variable("APPDATA").map(PathBuf::from)
    } else {
        variable("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| variable("HOME").map(|home| PathBuf::from(home).join(".config")))
    };
    Ok(base
        .ok_or("there is no directory for settings")?
        .join("mpx"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calibration() -> LevelCalibration {
        LevelCalibration {
            date: "2026-12-28".to_owned(),
            generator_uncertainty: 1.2,
            gains: vec![0.0, 10.0, 20.0],
            corrections: vec![None, Some(95.0), Some(84.0)],
            points: [(88e6, 0.0), (98e6, 0.5), (108e6, -0.5)]
                .map(|(frequency, correction)| FrequencyPoint {
                    frequency,
                    correction,
                })
                .into(),
        }
    }

    #[test]
    fn calculates_the_input_level() {
        let level = calibration().input_level(-10.0, 20.0, 93e6, 3.0).unwrap();
        assert!((level.dbuv - 77.25).abs() < 1e-9);
        assert!((level.dbm + 29.7397).abs() < 1e-9);
        assert_eq!(level.status, LevelStatus::Calibrated);
        assert_eq!(level.uncertainty, Some(1.3));
    }

    #[test]
    fn values_outside_the_range_are_estimated() {
        let calibration = calibration();
        let far = calibration.input_level(-10.0, 20.0, 120e6, 0.0).unwrap();
        assert_eq!((far.dbuv, far.status), (73.5, LevelStatus::Estimated));
        let gain = calibration.input_level(-10.0, 0.0, 88e6, 0.0).unwrap();
        assert_eq!((gain.dbuv, gain.status), (95.0, LevelStatus::Estimated));
        assert_eq!(gain.uncertainty, None);
        assert!(calibration.input_level(-10.0, 5.0, 88e6, 0.0).is_none());
    }

    #[test]
    fn file_names_have_no_special_characters() {
        let path = Profile::path("../a b").unwrap();
        assert!(path.ends_with("receivers/___a_b.json"), "{path:?}");
    }

    #[test]
    fn profile_has_the_same_values_after_storage() {
        let profile = Profile {
            ppm: Some(-0.7),
            level: Some(calibration()),
        };
        let text = serde_json::to_string(&profile).unwrap();
        assert_eq!(serde_json::from_str::<Profile>(&text).unwrap(), profile);
        assert_eq!(
            serde_json::from_str::<Profile>("{}").unwrap(),
            Profile::default()
        );
    }
}
