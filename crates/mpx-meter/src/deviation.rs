//! Peak deviation and the statistics of ITU-R SM.1268-5.

use crate::window::Window;
use crate::{BLOCKS_PER_SECOND, FULL_DEVIATION};
use mpx_dsp::Kernels;
use mpx_dsp::filter::LowPass;
use mpx_dsp::fir::{Fir, Interpolator};
use mpx_dsp::frontend::{MPX_BANDWIDTH, MPX_RATE, peak_interpolator};
use serde::{Deserialize, Serialize};

/// Below this peak in Hz, the deviation is surely not above 75 kHz. ITU-R SM.1268 has an uncertainty of
/// 2 kHz.
pub const SURE_BELOW_LIMIT: f64 = 73e3;
/// 75 kHz and the measurement uncertainty of 2 kHz.
pub const SM1268_LIMIT: f64 = 77e3;
/// Part of the samples that can be above [`SM1268_LIMIT`].
pub const SM1268_MAX_FRACTION: f64 = 1e-6;

const PEAK_RATE: f64 = MPX_RATE * Interpolator::FACTOR as f64;
/// Width of one bin of the histogram of all samples.
const SAMPLE_BIN: f64 = 500.0;
/// Width of one bin of the histogram of the 50 ms peaks.
const PEAK_BIN: f64 = 1000.0;
const HISTOGRAM_END: f64 = 150e3;

/// Attack time of the peak detector.
///
/// Only `Instant` shows the true peak of all signals. The other values decrease the effect of
/// noise. They read a single tone correctly, but the short peaks of a stereo signal too low
/// (6% for the test signal `station` with 125 µs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeakResponse {
    #[default]
    Instant,
    Us125,
    Us250,
    Us500,
    Ms1,
}

