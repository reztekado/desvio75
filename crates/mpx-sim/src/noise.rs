//! Pseudo-random numbers. The same seed always gives the same signal.

use std::f64::consts::TAU;

/// SplitMix64 generator.
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Two independent values with a normal distribution and a standard deviation of 1.
    pub fn gaussian_pair(&mut self) -> [f64; 2] {
        // The first value is from more than 0 to 1, because the logarithm of 0 is not defined.
        let uniform = |x: u64| ((x >> 11) + 1) as f64 / (1u64 << 53) as f64;
        let radius = (-2.0 * uniform(self.next_u64()).ln()).sqrt();
        let (sin, cos) = (TAU * uniform(self.next_u64())).sin_cos();
        [radius * cos, radius * sin]
    }
}
