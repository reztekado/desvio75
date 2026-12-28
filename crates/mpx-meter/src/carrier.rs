//! Carrier offset: the mean value of the demodulated signal.

use crate::BLOCKS_PER_SECOND;
use crate::window::Window;
use std::f64::consts::{FRAC_PI_2, TAU};

/// The window has a length of four blocks.
const WINDOW_BLOCKS: usize = 4;

/// Measures the mean value. A Hann window of 200 ms prevents that bass tones, which do not have
/// a full number of periods in the measurement time, change the result.
#[derive(Clone, Debug)]
pub struct CarrierMeter {
    /// Cosine and sine of the window for one block.
    table: Vec<[f64; 2]>,
    /// Sums of one block: samples, samples * cosine and samples * sine.
    blocks: Window<[f64; 3]>,
    means: Window<f64>,
}

impl CarrierMeter {
    pub fn new(block_len: usize) -> Self {
        let step = TAU / (WINDOW_BLOCKS * block_len) as f64;
        let table = (0..block_len)
            .map(|n| (step * (n as f64 + 0.5)).sin_cos())
            .map(|(sin, cos)| [cos, sin])
            .collect();
        Self {
            table,
            blocks: Window::new(WINDOW_BLOCKS),
            means: Window::new(BLOCKS_PER_SECOND),
        }
    }

    pub fn process(&mut self, block: &[f32]) {
        let mut sums = [0.0; 3];
        for (&x, [cos, sin]) in block.iter().zip(&self.table) {
            let x = f64::from(x);
            sums[0] += x;
            sums[1] += x * cos;
            sums[2] += x * sin;
        }
        self.blocks.push(sums);
        if self.blocks.is_full() {
            // Each block is a quarter of the window, thus its angle starts 90 degrees later.
            let quarters = self.blocks.iter().zip(0..);
            let sum: f64 = quarters
                .map(|([sum, cos, sin], n)| {
                    let (s, c) = (FRAC_PI_2 * f64::from(n)).sin_cos();
                    sum - (cos * c - sin * s)
                })
                .sum();
            self.means.push(sum / (WINDOW_BLOCKS * block.len()) as f64);
        }
    }

    /// Mean offset of the last second. `None` until one second is complete.
    pub fn offset(&self) -> Option<f64> {
        self.means
            .mean_of(|mean| mean)
            .filter(|_| self.means.is_full())
    }
}
