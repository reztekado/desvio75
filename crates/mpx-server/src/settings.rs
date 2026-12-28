//! Settings of the display program.

use mpx_dsp::FrontEndConfig;
use mpx_input::Error;
use mpx_input::profile::config_directory;
use mpx_meter::{
    AnalyzerConfig, Deemphasis, DeviationConfig, MaskDetector, MonitorChannels, MonitorConfig,
    PeakResponse, RdsConfig, ScaConfig,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Signal source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    #[default]
    RtlSdr,
    Simulator,
    SoundCard,
}

/// All settings. The program stores them in a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub source: SourceKind,
    /// Serial number of the dongle. `None` for the first one.
    pub device: Option<String>,
    /// Name of the calibration profile. `None` for the serial number.
    pub profile: Option<String>,
    pub frequency_mhz: f64,
    /// Gain in dB. `None` for the automatic selection.
    pub gain: Option<f64>,
    pub bandwidth_khz: f64,
    /// The dongle is tuned below the station by this value.
    pub offset_khz: f64,
    /// Loss before the receiver in dB.
    pub loss_db: f64,
    pub bias_tee: bool,
    pub audio: AudioSettings,
    pub sound_card: Option<String>,
    pub sound_card_rate: u32,
    /// Deviation in kHz for the full range of the sound card.
    pub sound_card_full_scale_khz: f64,
    /// Starts with 0.
    pub sound_card_channel: usize,
    pub deemphasis: Deemphasis,
    pub peak_response: PeakResponse,
    pub limit_60khz: bool,
    pub practical_rds: bool,
    pub rds2: bool,
    pub sca_khz: Vec<f64>,
    pub mask_detector: MaskDetector,
    /// The display compares the MPX power with this value in dBr. ITU-R BS.412 specifies 0 dBr.
    pub power_limit_db: f64,
}

/// Settings for listening. They have no effect on the measurements.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// Identifier of the audio output. `None` for the standard output.
    pub output: Option<String>,
    pub channels: MonitorChannels,
    /// `None` for no low-pass filter.
    pub low_pass_khz: Option<f64>,
    /// Deviation in kHz for a peak of 0 dBFS at the highest volume.
    pub full_scale_khz: f64,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            output: None,
            channels: MonitorChannels::default(),
            low_pass_khz: Some(15.0),
            full_scale_khz: 75.0,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: SourceKind::default(),
            device: None,
            profile: None,
            frequency_mhz: 100.0,
            gain: None,
            bandwidth_khz: 300.0,
            offset_khz: 300.0,
            loss_db: 0.0,
            bias_tee: false,
            audio: AudioSettings::default(),
            sound_card: None,
            sound_card_rate: 192_000,
            sound_card_full_scale_khz: 75.0,
            sound_card_channel: 0,
            deemphasis: Deemphasis::default(),
            peak_response: PeakResponse::default(),
            limit_60khz: false,
            practical_rds: false,
            rds2: false,
            sca_khz: Vec::new(),
            mask_detector: MaskDetector::default(),
            power_limit_db: 0.0,
        }
    }
}

impl Settings {
    const MAX_SCA: usize = 2;

    /// Checks all values, because they can come from a file or from the display.
    pub fn check(&self) -> Result<(), Error> {
        let in_range = |name: &str, value: f64, min: f64, max: f64| -> Result<(), Error> {
            if (min..=max).contains(&value) {
                Ok(())
            } else {
                Err(format!("{name} must be from {min} to {max}").into())
            }
        };
        in_range("the frequency in MHz", self.frequency_mhz, 24.0, 1700.0)?;
        self.front_end().check()?;
        in_range(
            "the audio low-pass filter in kHz",
            self.monitor().low_pass / 1e3,
            15.0,
            MonitorConfig::FULL_BANDWIDTH / 1e3,
        )?;
        in_range(
            "the audio deviation for 0 dB in kHz",
            self.audio.full_scale_khz,
            10.0,
            300.0,
        )?;
        in_range(
            "the MPX power limit in dBr",
            self.power_limit_db,
            -12.0,
            12.0,
        )?;
        in_range("the loss in dB", self.loss_db, -60.0, 120.0)?;
        in_range("the gain in dB", self.gain.unwrap_or(0.0), -20.0, 100.0)?;
        in_range(
            "the full scale in kHz",
            self.sound_card_full_scale_khz,
            1.0,
            10_000.0,
        )?;
        if self.sca_khz.len() > Self::MAX_SCA {
            return Err("two SCA subcarriers are the maximum".into());
        }
        if !self.sca().iter().all(ScaConfig::is_valid) {
            return Err("an SCA frequency must be from 41 to 92 kHz".into());
        }
        Ok(())
    }

