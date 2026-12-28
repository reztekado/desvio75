//! Change of the sample rate by a ratio of two integers.

use crate::filter::LowPass;

/// Highest number of filter phases. It limits the size of the filter.
const MAX_PHASES: u32 = 640;

/// Changes the sample rate of a real signal.
#[derive(Clone, Debug)]
pub struct Resampler {
    /// One filter for each position between two input samples.
    phases: Vec<Vec<f32>>,
    /// Input samples for `phases.len()` output samples.
    step: usize,
    buffer: Vec<f32>,
    /// Position of the next output, in units of 1 / phases of an input sample.
    position: usize,
}

impl Resampler {
    /// `pass` is the end of the flat range. `None` if the rates have no simple ratio, or if the
    /// range is too large for one of the rates.
    pub fn new(input_rate: u32, output_rate: u32, pass: f64) -> Option<Self> {
        let divisor = greatest_common_divisor(input_rate, output_rate);
        let up = output_rate.checked_div(divisor)?;
        let down = input_rate / divisor;
        let filter_rate = f64::from(up) * f64::from(input_rate);
        let stop = (f64::from(input_rate.min(output_rate)) - pass).min(filter_rate / 2.0);
        if up > MAX_PHASES || stop <= pass {
            return None;
        }
        let taps = LowPass {
            sample_rate: filter_rate,
            pass,
            stop,
            attenuation: 90.0,
        }
        .design();
        let phase_len = taps.len().div_ceil(up as usize);
        let phases = (0..up as usize)
            .map(|phase| {
                // The buffer starts with the oldest sample, thus the order is reversed.
                (0..phase_len)
                    .rev()
                    .map(|n| taps.get(n * up as usize + phase).copied().unwrap_or(0.0))
                    .map(|tap| (tap * f64::from(up)) as f32)
                    .collect()
            })
            .collect();
        Some(Self {
            phases,
            step: down as usize,
            buffer: vec![0.0; phase_len - 1],
            position: 0,
        })
    }

    /// Adds the new output samples to the end of `output`.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        self.buffer.extend_from_slice(input);
        let up = self.phases.len();
        loop {
            let taps = &self.phases[self.position % up];
            let start = self.position / up;
            let Some(window) = self.buffer.get(start..start + taps.len()) else {
                break;
            };
            output.push(window.iter().zip(taps).map(|(x, tap)| x * tap).sum());
            self.position += self.step;
        }
        let used = (self.position / up).min(self.buffer.len());
        self.buffer.drain(..used);
        self.position -= used * up;
    }
}

fn greatest_common_divisor(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        greatest_common_divisor(b, a % b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tone::measure_tone;
    use std::f64::consts::TAU;

    #[test]
    fn keeps_the_level_of_tones() {
        for (rate, pass) in [(192_000, 88e3), (384_000, 100e3), (300_000, 100e3)] {
            for frequency in [1e3, 19e3, 57e3, 87e3] {
                let input: Vec<f32> = (0..rate / 2)
                    .map(|n| (TAU * frequency / f64::from(rate) * f64::from(n)).sin() as f32)
                    .collect();
                let mut resampler = Resampler::new(rate, 300_000, pass).unwrap();
                let mut output = Vec::new();
                for block in input.chunks(777) {
                    resampler.process(block, &mut output);
                }
                assert!(
                    (149_900..=150_000).contains(&output.len()),
                    "{}",
                    output.len()
                );
                let (amplitude, _) = measure_tone(&output[1000..], frequency, 300e3);
                assert!(
                    (amplitude - 1.0).abs() < 1e-4,
                    "{rate} {frequency}: {amplitude}"
                );
            }
        }
    }

    #[test]
    fn rejects_unsuitable_rates() {
        assert!(Resampler::new(96_000, 300_000, 88e3).is_none());
        assert!(Resampler::new(191_999, 300_000, 88e3).is_none());
        assert!(Resampler::new(0, 300_000, 88e3).is_none());
    }
}
