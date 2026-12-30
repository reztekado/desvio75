//! Signal processing for FM broadcast measurements.
//!
//! The time-critical functions are in [`kernels`]. Each one is written once and compiled for
//! several instruction sets. All other modules use them through [`Kernels`].

pub mod filter;
pub mod fir;
pub mod frontend;
pub mod kernels;
pub mod mobile;
pub mod nco;
pub mod rds;
pub mod resample;
pub mod spectrum;
pub mod subband;
pub mod tone;
pub mod transient;

pub use frontend::{FrontEnd, FrontEndConfig};
pub use kernels::{Kernels, SimdLevel, Stats};
pub use rustfft::num_complex::Complex64;
pub use subband::{Subband, SubbandConfig};
