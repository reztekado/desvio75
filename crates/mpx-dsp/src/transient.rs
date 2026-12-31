//! Separation of the transients of an audio signal.
//!
//! The method is that of Bello, Duxbury, Davies and Sandler, "On the Use of Phase and Energy for
//! Musical Onset Detection in the Complex Domain" (2004): a constant tone keeps its magnitude and
//! the speed of its phase. The distance from this prediction shows a change.

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::{PI, TAU};
use std::fmt;
use std::sync::Arc;

const LEN: usize = 1024;
const HOP: usize = LEN / 2;
/// Bins of a real signal, with 0 Hz and the highest frequency.
const BINS: usize = LEN / 2 + 1;
/// Frames for the mean distance.
const HISTORY: usize = 10;

/// Keeps only the parts of the spectrum that change quickly.
#[derive(Clone)]
pub struct TransientFilter {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    /// Window for the output, with the scale of the inverse transform. The input has no window,
    /// because with one, too many sounds pass a threshold of 6.75.
    window: Vec<f32>,
    /// A bin passes if its distance is this number of times the mean value of the frames before.
    threshold: f32,
    input: Vec<f32>,
    /// Second half of the last output frame.
    overlap: Vec<f32>,
    magnitude: Vec<f32>,
    /// Phases of the last two frames.
    phases: [Vec<f32>; 2],
    /// Distances of the last frames.
    distances: [Vec<f32>; HISTORY],
    frame: usize,
}

impl fmt::Debug for TransientFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransientFilter").finish_non_exhaustive()
    }
}

impl TransientFilter {
    pub fn new(threshold: f32) -> Self {
        let mut planner = FftPlanner::new();
        let angle = |n: usize| TAU * n as f32 / LEN as f32;
        Self {
            forward: planner.plan_fft_forward(LEN),
            inverse: planner.plan_fft_inverse(LEN),
            // The sum of two Hann windows with a distance of one half is 1.
            window: (0..LEN)
                .map(|n| (0.5 - 0.5 * angle(n).cos()) / LEN as f32)
                .collect(),
            threshold,
            input: vec![0.0; HOP],
            overlap: vec![0.0; HOP],
            magnitude: vec![0.0; BINS],
            phases: [0, 1].map(|_| vec![0.0; BINS]),
            distances: std::array::from_fn(|_| vec![0.0; BINS]),
            frame: 0,
        }
    }

    /// Adds the transients to the end of `output`. They come one frame later than the input.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        self.input.extend_from_slice(input);
        let mut start = 0;
        while let Some(samples) = self.input.get(start..start + LEN) {
            let mut spectrum: Vec<Complex32> =
                samples.iter().map(|&x| Complex32::new(x, 0.0)).collect();
            self.forward.process(&mut spectrum);
            self.mask(&mut spectrum);
            self.inverse.process(&mut spectrum);
            for (x, weight) in spectrum.iter_mut().zip(&self.window) {
                *x *= weight;
            }
            let (first, second) = spectrum.split_at(HOP);
            output.extend(first.iter().zip(&self.overlap).map(|(x, old)| x.re + old));
            for (old, x) in self.overlap.iter_mut().zip(second) {
                *old = x.re;
            }
            start += HOP;
        }
        self.input.drain(..start);
    }

    fn mask(&mut self, spectrum: &mut [Complex32]) {
        let current = self.frame % HISTORY;
        for bin in 0..BINS {
            let (magnitude, phase) = spectrum[bin].to_polar();
            let expected = 2.0 * self.phases[0][bin] - self.phases[1][bin];
            let error = phase - expected;
            let error = error - TAU * ((error + PI) / TAU).floor();
            let before = std::mem::replace(&mut self.magnitude[bin], magnitude);
            // This form has no large rounding error for a constant tone.
            let turn = 2.0 * (magnitude * before).sqrt() * (error / 2.0).sin();
            let distance = (magnitude - before).hypot(turn);
            let sum: f32 = self.distances.iter().map(|d| d[bin]).sum();
            if distance <= self.threshold * sum / HISTORY as f32 {
                spectrum[bin] = Complex32::default();
                // The other half of the spectrum of a real signal.
                spectrum[(LEN - bin) % LEN] = Complex32::default();
            }
            self.distances[current][bin] = distance;
            self.phases[1][bin] = std::mem::replace(&mut self.phases[0][bin], phase);
        }
        self.frame += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_pass() {
        // Without a window for the input, a strong tone would hide the click.
        let tone = |n: usize| 0.03 * (TAU * 0.01 * n as f32).sin();
        // A click in the constant tone.
        let input: Vec<f32> = (0..80 * HOP)
            .map(|n| tone(n) + if n == 60 * HOP { 0.8 } else { 0.0 })
            .collect();
        let mut output = Vec::new();
        let mut filter = TransientFilter::new(6.75);
        for part in input.chunks(777) {
            filter.process(part, &mut output);
        }
        let energy =
            |range: std::ops::Range<usize>| -> f32 { output[range].iter().map(|x| x * x).sum() };
        assert!(energy(20 * HOP..55 * HOP) < 1e-6);
        // The click has an energy of 0.64. It also disturbs the tone, which then passes for a short time.
        assert!(energy(59 * HOP..63 * HOP) > 0.5);
        assert!(energy(64 * HOP..79 * HOP) < 1e-6);
    }

    #[test]
    fn without_a_threshold_the_signal_does_not_change() {
        let input: Vec<f32> = (0..20 * HOP).map(|n| (n as f32 * 0.37).sin()).collect();
        let mut output = Vec::new();
        TransientFilter::new(f32::NEG_INFINITY).process(&input, &mut output);
        for (n, x) in output[HOP..].iter().enumerate() {
            assert!((x - input[n]).abs() < 1e-4, "{n}");
        }
    }
}
