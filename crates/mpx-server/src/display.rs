//! Curves and audio for the display.
//!
//! Each message is a series of 32-bit values. The first one is the number of the stream.

use mpx_dsp::Kernels;
use mpx_dsp::frontend::{INPUT_RATE, MPX_RATE};
use mpx_dsp::resample::Resampler;
use mpx_dsp::spectrum::PowerSpectrum;
use mpx_meter::{BlockSignals, FULL_DEVIATION, MaskDetector, MaskMeter, MaskReport};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Data that the display can request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    /// Spectrum of the receiver signal.
    Rf = 1,
    /// Spectrum of the MPX signal or of an audio signal.
    Spectrum = 2,
    Scope = 3,
    /// Pairs of L and R.
    Vector = 4,
    /// Audio with 48 kHz.
    Audio = 5,
    Mask = 6,
}

/// Signal for the spectrum and the scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signal {
    #[default]
    Mpx,
    Left,
    Right,
    Sum,
    Difference,
    Rds,
}

impl Signal {
    fn select<'a>(self, signals: &BlockSignals<'a>) -> (&'a [f32], f64) {
        match self {
            Self::Mpx => (signals.mpx, MPX_RATE),
            Self::Left => (signals.channels[0], signals.audio_rate),
            Self::Right => (signals.channels[1], signals.audio_rate),
            Self::Sum => (signals.channels[2], signals.audio_rate),
            Self::Difference => (signals.channels[3], signals.audio_rate),
            Self::Rds => (signals.rds, signals.rds_rate),
        }
    }

    /// Highest frequency in the spectrum display.
    fn bandwidth(self) -> f64 {
        match self {
            Self::Mpx => 100e3,
            Self::Rds => 5e3,
            _ => 20e3,
        }
    }
}

/// Settings of the curves. They have no effect on the measurements.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct View {
    pub spectrum_signal: Signal,
    pub scope_signal: Signal,
    /// Duration of the scope display in ms.
    pub scope_ms: f64,
    /// Starts the scope display when the signal goes up through this value in kHz.
    pub scope_trigger: Option<f64>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            spectrum_signal: Signal::Mpx,
            scope_signal: Signal::Mpx,
            scope_ms: 5.0,
            scope_trigger: Some(0.0),
        }
    }
}

impl View {
    pub fn is_valid(&self) -> bool {
        (0.1..=100.0).contains(&self.scope_ms) && self.scope_trigger.is_none_or(f64::is_finite)
    }
}

/// Message with one curve.
pub struct Frame {
    pub stream: Stream,
    pub bytes: Vec<u8>,
}

impl Frame {
    fn new(stream: Stream, values: impl IntoIterator<Item = f32>) -> Self {
        let first = stream as u8 as f32;
        let values = std::iter::once(first).chain(values);
        Self {
            stream,
            bytes: values.flat_map(f32::to_le_bytes).collect(),
        }
    }
}

/// Collects the signals between two updates of the display.
pub struct Display {
    kernels: Kernels,
    view: View,
    rf: PowerSpectrum,
    spectrum: PowerSpectrum,
    spectrum_rate: f64,
    scope: Vec<f32>,
    scope_rate: f64,
    vector: Vec<f32>,
    audio_filters: Option<[Resampler; 2]>,
    audio: [Vec<f32>; 2],
    mask: MaskMeter,
}

const RF_LEN: usize = 4096;
/// Range of the RF spectrum on each side of the station.
const RF_RANGE: f64 = 600e3;
const SPECTRUM_LEN: usize = 8192;
const SCOPE_COLUMNS: usize = 1000;
const VECTOR_POINTS: usize = 1500;
const AUDIO_RATE: u32 = 48_000;

fn db(power: f64) -> f32 {
    (10.0 * power.max(1e-16).log10()) as f32
}

