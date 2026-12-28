//! Amplitude modulation of the carrier, and the effect of reflections (ITU-R SM.1268-5).

use crate::window::Window;
use crate::{BLOCK_TIME, BLOCKS_PER_SECOND};
use mpx_dsp::fir::{Decimator, Fir};
use mpx_dsp::frontend::WIDE_RATE;
use mpx_dsp::{FrontEndConfig, Kernels, filter::LowPass};
use serde::Serialize;
use std::f64::consts::{SQRT_2, TAU};

/// The standard needs a mean value of 10 s or more.
const MEAN_SECONDS: usize = 10;
const BLOCK_LEN: usize = (WIDE_RATE * BLOCK_TIME) as usize;
/// Range of the frequency response, on each side of the carrier.
const RANGE: f64 = 76e3;
const BIN: f64 = 2e3;
const BINS: usize = (2.0 * RANGE / BIN) as usize;
/// A bin with fewer samples in one second is not used.
const MIN_BIN_SAMPLES: f64 = 1000.0;
/// The gradient is measured across this number of bins, to decrease the effect of noise.
const GRADIENT_BINS: usize = 4;

/// Highest relative standard deviation of the envelope for a carrier. Noise has 0.52, and an FM
/// signal with a C/N of 10 dB has approximately 0.22.
const MAX_ENVELOPE_CHANGE: f64 = 0.3;
/// The noise of an 8-bit converter in the channel is higher than this level.
const MIN_LEVEL_DBFS: f64 = -80.0;

const MAX_AM_DEPTH: f64 = 5.0;
const MAX_GRADIENT: f64 = 0.4;
const MIN_SHORT_ECHO_RATIO: f64 = 0.5;

#[derive(Clone, Debug, Default, Serialize)]
pub struct ReflectionReport {
    /// False if the channel contains only noise. Then all measurements have no meaning.
    pub carrier_present: bool,
    /// Level of the channel in dB relative to the full range of the converter.
    pub level_dbfs: f64,
    /// Mean value of the AM depth in percent.
    pub am_depth: f64,
    /// Mean value of the channel response in percent.
    pub channel_response: Option<f64>,
    /// Highest slope of the channel response in %/kHz.
    pub gradient: Option<f64>,
    /// Echo amplitude in percent multiplied by the delay in microseconds, from the gradient.
    pub echo_product: Option<f64>,
    /// Lowest and highest frequency offset that the program used for the response.
    pub range: Option<[f64; 2]>,
    /// Decision of Figure 6 in the standard. `None` before the end of the first 10 s.
    pub suitable: Option<bool>,
    /// AM noise with a 75 µs de-emphasis, in dB relative to 100% AM.
    pub am_noise_db: f64,
    /// Synchronous AM noise: the same without de-emphasis.
    pub synchronous_am_db: f64,
}

/// Level of the carrier for each instantaneous frequency.
#[derive(Clone, Debug)]
struct Response {
    count: [f64; BINS],
    sum: [f64; BINS],
}

