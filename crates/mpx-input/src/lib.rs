//! Signal sources, and the calibration of the input level.

pub mod calibration;
pub mod level;
pub mod level_calibration;
pub mod mpx_file;
pub mod profile;
pub mod receiver_test;
pub mod sample_file;
pub mod signal_meter;
pub mod simulator;
pub mod sound_card;
pub mod tinysa;
pub mod tuner;

pub use calibration::{CalibrationError, GainTableBuilder, clock_error};
pub use level::{AdcMeter, ToneReading, measure_tone};
pub use level_calibration::{CalibrationProgress, Generator, LevelCalibrator, LevelPlan};
pub use profile::{InputLevel, InputStatus, LevelStatus, Profile};
pub use receiver_test::{ConnectionResult, ConnectionTest, GainResult, GainTest};
pub use signal_meter::{SignalMeter, SignalReport};
pub use simulator::SimulatedTuner;
pub use tinysa::TinySa;
pub use tuner::{HIGHEST_PEAK, RtlSdr, Tuner, select_gain, select_gain_from};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Difference between dBµV and dBm in a system with 50 ohms: 10 log10(50 * 1e12 / 1000).
pub const DBUV_MINUS_DBM: f64 = 106.9897;