impl Display {
    pub fn new(kernels: Kernels, view: View, detector: MaskDetector) -> Self {
        Self {
            kernels,
            view,
            rf: PowerSpectrum::new(RF_LEN),
            spectrum: PowerSpectrum::new(SPECTRUM_LEN),
            spectrum_rate: MPX_RATE,
            scope: Vec::new(),
            scope_rate: MPX_RATE,
            vector: Vec::new(),
            audio_filters: None,
            audio: Default::default(),
            mask: MaskMeter::new(detector),
        }
    }

    pub fn set_view(&mut self, view: View) {
        if view.spectrum_signal != self.view.spectrum_signal {
            self.spectrum = PowerSpectrum::new(SPECTRUM_LEN);
        }
        self.scope.clear();
        self.view = view;
    }

    pub fn reset_mask(&mut self) {
        self.mask.reset();
    }

    pub fn mask_report(&self) -> MaskReport {
        self.mask.report()
    }

    /// The mask needs all samples since its start, thus it does not stop with the display.
    pub fn add_mask(&mut self, wide: [&[f32]; 2]) {
        self.mask.process(wide);
    }

    pub fn add_receiver(&mut self, bytes: &[u8], streams: &HashSet<Stream>) {
        if !streams.contains(&Stream::Rf) {
            return;
        }
        let len = bytes.len() / 2;
        let (mut i, mut q) = (vec![0.0; len], vec![0.0; len]);
        self.kernels.convert_u8(bytes, &mut i, &mut q);
        for (&i, &q) in i.iter().zip(&q) {
            self.rf.push(i, q);
        }
    }

    pub fn add_block(&mut self, signals: BlockSignals, streams: &HashSet<Stream>) {
        if streams.contains(&Stream::Spectrum) {
            let (samples, rate) = self.view.spectrum_signal.select(&signals);
            self.spectrum_rate = rate;
            for &x in samples {
                self.spectrum.push(x, 0.0);
            }
        }
        if streams.contains(&Stream::Scope) {
            let (samples, rate) = self.view.scope_signal.select(&signals);
            self.scope_rate = rate;
            // Two display widths are sufficient to find the trigger.
            let needed = (2.0 * self.view.scope_ms / 1e3 * rate) as usize + samples.len();
            self.scope.extend_from_slice(samples);
            let old = self.scope.len().saturating_sub(needed);
            self.scope.drain(..old);
        }
        if streams.contains(&Stream::Vector) {
            let [left, right] = signals.audio;
            let pairs = left.iter().zip(right).step_by(5);
            self.vector.extend(pairs.flat_map(|(&l, &r)| [l, r]));
        }
        if streams.contains(&Stream::Audio) {
            self.add_audio(&signals);
        }
    }

    fn add_audio(&mut self, signals: &BlockSignals) {
        const BANDWIDTH: f64 = 15e3;
        let rate = signals.audio_rate as u32;
        if self.audio_filters.is_none() {
            let filter = || Resampler::new(rate, AUDIO_RATE, BANDWIDTH);
            self.audio_filters = filter().zip(filter()).map(|(a, b)| [a, b]);
        }
        let Some(filters) = &mut self.audio_filters else {
            return;
        };
        for ((filter, input), output) in filters.iter_mut().zip(signals.audio).zip(&mut self.audio)
        {
            filter.process(input, output);
        }
    }

