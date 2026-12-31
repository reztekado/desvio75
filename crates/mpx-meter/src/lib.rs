//! Measurements on FM broadcast signals.
//!
//! [`Analyzer`] receives the samples and makes a [`Report`] at any time. All deviations are
//! peak values in Hz, and all phases are in degrees.

mod analyzer;
mod biquad;
mod carrier;
mod condition;
mod deviation;
mod emission;
mod inspection;
mod interval;
mod loudness;
mod mask;
mod monitor;
mod pilot;
mod power;
mod punch;
mod range;
pub mod rds;
mod reflection;
mod sca;
mod speech;
mod stereo;
mod test_tone;
mod window;

pub use analyzer::{Analyzer, AnalyzerConfig, BlockSignals, Report};
pub use condition::{ConditionMeter, Finding, Origin, Severity, Surroundings, find_problems};
pub use deviation::{
    DeviationConfig, DeviationReport, DeviationStatistics, PeakResponse, SM1268_LIMIT,
    SM1268_MAX_FRACTION, SURE_BELOW_LIMIT,
};
pub use emission::{EMISSION_LIMITS, EmissionReport};
pub use inspection::{
    Assessment, Check, Conditions, INSPECTION_SECONDS, Inspection, Point, Results, Standard,
    Status, Verdict, assess,
};
pub use interval::{IntervalMeter, IntervalReport};
pub use loudness::LoudnessReport;
pub use mask::{MASK, MASK_SECONDS, MaskDetector, MaskMeter, MaskReport, mask_level};
pub use monitor::{Monitor, MonitorChannels, MonitorConfig};
pub use pilot::PilotReport;
pub use power::PowerReport;
pub use punch::PunchReport;
pub use range::Range;
pub use rds::{RdsConfig, RdsReport, RdsStatus};
pub use reflection::ReflectionReport;
pub use sca::{ScaConfig, ScaReport};
pub use speech::{SpeechNetworks, SpeechReport};
pub use stereo::{Deemphasis, LevelReport, StereoReport};
pub use test_tone::{SineReport, SquareReport, TestTone, TestToneMeter};

/// Deviation that is equal to 100% modulation.
pub const FULL_DEVIATION: f64 = 75e3;

/// The slow measurements process blocks of this duration.
pub(crate) const BLOCK_TIME: f64 = 0.05;
pub(crate) const BLOCKS_PER_SECOND: usize = 20;

/// Level in dB relative to a sine wave with a peak deviation of 75 kHz.
pub(crate) fn rms_to_db(rms: f64) -> f64 {
    20.0 * (rms * std::f64::consts::SQRT_2 / FULL_DEVIATION).log10()
}
