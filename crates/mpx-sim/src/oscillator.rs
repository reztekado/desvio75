//! Sine wave oscillator that rotates a complex value.

use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug)]
pub struct Oscillator {
    sin: f64,
    cos: f64,
    step_sin: f64,
    step_cos: f64,
}

impl Oscillator {
    /// `phase` is in radians.
    pub fn new(frequency: f64, phase: f64, rate: f64) -> Self {
        let (sin, cos) = phase.sin_cos();
        let (step_sin, step_cos) = (TAU * frequency / rate).sin_cos();
        Self {
            sin,
            cos,
            step_sin,
            step_cos,
        }
    }

    /// The sine of the current phase. Then moves the phase by one step.
    pub fn next_value(&mut self) -> f64 {
        let (sin, cos) = (self.sin, self.cos);
        // Keeps the amplitude at 1 in spite of rounding errors.
        let correction = 1.5 - 0.5 * (sin * sin + cos * cos);
        self.sin = (sin * self.step_cos + cos * self.step_sin) * correction;
        self.cos = (cos * self.step_cos - sin * self.step_sin) * correction;
        sin
    }
}