impl PeakResponse {
    fn time_constant(self) -> Option<f64> {
        match self {
            Self::Instant => None,
            Self::Us125 => Some(125e-6),
            Self::Us250 => Some(250e-6),
            Self::Us500 => Some(500e-6),
            Self::Ms1 => Some(1e-3),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DeviationConfig {
    pub response: PeakResponse,
    /// Highest frequency in Hz that the measurement includes. A low value removes a large part of
    /// the receiver noise, but also the subcarriers above it. [`Self::MAX_BANDWIDTH`] is the full
    /// MPX signal, without a filter.
    pub bandwidth: f64,
}

impl DeviationConfig {
    /// Includes RDS at 57 kHz.
    pub const MIN_BANDWIDTH: f64 = 60e3;
    pub const MAX_BANDWIDTH: f64 = MPX_BANDWIDTH;
    /// Distance from the end of the flat range to the full attenuation.
    const TRANSITION: f64 = 6e3;

    fn filter(&self, kernels: Kernels) -> Option<Fir> {
        (self.bandwidth < Self::MAX_BANDWIDTH).then(|| {
            let low_pass = LowPass {
                sample_rate: MPX_RATE,
                pass: self.bandwidth,
                stop: self.bandwidth + Self::TRANSITION,
                attenuation: 90.0,
            };
            Fir::new(kernels, &low_pass.design())
        })
    }
}

impl Default for DeviationConfig {
    fn default() -> Self {
        Self {
            response: PeakResponse::default(),
            bandwidth: Self::MAX_BANDWIDTH,
        }
    }
}

/// Peak detector with a short attack time and a long release time.
#[derive(Clone, Copy, Debug)]
struct Detector {
    attack: f32,
    release: f32,
    /// Corrects the small decrease between the peaks of a sine wave.
    correction: f32,
    value: f32,
}

impl Detector {
    const RELEASE_TIME: f64 = 1.0;

    fn new(time_constant: f64) -> Self {
        let mut detector = Self {
            attack: -(-1.0 / (time_constant * PEAK_RATE)).exp_m1() as f32,
            release: (-1.0 / (Self::RELEASE_TIME * PEAK_RATE)).exp() as f32,
            correction: 1.0,
            value: 0.0,
        };
        // The reading of a 1 kHz sine wave gives the correction.
        let tone: Vec<f32> = (0..(PEAK_RATE * 0.1) as usize)
            .map(|n| (std::f64::consts::TAU * 1e3 * n as f64 / PEAK_RATE).sin() as f32)
            .collect();
        detector.peak(&tone);
        detector.correction = 1.0 / detector.peak(&tone);
        detector.value = 0.0;
        detector
    }

    /// Processes a block and gives the highest reading.
    fn peak(&mut self, samples: &[f32]) -> f32 {
        let mut value = self.value;
        let mut highest = 0.0f32;
        for x in samples {
            let x = x.abs();
            let rise = value + self.attack * (x - value);
            value = if x > value {
                rise
            } else {
                value * self.release
            };
            highest = highest.max(value);
        }
        self.value = value;
        highest * self.correction
    }
}

/// Peaks of one block.
#[derive(Clone, Copy, Debug)]
struct Peaks {
    positive: f64,
    negative: f64,
    /// Reading of the detector.
    detected: f64,
}

/// Results of the last second and the maximum since the last reset.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct DeviationReport {
    /// Highest reading of the peak detector, without the highest one of the 20 blocks. Thus one
    /// single interference pulse has no effect.
    pub peak: f64,
    /// Mean value of the block peaks.
    pub average: f64,
    /// Lowest block peak.
    pub minimum: f64,
    /// Highest value of `peak` since the last reset.
    pub hold: f64,
    /// True positive and negative peaks, without the detector.
    pub positive: f64,
    pub negative: f64,
}

/// Statistics since the last reset.
#[derive(Clone, Debug, Default, Serialize)]
pub struct DeviationStatistics {
    /// Measurement time in seconds. The standard needs 15 minutes or more.
    pub seconds: f64,
    pub samples: u64,
    /// Samples above [`SM1268_LIMIT`].
    pub samples_above_limit: u64,
    /// Highest true peak.
    pub maximum: f64,
    /// Blocks of 50 ms with a true peak above 75 kHz.
    pub overshoots: u64,
    /// Blocks of 50 ms with a true peak above [`SM1268_LIMIT`].
    pub sure_overshoots: u64,
    /// Blocks of 50 ms with a true peak above [`SURE_BELOW_LIMIT`].
    pub possible_overshoots: u64,
    /// Number of samples in each interval of 0.5 kHz. The last one also has all higher values.
    pub sample_histogram: Vec<u64>,
    /// Number of 50 ms peaks in each interval of 1 kHz.
    pub peak_histogram: Vec<u64>,
}

impl DeviationStatistics {
    fn new() -> Self {
        Self {
            sample_histogram: vec![0; (HISTOGRAM_END / SAMPLE_BIN) as usize],
            peak_histogram: vec![0; (HISTOGRAM_END / PEAK_BIN) as usize],
            ..Self::default()
        }
    }

    /// Part of the samples above [`SM1268_LIMIT`], from 0 to 1.
    pub fn fraction_above_limit(&self) -> f64 {
        self.samples_above_limit as f64 / self.samples.max(1) as f64
    }

    /// The result of ITU-R SM.1268-5, section 4. It is valid only after 15 minutes.
    pub fn is_within_limit(&self) -> bool {
        self.fraction_above_limit() <= SM1268_MAX_FRACTION
    }

    /// Part of the samples that are above each limit of the sample histogram, from 0 to 1.
    /// This is the complementary cumulative distribution in Figure 8 of the standard.
    pub fn exceedance(&self) -> Vec<f64> {
        let mut above = 0;
        let mut result: Vec<f64> = self
            .sample_histogram
            .iter()
            .rev()
            .map(|count| {
                above += count;
                above as f64 / self.samples.max(1) as f64
            })
            .collect();
        result.reverse();
        result
    }
}

#[derive(Clone, Debug)]
pub struct DeviationMeter {
    kernels: Kernels,
    filter: Option<Fir>,
    filtered: Vec<f32>,
    interpolator: Interpolator,
    fine: Vec<f32>,
    detector: Option<Detector>,
    peaks: Window<Peaks>,
    hold: f64,
    statistics: DeviationStatistics,
}

impl DeviationMeter {
    pub fn new(kernels: Kernels, config: DeviationConfig) -> Self {
        Self {
            kernels,
            filter: config.filter(kernels),
            filtered: Vec::new(),
            interpolator: peak_interpolator(kernels),
            fine: Vec::new(),
            detector: config.response.time_constant().map(Detector::new),
            peaks: Window::new(BLOCKS_PER_SECOND),
            hold: 0.0,
            statistics: DeviationStatistics::new(),
        }
    }

    /// Starts the maximum values and the statistics again.
    pub fn reset(&mut self) {
        self.hold = 0.0;
        self.statistics = DeviationStatistics::new();
    }

    /// Processes one block of the MPX signal. If `record` is false, only the filters are
    /// supplied with the signal.
    pub fn process(&mut self, mpx: &[f32], record: bool) {
        let samples = match &mut self.filter {
            Some(filter) => {
                filter.process(mpx, &mut self.filtered);
                &self.filtered
            }
            None => mpx,
        };
        self.interpolator.process(samples, &mut self.fine);
        if !record {
            return;
        }

        let [low, high] = self.kernels.curve_range(&self.fine).map(f64::from);
        let instant = high.max(-low);
        let detected = match &mut self.detector {
            Some(detector) => f64::from(detector.peak(&self.fine)),
            None => instant,
        };
        self.peaks.push(Peaks {
            positive: high,
            negative: -low,
            detected,
        });
        if self.peaks.is_full() {
            self.hold = self.hold.max(self.second_highest());
        }

        let statistics = &mut self.statistics;
        let last = statistics.sample_histogram.len() - 1;
        for x in samples {
            let deviation = x.abs();
            let bin = (deviation * (1.0 / SAMPLE_BIN) as f32) as usize;
            statistics.sample_histogram[bin.min(last)] += 1;
            statistics.samples_above_limit += u64::from(deviation > SM1268_LIMIT as f32);
        }
        statistics.samples += samples.len() as u64;
        statistics.seconds += samples.len() as f64 / MPX_RATE;
        statistics.maximum = statistics.maximum.max(instant);
        statistics.overshoots += u64::from(instant > FULL_DEVIATION);
        statistics.sure_overshoots += u64::from(instant > SM1268_LIMIT);
        statistics.possible_overshoots += u64::from(instant > SURE_BELOW_LIMIT);
        let last = statistics.peak_histogram.len() - 1;
        statistics.peak_histogram[((instant / PEAK_BIN) as usize).min(last)] += 1;
    }

    fn second_highest(&self) -> f64 {
        let mut values: Vec<f64> = self.peaks.iter().map(|p| p.detected).collect();
        values.sort_by(|a, b| b.total_cmp(a));
        values.get(1).or(values.first()).copied().unwrap_or(0.0)
    }

    pub fn report(&self) -> DeviationReport {
        let peak = self.second_highest();
        DeviationReport {
            peak,
            average: self.peaks.mean_of(|p| p.detected).unwrap_or(0.0),
            minimum: self
                .peaks
                .iter()
                .map(|p| p.detected)
                .reduce(f64::min)
                .unwrap_or(0.0),
            hold: self.hold.max(peak),
            positive: self.peaks.max_of(|p| p.positive).unwrap_or(0.0),
            negative: self.peaks.max_of(|p| p.negative).unwrap_or(0.0),
        }
    }

    pub fn statistics(&self) -> &DeviationStatistics {
        &self.statistics
    }
}
