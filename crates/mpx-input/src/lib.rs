//! Signal sources, and the calibration of the input level.

pub mod calibration;
pub mod level;
pub mod mpx_file;
pub mod profile;
pub mod simulator;
pub mod sound_card;
pub mod tuner;

pub use calibration::{CalibrationError, GainTableBuilder};
pub use level::{AdcMeter, ToneReading, measure_tone};
pub use profile::{InputLevel, InputStatus, LevelStatus, Profile};
pub use simulator::SimulatedTuner;
pub use tuner::{RtlSdr, Tuner, select_gain};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Difference between dBµV and dBm in a system with 50 ohms: 10 log10(50 * 1e12 / 1000).
pub const DBUV_MINUS_DBM: f64 = 106.9897;