    /// Curves since the last call.
    pub fn frames(&mut self, carrier_offset: f64, streams: &HashSet<Stream>) -> Vec<Frame> {
        let mut frames = Vec::new();
        if let Some(frame) = self.rf_frame(carrier_offset) {
            frames.push(frame);
        }
        frames.extend(self.spectrum_frame());
        if streams.contains(&Stream::Scope) {
            frames.extend(self.scope_frame());
        }
        if !self.vector.is_empty() {
            let start = self.vector.len().saturating_sub(2 * VECTOR_POINTS);
            let points = self.vector.drain(..).skip(start);
            let points = points.map(|x| x / FULL_DEVIATION as f32);
            frames.push(Frame::new(Stream::Vector, points));
        }
        if !self.audio[0].is_empty() {
            let pairs = self.audio[0].iter().zip(&self.audio[1]);
            let samples = pairs.flat_map(|(&l, &r)| [l, r]);
            let samples = samples.map(|x| (x / FULL_DEVIATION as f32).clamp(-1.0, 1.0));
            frames.push(Frame::new(Stream::Audio, samples));
            self.audio.iter_mut().for_each(Vec::clear);
        }
        if streams.contains(&Stream::Mask) {
            let report = self.mask.report();
            if !report.hold.is_empty() {
                let (start, step) = MaskReport::AXIS;
                let axis = [start as f32, step as f32, report.hold.len() as f32];
                let values = axis.into_iter().chain(report.hold).chain(report.average);
                frames.push(Frame::new(Stream::Mask, values));
            }
        }
        frames
    }

    /// Mean and highest level in dBFS.
    fn rf_frame(&mut self, carrier_offset: f64) -> Option<Frame> {
        let (mean, highest) = self.rf.take_tone_power()?;
        let step = INPUT_RATE / RF_LEN as f64;
        let first = ((carrier_offset - RF_RANGE) / step).ceil() as i64;
        let count = (2.0 * RF_RANGE / step) as i64;
        let start = first as f64 * step - carrier_offset;
        let axis = [start as f32, step as f32, count as f32];
        let index = |n: i64| (first + n).rem_euclid(RF_LEN as i64) as usize;
        let curve = |values: Vec<f64>| (0..count).map(move |n| db(values[index(n)]));
        Some(Frame::new(
            Stream::Rf,
            axis.into_iter().chain(curve(mean)).chain(curve(highest)),
        ))
    }

    /// Mean and highest level in dB. 0 dB is a sine wave with a deviation of 75 kHz.
    fn spectrum_frame(&mut self) -> Option<Frame> {
        let (mean, highest) = self.spectrum.take_tone_power()?;
        let step = self.spectrum_rate / SPECTRUM_LEN as f64;
        let count = (self.view.spectrum_signal.bandwidth() / step) as usize;
        // A real sine wave has only half of its amplitude at the positive frequency.
        let scale = 4.0 / FULL_DEVIATION.powi(2);
        let axis = [0.0, step as f32, count as f32];
        let curve = |values: Vec<f64>| (0..count).map(move |n| db(values[n] * scale));
        Some(Frame::new(
            Stream::Spectrum,
            axis.into_iter().chain(curve(mean)).chain(curve(highest)),
        ))
    }

    /// Lowest and highest value for each column of the display, in kHz.
    fn scope_frame(&mut self) -> Option<Frame> {
        let len = (self.view.scope_ms / 1e3 * self.scope_rate) as usize;
        let last_start = self.scope.len().checked_sub(len)?;
        let start = match self.view.scope_trigger {
            Some(level) => {
                let level = (level * 1e3) as f32;
                let crossing = |w: &[f32]| w[0] < level && w[1] >= level;
                // Without a trigger event, the display shows the newest signal.
                self.scope[..=last_start.min(self.scope.len() - 1)]
                    .windows(2)
                    .rposition(crossing)
                    .unwrap_or(last_start)
            }
            None => last_start,
        };
        let samples = &self.scope[start..start + len];
        let per_column = len.div_ceil(SCOPE_COLUMNS).max(1);
        let columns = samples.chunks(per_column);
        let step = per_column as f64 / self.scope_rate * 1e3;
        let axis = [step as f32, columns.len() as f32];
        let extreme = |choose: fn(f32, f32) -> f32| {
            samples
                .chunks(per_column)
                .map(move |c| c.iter().copied().reduce(choose).unwrap_or(0.0) / 1e3)
        };
        let frame = Frame::new(
            Stream::Scope,
            axis.into_iter()
                .chain(extreme(f32::min))
                .chain(extreme(f32::max)),
        );
        Some(frame)
    }
}
