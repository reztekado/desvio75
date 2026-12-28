//! From the MPX signal to the RDS bits.

use super::decoder::RdsData;
use super::sync::Synchronizer;
use crate::BLOCKS_PER_SECOND;
use crate::pilot::{PILOT_FREQUENCY, PhaseModel};
use crate::window::Window;
use mpx_dsp::fir::Fir;
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::rds::{BIT_RATE, symbol_shape};
use mpx_dsp::{Kernels, Subband, SubbandConfig};
use serde::Serialize;
use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};

/// Time for the measurement of the carrier phase. The window is symmetrical, thus a small
/// frequency error does not cause a phase error.
const CARRIER_TIME: f64 = 0.04;
/// Time constant of the bit clock.
const CLOCK_TIME: f64 = 0.25;
/// Part of the clock error that is corrected with each bit.
const CLOCK_GAIN: f64 = 0.05;
/// Bits before and after the center of a symbol that the matched filter uses.
const MATCHED_SPAN: f64 = 2.0;
const PHASE_SECONDS: usize = 5;
/// Ratio of the RDS power to the noise power in the RDS band for a normal reading.
const NORMAL_SNR: f64 = 2.0;
/// Below this ratio, RDS cannot be found in the noise.
const WEAK_SNR: f64 = 0.15;
const MIN_DEVIATION: f64 = 100.0;
/// Phase differences that change with time have a lower stability.
const LOCK_STABILITY: f64 = 0.9;

#[derive(Clone, Copy, Debug)]
pub struct RdsConfig {
    /// Ratio of the peak value to the RMS value. It changes the measured RMS value into the
    /// peak deviation.
    pub crest_factor: f64,
}

impl RdsConfig {
    /// Signal shape of the standard IEC 62106.
    pub const THEORETICAL_CREST_FACTOR: f64 = 1.444;
    /// Value that the project sdrpp-mpx-analyzer found with real encoders.
    pub const PRACTICAL_CREST_FACTOR: f64 = 1.51;
}

