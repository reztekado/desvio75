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
    highest: Vec<f32>,
    count: u32,
}

impl PowerSpectrum {
    /// A sine wave appears in this number of values on each side of its frequency.
    pub const LOBE: usize = 4;

    pub fn new(len: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(len);
        Self {
            scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
            fft,
            window: blackman_harris(len),
            buffer: vec![Complex32::default(); len],
            filled: 0,
            power: vec![0.0; len],
            highest: vec![0.0; len],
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
        let results = self.power.iter_mut().zip(&mut self.highest);
        for ((power, highest), value) in results.zip(&self.buffer) {
            let square = value.norm_sqr();
            *power += f64::from(square);
            *highest = highest.max(square);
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

    /// Mean and highest power of a sine wave at each frequency since the last call, or `None` if
    /// no block is complete. A complex sine wave with the amplitude 1 has the value 1.
    pub fn take_tone_power(&mut self) -> Option<(Vec<f64>, Vec<f64>)> {
        if self.count == 0 {
            return None;
        }
        let sum: f64 = self.window.iter().map(|&w| f64::from(w)).sum();
        let scale = 1.0 / (sum * sum);
        let mean_scale = scale / f64::from(self.count);
        let mean = self.power.iter().map(|p| p * mean_scale).collect();
        let highest = self.highest.iter().map(|&p| f64::from(p) * scale).collect();
        self.reset();
        Some((mean, highest))
    }

    /// Removes all complete blocks.
    pub fn reset(&mut self) {
        self.power.fill(0.0);
        self.highest.fill(0.0);
        self.count = 0;
    }
}

/// Spectrum of short parts of a signal, as the filter of a spectrum analyzer shows it.
pub struct ShortSpectrum {
    window: Vec<f32>,
    hop: usize,
    /// Samples that are not processed yet.
    samples: Vec<Complex32>,
    part: ShortPart,
}

/// One part of the signal after the window function.
pub struct ShortPart {
    fft: Arc<dyn Fft<f32>>,
    windowed: Vec<Complex32>,
    buffer: Vec<Complex32>,
    scratch: Vec<Complex32>,
    power: Vec<f32>,
    /// One turn of a complex sine wave.
    circle: Vec<Complex32>,
}

impl ShortSpectrum {
    /// `resolution` is the -3 dB bandwidth in Hz.
    pub fn new(resolution: f64, sample_rate: f64, fft_len: usize) -> Self {
        /// Bandwidth of the Blackman-Harris window for a length of one second.
        const WINDOW_BANDWIDTH: f64 = 1.90;
        let len = (WINDOW_BANDWIDTH * sample_rate / resolution).round() as usize;
        assert!(len <= fft_len);
        let fft = FftPlanner::new().plan_fft_forward(fft_len);
        let circle = (0..fft_len)
            .map(|n| (TAU * n as f64 / fft_len as f64).sin_cos())
            .map(|(sin, cos)| Complex32::new(cos as f32, -sin as f32))
            .collect();
        Self {
            part: ShortPart {
                scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
                fft,
                windowed: vec![Complex32::default(); len],
                buffer: vec![Complex32::default(); fft_len],
                power: vec![0.0; fft_len],
                circle,
            },
            window: blackman_harris(len),
            hop: len / 4,
            samples: Vec::new(),
        }
    }

    /// Factor for [`ShortPart::power`]. The sum of all values is then the mean power of the part.
    pub fn power_scale(&self) -> f64 {
        let window_power: f64 = self.window.iter().map(|&w| f64::from(w).powi(2)).sum();
        1.0 / (window_power * self.part.power.len() as f64)
    }

    /// Distance between two parts in samples.
    pub fn hop(&self) -> usize {
        self.hop
    }

    pub fn process(&mut self, iq: [&[f32]; 2], mut receive: impl FnMut(&mut ShortPart)) {
        let new = iq[0].iter().zip(iq[1]).map(|(&i, &q)| Complex32::new(i, q));
        self.samples.extend(new);
        let len = self.window.len();
        let mut start = 0;
        while start + len <= self.samples.len() {
            let input = self.samples[start..].iter().zip(&self.window);
            for (out, (x, w)) in self.part.windowed.iter_mut().zip(input) {
                *out = x * w;
            }
            receive(&mut self.part);
            start += self.hop;
        }
        self.samples.drain(..start);
    }
}

impl ShortPart {
    /// Power at one frequency. This is faster than the full spectrum.
    pub fn power_at(&self, bin: usize) -> f32 {
        let len = self.circle.len();
        let sum: Complex32 = self
            .windowed
            .iter()
            .enumerate()
            .map(|(n, x)| x * self.circle[n * bin % len])
            .sum();
        sum.norm_sqr()
    }

    /// Power at all frequencies.
    pub fn power(&mut self) -> &[f32] {
        self.buffer.fill(Complex32::default());
        self.buffer[..self.windowed.len()].copy_from_slice(&self.windowed);
        self.fft
            .process_with_scratch(&mut self.buffer, &mut self.scratch);
        for (power, value) in self.power.iter_mut().zip(&self.buffer) {
            *power = value.norm_sqr();
        }
        &self.power
    }
}

/// Window with four terms. Its side lobes are below -92 dB.
fn blackman_harris(len: usize) -> Vec<f32> {
    (0..len)
        .map(|n| TAU * n as f64 / len as f64)
        .map(|x| {
            0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
        })
        .map(|x| x as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_spectrum_has_the_specified_resolution() {
        let (rate, len) = (1.2e6, 1200);
        let mut spectrum = ShortSpectrum::new(10e3, rate, len);
        // The tone is at 100 kHz, which is value 100.
        let (i, q): (Vec<f32>, Vec<f32>) = (0..1000)
            .map(|n| TAU * 100e3 / rate * f64::from(n))
            .map(|angle| (angle.cos() as f32, angle.sin() as f32))
            .unzip();
        let mut count = 0;
        spectrum.process([&i, &q], |part| {
            let single = [100, 105, 1100].map(|bin| part.power_at(bin));
            let power = part.power();
            for (single, bin) in single.into_iter().zip([100, 105, 1100]) {
                assert!((single - power[bin]).abs() < 1e-3 * power[100]);
            }
            let db = |bin: usize| 10.0 * (power[bin] / power[100]).log10();
            assert!((db(105) + 3.0).abs() < 0.1, "{}", db(105));
            assert!((db(95) + 3.0).abs() < 0.1, "{}", db(95));
            assert!(db(130) < -80.0, "{}", db(130));
            count += 1;
        });
        assert_eq!(count, (1000 - 228) / 57 + 1);
    }

    #[test]
    fn tone_power_is_the_square_of_the_amplitude() {
        let mut spectrum = PowerSpectrum::new(256);
        for n in 0..512 {
            let amplitude = if n < 256 { 1.0 } else { 0.5 };
            let angle = TAU * 32.0 * f64::from(n) / 256.0;
            spectrum.push(
                (amplitude * angle.cos()) as f32,
                (amplitude * angle.sin()) as f32,
            );
        }
        let (mean, highest) = spectrum.take_tone_power().unwrap();
        assert!((mean[32] - 0.625).abs() < 1e-5 && (highest[32] - 1.0).abs() < 1e-5);
        assert!(spectrum.take_tone_power().is_none());
    }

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