    fn sca(&self) -> Vec<ScaConfig> {
        let config = |khz: &f64| ScaConfig {
            frequency: khz * 1e3,
            ..Default::default()
        };
        self.sca_khz.iter().map(config).collect()
    }

    /// Settings of the receiver path. The offset is the nominal one.
    pub fn front_end(&self) -> FrontEndConfig {
        FrontEndConfig {
            carrier_offset: self.offset_khz * 1e3,
            bandwidth: self.bandwidth_khz * 1e3,
            correct_rtl_filter: self.source == SourceKind::RtlSdr,
        }
    }

    /// True if the measurements can continue with the new settings.
    pub fn measures_the_same_as(&self, new: &Self) -> bool {
        let unchanged = Self {
            audio: new.audio.clone(),
            power_limit_db: new.power_limit_db,
            ..self.clone()
        };
        unchanged == *new
    }

    pub fn monitor(&self) -> MonitorConfig {
        let low_pass = self.audio.low_pass_khz.map(|khz| khz * 1e3);
        MonitorConfig {
            channels: self.audio.channels,
            low_pass: low_pass.unwrap_or(MonitorConfig::FULL_BANDWIDTH),
            deemphasis: self.deemphasis,
        }
    }

    /// Settings of the measurements, without those of the receiver.
    pub fn analyzer(&self) -> AnalyzerConfig {
        AnalyzerConfig {
            deviation: DeviationConfig {
                response: self.peak_response,
                limit_to_60_khz: self.limit_60khz,
            },
            deemphasis: self.deemphasis,
            rds: RdsConfig {
                crest_factor: if self.practical_rds {
                    RdsConfig::PRACTICAL_CREST_FACTOR
                } else {
                    RdsConfig::THEORETICAL_CREST_FACTOR
                },
            },
            rds2: self.rds2,
            sca: self.sca(),
            ..Default::default()
        }
    }

    fn path() -> Result<PathBuf, Error> {
        Ok(config_directory()?.join("display.json"))
    }

    /// Reads the stored settings. If there are no correct settings, uses the default values.
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| Ok(fs::read_to_string(path)?))
            .and_then(|text| Ok(serde_json::from_str::<Self>(&text)?))
            .and_then(|settings| settings.check().map(|()| settings))
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), Error> {
        let path = Self::path()?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        Ok(fs::write(path, serde_json::to_string_pretty(self)?)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_values_are_rejected() {
        assert!(Settings::default().check().is_ok());
        let wrong: [fn(&mut Settings); 9] = [
            |s| s.frequency_mhz = f64::NAN,
            |s| s.frequency_mhz = 5.0,
            |s| s.bandwidth_khz = 1000.0,
            |s| s.offset_khz = 900.0,
            |s| s.audio.low_pass_khz = Some(30.0),
            |s| s.power_limit_db = 20.0,
            |s| s.audio.full_scale_khz = 0.0,
            |s| s.sca_khz = vec![20.0],
            |s| s.sca_khz = vec![67.0; 3],
        ];
        for change in wrong {
            let mut settings = Settings::default();
            change(&mut settings);
            assert!(settings.check().is_err(), "{settings:?}");
        }
    }

    #[test]
    fn missing_values_have_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"frequency_mhz": 104.5}"#).unwrap();
        assert_eq!(settings.frequency_mhz, 104.5);
        assert_eq!(settings.bandwidth_khz, 300.0);
    }
}
