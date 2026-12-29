//! Known parts of the signals from GSM and LTE base stations.
//!
//! GSM: 3GPP TS 45.002 and 45.004. LTE: 3GPP TS 36.211.

use rustfft::num_complex::Complex64;
use std::f64::consts::PI;

/// Bits in each second of a GSM signal.
pub const GSM_BIT_RATE: f64 = 1_625_000.0 / 6.0;
/// Frequency of the GSM correction burst above the carrier: a sine wave for 148 bits.
pub const GSM_TONE: f64 = GSM_BIT_RATE / 4.0;
/// Duration of a GSM frame with 8 time slots in seconds.
pub const GSM_FRAME: f64 = 8.0 * 156.25 / GSM_BIT_RATE;

/// Distance between the LTE subcarriers in Hz.
pub const LTE_SPACING: f64 = 15e3;
/// Duration of an LTE time slot with 7 symbols in seconds.
pub const LTE_SLOT: f64 = 0.5e-3;
/// Duration of the cyclic prefix of an LTE symbol, but not of the first one in a slot.
pub const LTE_PREFIX: f64 = 144.0 / 30.72e6;
/// Roots of the three primary synchronization signals. One of them is in the last symbol of the
/// slots 0 and 10 of each frame.
pub const LTE_ROOTS: [u32; 3] = [25, 29, 34];

/// Subcarriers of a primary synchronization signal, with their numbers from -31 to 31 without 0.
pub fn lte_sync(root: u32) -> impl Iterator<Item = (i32, Complex64)> {
    (-31..=31).filter(|&k| k != 0).map(move |k| {
        // The sequence has 63 values. The one in the middle is not transmitted.
        let n = f64::from(k + 31);
        let phase = -PI * f64::from(root) * n * (n + 1.0) / 63.0;
        (k, Complex64::from_polar(1.0, phase))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formula of the standard has two parts, for the values 0 to 30 and 31 to 61.
    #[test]
    fn sync_agrees_with_the_standard() {
        for root in LTE_ROOTS {
            let values: Vec<_> = lte_sync(root).collect();
            assert_eq!(values.len(), 62);
            for (n, (_, value)) in values.into_iter().enumerate() {
                let x = n as f64;
                let product = if n <= 30 {
                    x * (x + 1.0)
                } else {
                    (x + 1.0) * (x + 2.0)
                };
                let expected = Complex64::from_polar(1.0, -PI * f64::from(root) * product / 63.0);
                assert!((value - expected).norm() < 1e-9);
            }
        }
    }
}
