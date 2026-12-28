//! Power spectrum of complex signals.

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f64::consts::TAU;
use std::sync::Arc;

/// Mean power spectrum. The sum of all values is the mean power of the signal.
pub struct PowerSpectrum {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buffer: Vec<Complex32>,
    scratch: Vec<Complex32>,
    /// Number of samples in `buffer`.
    filled: usize,
    power: Vec<f64>,
    count: u32,
}

impl PowerSpectrum {
    /// A sine wave appears in this number of values on each side of its frequency.
    pub const LOBE: usize = 4;

    pub fn new(len: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(len);
        // Blackman-Harris window with four terms. Its side lobes are below -92 dB.
        let window = (0..len)
            .map(|n| TAU * n as f64 / len as f64)
            .map(|x| {
                0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
            })
            .map(|x| x as f32)
            .collect();
        Self {
            scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
            fft,
            window,
            buffer: vec![Complex32::default(); len],
            filled: 0,
            power: vec![0.0; len],
            count: 0,
        }
    }

    pub fn push(&mut self, i: f32, q: f32) {
        self.buffer[self.filled] = Complex32::new(i, q) * self.window[self.filled];
        self.filled += 1;
        if self.filled < self.buffer.len() {
            return;
        }
        self.filled = 0;
        self.fft
            .process_with_scratch(&mut self.buffer, &mut self.scratch);
        for (power, value) in self.power.iter_mut().zip(&self.buffer) {
            *power += f64::from(value.norm_sqr());
        }
        self.count += 1;
    }

    /// Mean spectrum of all complete blocks. The value for 0 Hz is first, and the negative
    /// frequencies are in the second half. `None` if no block is complete.
    pub fn mean(&self) -> Option<Vec<f64>> {
        let window_power: f64 = self.window.iter().map(|&w| f64::from(w).powi(2)).sum();
        let scale = 1.0 / (window_power * self.power.len() as f64 * f64::from(self.count));
        (self.count > 0).then(|| self.power.iter().map(|p| p * scale).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_has_the_correct_power_at_all_frequencies() {
        let len = 1024;
        for bin in [100.0, 100.3, 100.5, -200.7] {
            let mut spectrum = PowerSpectrum::new(len);
            for n in 0..3 * len {
                let angle = TAU * bin * n as f64 / len as f64;
                spectrum.push((0.25 * angle.cos()) as f32, (0.25 * angle.sin()) as f32);
            }
            let mean = spectrum.mean().unwrap();
            let center = (bin.round() as i64).rem_euclid(len as i64) as usize;
            let near: f64 = mean[center - PowerSpectrum::LOBE..=center + PowerSpectrum::LOBE]
                .iter()
                .sum();
            assert!((near / 0.0625 - 1.0).abs() < 1e-5, "{bin}: {near}");
        }
    }
}
