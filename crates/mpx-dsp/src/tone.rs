//! Measurement of one frequency in a signal.

use std::f64::consts::TAU;

/// Peak amplitude and phase of the sine wave with this frequency.
///
/// The Hann window decreases the effect of other components. They must be at a distance of
/// more than `2 * sample_rate / samples.len()`.
pub fn measure_tone(samples: &[f32], frequency: f64, sample_rate: f64) -> (f64, f64) {
    let step = 1.0 / samples.len() as f64;
    let (mut re, mut im, mut weight) = (0.0, 0.0, 0.0);
    for (n, &x) in samples.iter().enumerate() {
        let window = 1.0 - (TAU * step * n as f64).cos();
        let (sin, cos) = (TAU * (frequency / sample_rate * n as f64).fract()).sin_cos();
        let x = f64::from(x) * window;
        re += x * sin;
        im += x * cos;
        weight += window;
    }
    (2.0 * re.hypot(im) / weight, im.atan2(re))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_one_of_two_tones() {
        let rate = 300e3;
        let wave = |f: f64, n: i32, phase: f64| (TAU * f * f64::from(n) / rate + phase).sin();
        let samples: Vec<f32> = (0..30_000)
            .map(|n| (0.09 * wave(19e3, n, 0.4) + 0.9 * wave(1003.7, n, 0.0)) as f32)
            .collect();
        let (amplitude, phase) = measure_tone(&samples, 19e3, rate);
        assert!((amplitude - 0.09).abs() < 1e-7, "{amplitude}");
        assert!((phase - 0.4).abs() < 1e-6, "{phase}");
    }
}
