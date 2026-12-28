//! Oscillator that moves a signal in frequency.

use crate::kernels::{Kernels, MIX_BLOCK};
use std::f64::consts::TAU;

/// Frequency shifter. The phase is calculated again for each block with 64-bit values, thus
/// rounding errors do not increase with time.
#[derive(Clone, Debug)]
pub struct Mixer {
    kernels: Kernels,
    table: [[f32; MIX_BLOCK]; 2],
    /// Turns per sample.
    step: f64,
    /// Turns, from 0 to 1.
    phase: f64,
}

impl Mixer {
    /// A positive `shift` moves the signal to a higher frequency.
    pub fn new(kernels: Kernels, shift: f64, sample_rate: f64) -> Self {
        let step = shift / sample_rate;
        let angle = |n: usize| TAU * (step * n as f64).fract();
        Self {
            kernels,
            table: [
                std::array::from_fn(|n| angle(n).cos() as f32),
                std::array::from_fn(|n| angle(n).sin() as f32),
            ],
            step,
            phase: 0.0,
        }
    }

    pub fn process(&mut self, i: &mut [f32], q: &mut [f32]) {
        for (i, q) in i.chunks_mut(MIX_BLOCK).zip(q.chunks_mut(MIX_BLOCK)) {
            let (sin, cos) = (TAU * self.phase).sin_cos();
            self.kernels
                .mix(i, q, &self.table, [cos as f32, sin as f32]);
            self.phase = (self.phase + self.step * i.len() as f64).rem_euclid(1.0);
        }
    }
}