impl Default for Response {
    fn default() -> Self {
        Self {
            count: [0.0; BINS],
            sum: [0.0; BINS],
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ResponseResult {
    percent: f64,
    gradient: f64,
    range: [f64; 2],
}

impl Response {
    fn center_of(bin: usize) -> f64 {
        (bin as f64 + 0.5) * BIN - RANGE
    }

    /// `None` if the modulation is too low.
    fn evaluate(&self) -> Option<ResponseResult> {
        let points: Vec<(f64, f64)> = (0..BINS)
            .filter(|&n| self.count[n] >= MIN_BIN_SAMPLES)
            .map(|n| (Self::center_of(n), self.sum[n] / self.count[n]))
            .collect();
        if points.len() <= GRADIENT_BINS {
            return None;
        }
        let level = |choose: fn(f64, f64) -> f64| points.iter().map(|p| p.1).reduce(choose);
        let (min, max) = (level(f64::min)?, level(f64::max)?);
        let mean = points.iter().map(|p| p.1).sum::<f64>() / points.len() as f64;
        let center = points
            .iter()
            .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))?
            .1;
        let gradient = points
            .windows(GRADIENT_BINS + 1)
            .map(|w| {
                let (first, last) = (w[0], w[GRADIENT_BINS]);
                ((last.1 - first.1) / (last.0 - first.0)).abs()
            })
            .fold(0.0, f64::max);
        Some(ResponseResult {
            percent: 100.0 * (max - min) / (2.0 * center),
            gradient: 100.0 * gradient / mean * 1e3,
            range: [points[0].0, points[points.len() - 1].0],
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Block {
    power: f64,
    am_depth: f64,
    /// Relative variance of the envelope in the full channel.
    envelope_variance: f64,
    /// Relative mean squares of the amplitude changes.
    am_square: f64,
    am_square_deemphasized: f64,
}

#[derive(Clone, Debug)]
pub struct ReflectionMeter {
    kernels: Kernels,
    channel_filter: [Fir; 2],
    filtered: [Vec<f32>; 2],
    /// Samples of the current block. They start with the last sample of the previous block.
    samples: [Vec<f32>; 2],
    envelope: Vec<f32>,
    frequency: Vec<f32>,
    /// Decreases the rate of the envelope to 75 kS/s.
    envelope_filters: Vec<Decimator>,
    deemphasis: Fir,
    /// Blocks that are not used, because the filters start.
    skip: usize,
    blocks: Window<Block>,
    response: Response,
    response_blocks: usize,
    responses: Window<Option<ResponseResult>>,
}

impl ReflectionMeter {
    pub fn new(kernels: Kernels, front_end: FrontEndConfig) -> Self {
        const AM_BANDWIDTH: f64 = 15e3;
        let taps = front_end.channel_taps();
        let mut rate = WIDE_RATE;
        let envelope_filters = (0..4)
            .map(|_| {
                let filter = LowPass {
                    sample_rate: rate,
                    pass: AM_BANDWIDTH,
                    stop: rate / 2.0 - AM_BANDWIDTH,
                    attenuation: 80.0,
                };
                rate /= 2.0;
                Decimator::new(kernels, &filter.design())
            })
            .collect();
        Self {
            kernels,
            channel_filter: [0, 1].map(|_| Fir::new(kernels, &taps)),
            filtered: Default::default(),
            samples: [vec![0.0], vec![0.0]],
            envelope: Vec::new(),
            frequency: Vec::new(),
            envelope_filters,
            deemphasis: Fir::new(kernels, &crate::Deemphasis::Us75.taps(rate, AM_BANDWIDTH)),
            skip: 2,
            blocks: Window::new(BLOCKS_PER_SECOND * MEAN_SECONDS),
            response: Response::default(),
            response_blocks: 0,
            responses: Window::new(MEAN_SECONDS),
        }
    }

    /// Processes samples at [`WIDE_RATE`]. `carrier` is the frequency of the carrier.
    pub fn process(&mut self, iq: [&[f32]; 2], carrier: f64) {
        for n in 0..2 {
            self.channel_filter[n].process(iq[n], &mut self.filtered[n]);
            self.samples[n].extend_from_slice(&self.filtered[n]);
        }
        while self.samples[0].len() > BLOCK_LEN {
            self.process_block(carrier);
            for samples in &mut self.samples {
                samples.drain(..BLOCK_LEN);
            }
        }
    }

    fn process_block(&mut self, carrier: f64) {
        let [i, q] = self.samples.each_ref().map(|x| &x[..=BLOCK_LEN]);
        self.envelope.resize(BLOCK_LEN + 1, 0.0);
        self.frequency.resize(BLOCK_LEN, 0.0);
        self.kernels.magnitude(i, q, &mut self.envelope);
        let gain = (WIDE_RATE / TAU) as f32;
        self.kernels.discriminate(i, q, gain, &mut self.frequency);

        let mut slow = self.envelope[1..].to_vec();
        for filter in &mut self.envelope_filters {
            let mut output = Vec::new();
            filter.process(&slow, &mut output);
            slow = output;
        }
        let mut deemphasized = Vec::new();
        self.deemphasis.process(&slow, &mut deemphasized);

        let stats = self.kernels.stats(&self.envelope[1..]);
        if self.skip > 0 || stats.sum <= 0.0 {
            self.skip = self.skip.saturating_sub(1);
            return;
        }
        let mean = stats.sum / BLOCK_LEN as f64;
        let relative_variance = |samples: &[f32]| {
            let stats = self.kernels.stats(samples);
            let count = samples.len() as f64;
            (stats.sum_squares / count - (stats.sum / count).powi(2)).max(0.0) / mean.powi(2)
        };
        self.blocks.push(Block {
            power: stats.sum_squares / BLOCK_LEN as f64,
            am_depth: 100.0 * f64::from(stats.max - stats.min) / (2.0 * mean),
            envelope_variance: relative_variance(&self.envelope[1..]),
            am_square: relative_variance(&slow),
            am_square_deemphasized: relative_variance(&deemphasized),
        });

        let start = (RANGE - carrier) as f32;
        for (frequency, pair) in self.frequency.iter().zip(self.envelope.windows(2)) {
            // A negative value becomes 0, thus the first bin must not be used for the range.
            let position = (frequency + start) * (1.0 / BIN) as f32;
            let bin = position as usize;
            if position >= 0.0 && bin < BINS {
                self.response.count[bin] += 1.0;
                self.response.sum[bin] += f64::from(pair[0] + pair[1]) / 2.0;
            }
        }
        self.response_blocks += 1;
        if self.response_blocks == BLOCKS_PER_SECOND {
            self.response_blocks = 0;
            let response = std::mem::take(&mut self.response);
            self.responses.push(response.evaluate());
        }
    }

    pub fn report(&self) -> ReflectionReport {
        let mean = |value: fn(Block) -> f64| self.blocks.mean_of(value).unwrap_or(0.0);
        let results: Vec<ResponseResult> = self.responses.iter().flatten().collect();
        let mean_result = |value: fn(&ResponseResult) -> f64| {
            (!results.is_empty())
                .then(|| results.iter().map(value).sum::<f64>() / results.len() as f64)
        };
        let level_dbfs = 10.0 * mean(|b| b.power).log10();
        let am_depth = mean(|b| b.am_depth);
        let channel_response = mean_result(|r| r.percent);
        let gradient = mean_result(|r| r.gradient);
        // 100% AM of a sine wave has an RMS value of 1 / sqrt(2).
        let am_db = |square: f64| 20.0 * (square.sqrt() * SQRT_2).log10();
        ReflectionReport {
            carrier_present: level_dbfs > MIN_LEVEL_DBFS
                && mean(|b| b.envelope_variance).sqrt() < MAX_ENVELOPE_CHANGE,
            level_dbfs,
            am_depth,
            channel_response,
            gradient,
            // An echo with the relative amplitude r and the delay t gives a slope of 2 pi t r.
            echo_product: gradient.map(|g| g * 1e3 / TAU),
            range: results.last().map(|r| r.range),
            suitable: self.blocks.is_full().then(|| {
                let short_echoes = channel_response
                    .is_some_and(|response| response / am_depth > MIN_SHORT_ECHO_RATIO);
                am_depth < MAX_AM_DEPTH
                    || (short_echoes && gradient.is_some_and(|g| g <= MAX_GRADIENT))
            }),
            am_noise_db: am_db(mean(|b| b.am_square_deemphasized)),
            synchronous_am_db: am_db(mean(|b| b.am_square)),
        }
    }
}
