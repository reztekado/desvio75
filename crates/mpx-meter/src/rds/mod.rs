//! RDS and RDS2 receiver: level, phase, bits, blocks and data.

mod decoder;
mod receiver;
mod sync;

pub use decoder::{OtherNetwork, RadioTextPlus, RdsData, encode_text};
pub use receiver::{RdsConfig, RdsReceiver, RdsReport, RdsStatus};
pub use sync::{Group, Synchronizer};