impl Default for RdsConfig {
    fn default() -> Self {
        Self {
            crest_factor: Self::THEORETICAL_CREST_FACTOR,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RdsStatus {
    #[default]
    None,
    /// The noise is so high that the level is not accurate.
    Weak,
    Normal,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RdsReport {
    /// Nominal frequency of the subcarrier.
    pub frequency: f64,
    pub status: RdsStatus,
    /// Peak deviation, without noise.
    pub deviation: f64,
    /// Ratio of the RDS power to the noise power in the RDS band, in dB.
    pub snr_db: Option<f64>,
    /// Phase relative to the harmonic of the pilot, from -90 to +90 degrees. For RDS at 57 kHz,
    /// the standard permits 0 or 90 degrees with a tolerance of 10 degrees.
    pub phase: Option<f64>,
    /// True if the subcarrier is locked to the pilot. `None` without RDS or without pilot.
    pub locked: Option<bool>,
    pub synchronized: bool,
    /// Part of the blocks with errors before the correction, from 0 to 1.
    pub block_error_rate: Option<f64>,
    /// Part of the blocks that cannot be corrected, from 0 to 1.
    pub lost_block_rate: Option<f64>,
    pub data: RdsData,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    /// Mean square in the direction of the signal and at 90 degrees to it.
    in_phase: f64,
    quadrature: f64,
    /// Mean value of the square of the complex signal, relative to the pilot.
    square: [f64; 2],
    has_pilot: bool,
}

/// Measures the carrier phase and turns the signal into the direction of the real axis.
#[derive(Clone, Debug)]
struct PhaseTracker {
    /// The last samples. The output is the one in the center.
    samples: VecDeque<[f64; 2]>,
    /// Sum of the squares of these samples.
    sum: [f64; 2],
    phase: f64,
}

impl PhaseTracker {
    fn new(half_len: usize) -> Self {
        Self {
            samples: vec![[0.0; 2]; 2 * half_len + 1].into(),
            sum: [0.0; 2],
            phase: 0.0,
        }
    }

    /// The square of a complex sample does not contain the data. Its angle is twice the phase.
    fn square([x, y]: [f64; 2]) -> [f64; 2] {
        [x * x - y * y, 2.0 * x * y]
    }

    fn next(&mut self, sample: [f64; 2]) -> [f64; 2] {
        self.samples.push_back(sample);
        let old = self.samples.pop_front().unwrap_or_default();
        let (new, old) = (Self::square(sample), Self::square(old));
        self.sum = [0, 1].map(|n| self.sum[n] + new[n] - old[n]);

        // The phase has an uncertainty of 180 degrees. This has no effect on the differential
        // code if there are no jumps.
        let phase = self.sum[1].atan2(self.sum[0]) / 2.0;
        self.phase = phase + PI * ((self.phase - phase) / PI).round();
        let (sin, cos) = self.phase.sin_cos();
        let [x, y] = self.samples[self.samples.len() / 2];
        [x * cos + y * sin, y * cos - x * sin]
    }

    /// Calculates the sum again, thus rounding errors do not increase with time.
    fn refresh(&mut self) {
        self.sum = self.samples.iter().fold([0.0; 2], |sum, &sample| {
            let square = Self::square(sample);
            [sum[0] + square[0], sum[1] + square[1]]
        });
    }
}

/// Tracks the bit clock and makes the decisions.
#[derive(Clone, Debug)]
struct BitClock {
    /// Matched filter output. `start` is the number of its first sample.
    samples: Vec<f32>,
    start: u64,
    rate: f64,
    /// Mean value of the squared signal, multiplied by a wave with the bit rate.
    line: [f64; 2],
    /// Position of the next bit in samples.
    next: f64,
    previous: f64,
}

impl BitClock {
    fn new(rate: f64) -> Self {
        Self {
            samples: vec![0.0; 3],
            start: 0,
            rate,
            line: [0.0; 2],
            next: 3.0,
            previous: 0.0,
        }
    }

    fn process(&mut self, input: &[f32], mut decide: impl FnMut(bool)) {
        let samples_per_bit = self.rate / BIT_RATE;
        let decay = (-1.0 / (CLOCK_TIME * self.rate)).exp();
        for &x in input {
            let position = (self.start + self.samples.len() as u64) as f64;
            let (sin, cos) = (TAU * (position / samples_per_bit).fract()).sin_cos();
            let power = f64::from(x * x) * (1.0 - decay);
            self.line = [
                self.line[0] * decay + power * cos,
                self.line[1] * decay + power * sin,
            ];
            self.samples.push(x);

            // The interpolation needs two samples after the bit.
            if position < self.next + 2.0 {
                continue;
            }
            let value = self.interpolate(self.next);
            decide(value * self.previous < 0.0);
            self.previous = value;
            // The power is highest at the center of the bits.
            let center = self.line[1].atan2(self.line[0]) / TAU;
            let error = self.next / samples_per_bit - center;
            let error = error - error.round();
            self.next += samples_per_bit * (1.0 - CLOCK_GAIN * error);
        }
        let used = (self.next as u64).saturating_sub(self.start + 1) as usize;
        let used = used.min(self.samples.len());
        self.samples.drain(..used);
        self.start += used as u64;
    }

    /// Cubic interpolation.
    fn interpolate(&self, position: f64) -> f64 {
        let index = position.floor();
        let t = position - index;
        let first = index as usize - 1 - self.start as usize;
        let [a, b, c, d] = [0, 1, 2, 3].map(|n| f64::from(self.samples[first + n]));
        let (u, v, w) = (t + 1.0, t - 1.0, t - 2.0);
        -t * v * w / 6.0 * a + u * v * w / 2.0 * b - u * t * w / 2.0 * c + u * t * v / 6.0 * d
    }
}

#[derive(Clone, Debug)]
pub struct RdsReceiver {
    config: RdsConfig,
    frequency: f64,
    band: Subband,
    tracker: PhaseTracker,
    data_signal: Vec<f32>,
    matched_filter: Fir,
    matched: Vec<f32>,
    clock: BitClock,
    sync: Synchronizer,
    data: RdsData,
    blocks: Window<Block>,
}

impl RdsReceiver {
    /// `frequency` is 57 kHz for RDS. RDS2 also uses 66.5, 71.25 and 76 kHz.
    pub fn new(kernels: Kernels, frequency: f64, config: RdsConfig) -> Self {
        let band = Subband::new(
            kernels,
            SubbandConfig {
                center: frequency,
                // The spectrum has zeros at 2375 Hz. The adjacent RDS2 subcarrier starts there.
                pass: 2.1e3,
                stop: 2.65e3,
                stages: 4,
            },
            MPX_RATE,
        );
        let samples_per_bit = band.rate() / BIT_RATE;
        let half = (MATCHED_SPAN * samples_per_bit) as i32;
        let matched: Vec<f64> = (-half..=half)
            .map(|n| symbol_shape(f64::from(n) / samples_per_bit))
            .collect();
        let clock = BitClock::new(band.rate());
        Self {
            config,
            frequency,
            tracker: PhaseTracker::new((CARRIER_TIME / 2.0 * band.rate()) as usize),
            band,
            data_signal: Vec::new(),
            matched_filter: Fir::new(kernels, &matched),
            matched: Vec::new(),
            clock,
            sync: Synchronizer::default(),
            data: RdsData::default(),
            blocks: Window::new(PHASE_SECONDS * BLOCKS_PER_SECOND),
        }
    }

    pub fn process(&mut self, mpx: &[f32], pilot: Option<PhaseModel>) {
        self.band.process(mpx);
        let [i, q] = self.band.output();
        let count = i.len();
        let multiple = self.frequency / PILOT_FREQUENCY;
        let mut block = Block {
            in_phase: 0.0,
            quadrature: 0.0,
            square: [0.0; 2],
            has_pilot: pilot.is_some(),
        };
        self.data_signal.clear();
        for n in 0..count {
            let reference = pilot.map_or(0.0, |p| multiple * p.angle_at(self.band.time_of(n)));
            let (sin, cos) = reference.sin_cos();
            let (x, y) = (f64::from(i[n]), f64::from(q[n]));
            let sample = [x * cos + y * sin, y * cos - x * sin];
            let square = PhaseTracker::square(sample);
            let [signal, noise] = self.tracker.next(sample);
            self.data_signal.push(signal as f32);
            block.in_phase += signal * signal / count as f64;
            block.quadrature += noise * noise / count as f64;
            block.square[0] += square[0] / count as f64;
            block.square[1] += square[1] / count as f64;
        }
        self.blocks.push(block);
        self.tracker.refresh();

        self.matched_filter
            .process(&self.data_signal, &mut self.matched);
        let (sync, data) = (&mut self.sync, &mut self.data);
        self.clock.process(&self.matched, |bit| {
            if let Some(group) = sync.push(bit) {
                data.add_group(group);
            }
        });
    }

    /// Data signal of the last block, and its sample rate.
    pub fn data_signal(&self) -> (&[f32], f64) {
        (&self.data_signal, self.band.rate())
    }

    /// Ratio of the carrier power to the noise density in dBHz, from the noise in the RDS band.
    /// The noise after an FM demodulator has the density f^2 / (C/N0).
    pub fn carrier_to_noise_density(&self) -> Option<f64> {
        /// Width of the band in Hz.
        const NOISE_BANDWIDTH: f64 = 2.0 * 2375.0;
        let recent = self.blocks.iter().rev().take(BLOCKS_PER_SECOND);
        let (count, sum) = recent.fold((0.0, 0.0), |(n, sum), b| (n + 1.0, sum + b.quadrature));
        // The mixer divides the power by two, and one half of it is in the other direction.
        let density = 4.0 * sum / count / NOISE_BANDWIDTH;
        (density > 0.0).then(|| 10.0 * (self.frequency.powi(2) / density).log10())
    }

    pub fn report(&self) -> RdsReport {
        let last_second = || self.blocks.iter().rev().take(BLOCKS_PER_SECOND);
        let count = last_second().count().max(1) as f64;
        let in_phase = last_second().map(|b| b.in_phase).sum::<f64>() / count;
        // The noise has the same power in both directions. The signal is only in one of them.
        let noise = last_second().map(|b| b.quadrature).sum::<f64>() / count;
        let power = (in_phase - noise).max(0.0);
        let deviation = 2.0 * power.sqrt() * self.config.crest_factor;
        let snr = power / (2.0 * noise);
        let status = if deviation < MIN_DEVIATION || snr < WEAK_SNR {
            RdsStatus::None
        } else if snr < NORMAL_SNR {
            RdsStatus::Weak
        } else {
            RdsStatus::Normal
        };
        if status == RdsStatus::None {
            return RdsReport {
                frequency: self.frequency,
                ..Default::default()
            };
        }

        let has_pilot = self.blocks.iter().all(|b| b.has_pilot);
        let [re, im] = [0, 1].map(|n| self.blocks.sum_of(|b| b.square[n]));
        let stability = re.hypot(im) / self.blocks.sum_of(|b| b.square[0].hypot(b.square[1]));
        let locked =
            (has_pilot && status == RdsStatus::Normal).then_some(stability > LOCK_STABILITY);
        RdsReport {
            frequency: self.frequency,
            status,
            deviation,
            snr_db: Some(10.0 * snr.log10()),
            phase: (locked == Some(true)).then(|| im.atan2(re).to_degrees() / 2.0),
            locked,
            synchronized: self.sync.is_synchronized(),
            block_error_rate: self.sync.block_error_rate(),
            lost_block_rate: self.sync.lost_block_rate(),
            data: self.data.clone(),
        }
    }
}
