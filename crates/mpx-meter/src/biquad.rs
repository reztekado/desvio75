//! Filters of the second order.

use mpx_dsp::Complex64;
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    pub fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self {
            b,
            a,
            state: [0.0; 2],
        }
    }

    pub fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.state[0];
        self.state[0] = self.b[1] * x - self.a[0] * y + self.state[1];
        self.state[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// Increases the frequencies above `frequency` by `gain` in dB.
    pub fn high_shelf(rate: f64, frequency: f64, gain: f64) -> Self {
        let a = 10f64.powf(gain / 40.0);
        let (sin, cos) = (TAU * frequency / rate).sin_cos();
        let slope = 2.0 * a.sqrt() * sin * FRAC_1_SQRT_2;
        let (sum, difference) = (a + 1.0, a - 1.0);
        let a0 = sum - difference * cos + slope;
        Self::new(
            [
                a * (sum + difference * cos + slope) / a0,
                -2.0 * a * (difference + sum * cos) / a0,
                a * (sum + difference * cos - slope) / a0,
            ],
            [
                2.0 * (difference - sum * cos) / a0,
                (sum - difference * cos - slope) / a0,
            ],
        )
    }

    /// Butterworth high-pass filter.
    pub fn high_pass(rate: f64, frequency: f64) -> Self {
        let k = (PI * frequency / rate).tan();
        let slope = k / FRAC_1_SQRT_2;
        let a0 = 1.0 + slope + k * k;
        Self::new(
            [1.0 / a0, -2.0 / a0, 1.0 / a0],
            [2.0 * (k * k - 1.0) / a0, (1.0 - slope + k * k) / a0],
        )
    }

    /// Butterworth band-pass filter of the sixth order for one octave of IEC 61260-1, which is a
    /// factor of 10^0.3.
    pub fn octave(rate: f64, center: f64) -> [Self; 3] {
        let edge = |exponent: f64| (PI * center * 10f64.powf(exponent) / rate).tan();
        let (low, high) = (edge(-0.15), edge(0.15));
        let (width, square) = (high - low, low * high);
        // Each pole of the low-pass filter of the third order gives two poles of the band-pass. One
        // pole of each complex pair is sufficient.
        [(2.0 / 3.0, 1.0), (1.0, 1.0), (2.0 / 3.0, -1.0)].map(|(turn, sign)| {
            let half = Complex64::from_polar(width / 2.0, PI * turn);
            let pole = half + sign * (half * half - square).sqrt();
            let gain = width / (1.0 - pole).norm_sqr();
            let pole = (1.0 + pole) / (1.0 - pole);
            Self::new([gain, 0.0, -gain], [-2.0 * pole.re, pole.norm_sqr()])
        })
    }

    /// The same filter with coefficients of four decimals.
    pub fn rounded(self) -> Self {
        let round = |x: f64| (x * 1e4).round() / 1e4;
        Self::new(self.b.map(round), self.a.map(round))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gain in dB for a sine wave.
    fn gain(filters: &[Biquad], frequency: f64, rate: f64) -> f64 {
        let mut filters = filters.to_vec();
        let count = rate as usize;
        let mut sum = 0.0;
        for n in 0..2 * count {
            let x = (TAU * frequency * n as f64 / rate).sin();
            let y = filters.iter_mut().fold(x, |x, filter| filter.next(x));
            if n >= count {
                sum += y * y;
            }
        }
        10.0 * (2.0 * sum / count as f64).log10()
    }

    #[test]
    fn filters_have_the_correct_response() {
        const RATE: f64 = 44_100.0;
        let near = |value: f64, expected: f64| {
            assert!((value - expected).abs() < 0.1, "{value} is not {expected}");
        };
        for center in [63.1, 1000.0] {
            let filter = Biquad::octave(RATE, center);
            near(gain(&filter, center, RATE), 0.0);
            near(gain(&filter, center * 10f64.powf(-0.15), RATE), -3.01);
            near(gain(&filter, center * 10f64.powf(0.15), RATE), -3.01);
            assert!(gain(&filter, center * 2.0, RATE) < -18.0);
        }
        let shelf = [Biquad::high_shelf(RATE, 1000.0, 10.0)];
        near(gain(&shelf, 50.0, RATE), 0.0);
        near(gain(&shelf, 1000.0, RATE), 5.0);
        near(gain(&shelf, 10_000.0, RATE), 10.0);
        let high_pass = [Biquad::high_pass(RATE, 59.0)];
        near(gain(&high_pass, 59.0, RATE), -3.01);
        near(gain(&high_pass, 1000.0, RATE), 0.0);
    }
}
