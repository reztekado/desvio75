//! FIR filters for continuous signals. They keep the necessary samples between blocks.
//!
//! Both filters are divided into phases. Each phase is a simple filter with few taps, thus the
//! filters calculate only the necessary products, and they use the same kernel.

use crate::kernels::Kernels;

/// FIR filter that keeps one of two output samples.
#[derive(Clone, Debug)]
pub struct Decimator {
    kernels: Kernels,
    /// Taps for the even and the odd input samples.
    taps: [Vec<f32>; 2],
    buffer: Vec<f32>,
    phases: [Vec<f32>; 2],
}

impl Decimator {
    /// `taps` must be symmetrical.
    pub fn new(kernels: Kernels, taps: &[f64]) -> Self {
        let taps = split_taps::<2>(taps);
        Self {
            kernels,
            buffer: vec![0.0; 2 * taps[0].len() - 2],
            taps,
            phases: Default::default(),
        }
    }

    /// Adds the new output samples to the end of `output`.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        self.buffer.extend_from_slice(input);
        let pairs = self.buffer.len() / 2;
        let [even, odd] = &mut self.phases;
        even.resize(pairs, 0.0);
        odd.resize(pairs, 0.0);
        self.kernels.split_pairs(&self.buffer, even, odd);

        let start = output.len();
        let count = pairs + 1 - self.taps[0].len();
        output.resize(start + count, 0.0);
        for (taps, phase) in self.taps.iter().zip(&self.phases) {
            self.kernels.fir_add(taps, phase, &mut output[start..]);
        }
        self.buffer.drain(..2 * count);
    }
}

/// FIR filter that makes four output samples for each input sample.
#[derive(Clone, Debug)]
pub struct Interpolator {
    kernels: Kernels,
    /// Taps for each of the four output samples.
    taps: [Vec<f32>; 4],
    buffer: Vec<f32>,
    phases: [Vec<f32>; 4],
}

impl Interpolator {
    pub const FACTOR: usize = 4;

    /// `taps` is a symmetrical low-pass filter at the output rate, with a gain of 1.
    pub fn new(kernels: Kernels, taps: &[f64]) -> Self {
        let mut taps = split_taps::<{ Self::FACTOR }>(taps);
        for tap in taps.iter_mut().flatten() {
            // Only one of four samples at the input of the filter is not zero.
            *tap *= Self::FACTOR as f32;
        }
        // The kernel starts with the oldest sample.
        taps.iter_mut().for_each(|phase| phase.reverse());
        Self {
            kernels,
            buffer: vec![0.0; taps[0].len() - 1],
            taps,
            phases: Default::default(),
        }
    }

    /// Replaces the contents of `output` with the new samples.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        self.buffer.extend_from_slice(input);
        for (taps, phase) in self.taps.iter().zip(&mut self.phases) {
            phase.clear();
            phase.resize(input.len(), 0.0);
            self.kernels.fir_add(taps, &self.buffer, phase);
        }
        output.resize(input.len() * Self::FACTOR, 0.0);
        self.kernels.join_quads(&self.phases, output);
        self.buffer.drain(..input.len());
    }
}

/// Puts each tap into one of `N` phases of equal length, in turn.
fn split_taps<const N: usize>(taps: &[f64]) -> [Vec<f32>; N] {
    assert!(!taps.is_empty());
    std::array::from_fn(|phase| {
        (0..taps.len().div_ceil(N))
            .map(|n| taps.get(n * N + phase).map_or(0.0, |&tap| tap as f32))
            .collect()
    })
}
