//! Scan of the FM band, and search for harmonics, for the best frequency offset and for the clock error.
//!
//! The measurements interrupt the normal operation of the receiver. Each call of `advance` does a
//! small part, thus the program can react to commands.

mod band;
mod clock;
mod comparison;
mod harmonics;
mod offset;
mod snapshot;

pub use band::{BandScan, Carrier, ScanOptions, ScanPlan, ScanResult, Station};
pub use clock::{ClockResult, ClockSearch, ClockStation, MobileNetwork};
pub use comparison::{Change, KnownStation, compare};
pub use harmonics::{Harmonic, HarmonicOrigin, HarmonicResult, HarmonicSearch};
pub use offset::{OffsetPoint, OffsetResult, OffsetSearch};

fn db(ratio: f64) -> f64 {
    10.0 * ratio.max(1e-15).log10()
}
