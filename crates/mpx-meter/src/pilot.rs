//! Stereo pilot: level, frequency and phase.

use crate::BLOCKS_PER_SECOND;
use crate::window::Window;
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::{Kernels, Subband, SubbandConfig};
use serde::Serialize;
use std::f64::consts::{SQRT_2, TAU};

pub const PILOT_FREQUENCY: f64 = 19e3;
/// Below this deviation, the program assumes that there is no pilot.
const MIN_DEVIATION: f64 = 500.0;
/// The phase is calculated for parts of this duration.
const PART_TIME: f64 = 5e-3;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct PilotReport {
    pub present: bool,
    pub deviation: f64,
    /// Frequency in Hz, relative to the clock of the receiver.
    pub frequency: f64,
    /// Amplitude modulation of the pilot in percent. It shows multipath reception or clipping.
    pub am_percent: f64,
}

/// Linear model of the pilot phase. The angle is that of the pilot in its sub-band.
#[derive(Clone, Copy, Debug)]
pub struct PhaseModel {
    pub time: f64,
    /// Radians at `time`.
    pub angle: f64,
    /// Radians per second, relative to 19 kHz.
    pub speed: f64,
}

impl PhaseModel {
    pub fn angle_at(&self, time: f64) -> f64 {
        self.angle + self.speed * (time - self.time)
    }
}

#[derive(Clone, Copy, Debug)]
struct Block {
    deviation: f64,
    frequency: f64,
    /// Mean square of the relative amplitude changes.
    am_square: f64,
}

#[derive(Clone, Debug)]
pub struct PilotMeter {
    band: Subband,
    blocks: Window<Block>,
    model: Option<PhaseModel>,
}

impl PilotMeter {
    pub fn new(kernels: Kernels) -> Self {
        let config = SubbandConfig {
            center: PILOT_FREQUENCY,
            pass: 400.0,
            stop: 3.9e3,
            stages: 4,
        };
        Self {
            band: Subband::new(kernels, config, MPX_RATE),
            blocks: Window::new(BLOCKS_PER_SECOND),
            model: None,
        }
    }

    pub fn process(&mut self, mpx: &[f32]) {
        self.band.process(mpx);
        let [i, q] = self.band.output();
        let part_len = (PART_TIME * self.band.rate()) as usize;
        let count = i.len();

        // Phase of each part. The changes between the parts are less than half a turn.
        let mut points = Vec::with_capacity(count / part_len);
        for n in 0..count / part_len {
            let range = n * part_len..(n + 1) * part_len;
            let sum = |x: &[f32]| x[range.clone()].iter().map(|&x| f64::from(x)).sum::<f64>();
            let angle = sum(q).atan2(sum(i));
            let previous = points.last().map_or(angle, |&(_, previous)| previous);
            let unwrapped = angle - TAU * ((angle - previous) / TAU).round();
            let center = self.band.time_of(0)
                + (range.start + range.end - 1) as f64 / 2.0 / self.band.rate();
            points.push((center, unwrapped));
        }

        // Straight line through the phases.
        let mean = |value: fn(&(f64, f64)) -> f64| {
            points.iter().map(value).sum::<f64>() / points.len() as f64
        };
        let (time, angle) = (mean(|p| p.0), mean(|p| p.1));
        let spread: f64 = points.iter().map(|p| (p.0 - time).powi(2)).sum();
        let slope: f64 = points.iter().map(|p| (p.0 - time) * (p.1 - angle)).sum();
        // The angle continues without jumps from block to block, because the RDS2 subcarriers
        // use multiples of the pilot frequency that are not integers.
        let expected = self.model.map_or(angle, |previous| previous.angle_at(time));
        let model = PhaseModel {
            time,
            angle: angle + TAU * ((expected - angle) / TAU).round(),
            speed: slope / spread,
        };

        // The amplitude in the direction of the model does not include noise power.
        let amplitudes: Vec<f64> = (0..count)
            .map(|n| {
                let (sin, cos) = model.angle_at(self.band.time_of(n)).sin_cos();
                f64::from(i[n]) * cos + f64::from(q[n]) * sin
            })
            .collect();
        let amplitude = amplitudes.iter().sum::<f64>() / count as f64;
        let square: f64 = amplitudes
            .iter()
            .map(|a| (a / amplitude - 1.0).powi(2))
            .sum();
        self.blocks.push(Block {
            deviation: 2.0 * amplitude,
            frequency: PILOT_FREQUENCY + model.speed / TAU,
            am_square: square / count as f64,
        });
        self.model = (2.0 * amplitude >= MIN_DEVIATION).then_some(model);
    }

    /// Phase of the pilot in the last block, if there is a pilot.
    pub fn model(&self) -> Option<PhaseModel> {
        self.model
    }

    pub fn report(&self) -> PilotReport {
        let deviation = self.blocks.mean_of(|b| b.deviation).unwrap_or(0.0);
        if deviation < MIN_DEVIATION {
            return PilotReport::default();
        }
        PilotReport {
            present: true,
            deviation,
            frequency: self.blocks.mean_of(|b| b.frequency).unwrap_or(0.0),
            am_percent: self
                .blocks
                .mean_of(|b| b.am_square)
                .map_or(0.0, |square| 100.0 * SQRT_2 * square.sqrt()),
        }
    }
}
