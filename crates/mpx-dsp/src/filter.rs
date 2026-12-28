//! Design of linear-phase FIR filters with the Kaiser window method.

use std::f64::consts::PI;

/// Low-pass filter specification. All frequencies are in Hz.
#[derive(Clone, Copy, Debug)]
pub struct LowPass {
    pub sample_rate: f64,
    /// End of the flat range.
    pub pass: f64,
    /// Start of the range with full attenuation.
    pub stop: f64,
    /// Attenuation of the stop range in dB. The pass range has a ripple of the same size.
    pub attenuation: f64,
}

impl LowPass {
    /// Number of taps that the specification needs. It is always odd.
    pub fn tap_count(&self) -> usize {
        let width = 2.0 * PI * (self.stop - self.pass) / self.sample_rate;
        let order = (self.attenuation - 7.95) / (2.285 * width);
        (order.ceil() as usize + 1) | 1
    }

    /// Taps with a gain of 1 at 0 Hz.
    pub fn design(&self) -> Vec<f64> {
        self.design_shaped(|_| 1.0)
    }

    /// Taps with the gain `shape(frequency)`, for example to correct a different filter.
    pub fn design_shaped(&self, shape: impl Fn(f64) -> f64) -> Vec<f64> {
        const STEPS: usize = 4096;
        assert!(0.0 < self.pass && self.pass < self.stop && self.stop <= self.sample_rate / 2.0);
        let cutoff = (self.pass + self.stop) / 2.0;
        let step = cutoff / STEPS as f64;
        // Midpoints of the integration intervals: normalized frequency and gain.
        let points: Vec<(f64, f64)> = (0..STEPS)
            .map(|n| (n as f64 + 0.5) * step)
            .map(|f| (2.0 * PI * f / self.sample_rate, shape(f)))
            .collect();

        let count = self.tap_count();
        let center = (count / 2) as f64;
        let beta = kaiser_beta(self.attenuation);
        let mut taps: Vec<f64> = (0..count)
            .map(|n| {
                let t = n as f64 - center;
                let ideal: f64 = points.iter().map(|(w, gain)| gain * (w * t).cos()).sum();
                let window = bessel_i0(beta * (1.0 - (t / center).powi(2)).max(0.0).sqrt());
                ideal * window
            })
            .collect();
        let scale = shape(0.0) / taps.iter().sum::<f64>();
        taps.iter_mut().for_each(|tap| *tap *= scale);
        taps
    }
}

/// Gain of symmetrical taps at a frequency.
pub fn gain_at(taps: &[f64], frequency: f64, sample_rate: f64) -> f64 {
    let center = (taps.len() - 1) as f64 / 2.0;
    let w = 2.0 * PI * frequency / sample_rate;
    taps.iter()
        .enumerate()
        .map(|(n, tap)| tap * (w * (n as f64 - center)).cos())
        .sum()
}

fn kaiser_beta(attenuation: f64) -> f64 {
    if attenuation > 50.0 {
        0.1102 * (attenuation - 8.7)
    } else if attenuation >= 21.0 {
        0.5842 * (attenuation - 21.0).powf(0.4) + 0.07886 * (attenuation - 21.0)
    } else {
        0.0
    }
}

/// Modified Bessel function of the first kind, order 0.
fn bessel_i0(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let mut term = 1.0;
    let mut sum = 1.0;
    for n in 1.. {
        term *= quarter / f64::from(n * n);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn design_agrees_with_its_specification() {
        let spec = LowPass {
            sample_rate: 1.2e6,
            pass: 125e3,
            stop: 175e3,
            attenuation: 90.0,
        };
        let taps = spec.design();
        let db = |f: f64| 20.0 * gain_at(&taps, f, spec.sample_rate).abs().log10();
        for f in (0..=125).map(|k| f64::from(k) * 1e3) {
            assert!(db(f).abs() < 0.001, "{f} Hz: {} dB", db(f));
        }
        for f in (175..=600).map(|k| f64::from(k) * 1e3) {
            assert!(db(f) < -89.0, "{f} Hz: {} dB", db(f));
        }
    }
}
