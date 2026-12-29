//! FM broadcast signals with exactly known values.
//!
//! [`MpxGenerator`] makes the MPX signal and [`FmGenerator`] the receiver samples. The FM phase
//! is continuous, as in a real transmitter. A simple sample-by-sample modulator would increase
//! high modulation frequencies by the same quantity that a phase-difference demodulator loses,
//! and this would hide an error of the demodulator.

pub mod calibrator;
mod fm;
pub mod mobile;
mod mpx;
mod noise;
mod oscillator;
pub mod presets;
pub mod rds;

pub use fm::{AmTone, Echo, FmConfig, FmGenerator, Noise};
pub use mobile::{BaseStation, Network};
pub use mpx::{MpxConfig, MpxGenerator, Pilot, RdsCarrier, Sca, Tone};
pub use presets::{PRESETS, Preset};

/// Deviation that is equal to 100% modulation.
pub const FULL_DEVIATION: f64 = 75e3;
