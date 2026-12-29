//! Curves and audio for the display.
//!
//! Each message is a series of 32-bit values. The first one is the number of the stream.

use crate::phosphor::{Phosphor, Resolution, Sweep};
use mpx_dsp::Kernels;
use mpx_dsp::frontend::{INPUT_RATE, MPX_RATE};
use mpx_dsp::spectrum::{PowerSpectrum, ShortSpectrum};
use mpx_input::Error;
use mpx_meter::{
    BlockSignals, Deemphasis, FULL_DEVIATION, MaskDetector, MaskMeter, MaskReport, MonitorChannels,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::f64::consts::TAU;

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
    Mask = 5,
    /// Second scope, with its own signal.
    Quadrature = 6,
    /// Mean spectrum of the audio.
    Audio = 7,
    /// Test of the receiver: see [`crate::receiver::ReceiverMeter`].
    Receiver = 8,
    /// Audio for the browser: see [`crate::audio::AudioPacket`].
    Listen = 9,
    /// Measurement of a test signal: see [`mpx_meter::TestToneMeter`]. The results are not a frame.
    Tone = 10,
    /// Pictures of the scope and of the second scope: see [`Phosphor`].
    Phosphor = 11,
    Phosphor2 = 12,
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
    /// The 38 kHz signal with a phase error of 90°.
    Quadrature,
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
            Self::Quadrature => (signals.quadrature, signals.audio_rate),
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
    pub second_scope_signal: Signal,
    /// Channels of the audio spectrum.
    pub audio_channels: MonitorChannels,
    /// Duration of the scope display in ms.
    pub scope_ms: f64,
    /// Points of the phosphor display.
    pub scope_resolution: Resolution,
    /// Starts the scope display when the signal goes up through this value in kHz.
    pub scope_trigger: Option<f64>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            spectrum_signal: Signal::Mpx,
            scope_signal: Signal::Mpx,
            second_scope_signal: Signal::Quadrature,
            audio_channels: MonitorChannels::Stereo,
            scope_ms: 5.0,
            scope_resolution: Resolution::default(),
            scope_trigger: Some(0.0),
        }
    }
}

impl View {
    fn sweep(&self, signal: Signal) -> Sweep {
        Sweep {
            time: self.scope_ms / 1e3,
            trigger: self.scope_trigger.map(|khz| khz * 1e3),
            // The full scale of the web page.
            range: if signal == Signal::Rds { 10e3 } else { 100e3 },
            resolution: self.scope_resolution,
        }
    }

    /// Checks the values, because they can come from a file or from the web page.
    pub fn check(&self) -> Result<(), Error> {
        if !(0.1..=100.0).contains(&self.scope_ms) {
            return Err("the time of the oscilloscope must be from 0.1 to 100 ms".into());
        }
        if !self.scope_trigger.is_none_or(f64::is_finite) {
            return Err("the trigger level is not a number".into());
        }
        Ok(())
    }
}

/// Message with one curve.
pub struct Frame {
    pub stream: Stream,
    pub bytes: Vec<u8>,
}

impl Frame {
    pub fn new(stream: Stream, values: impl IntoIterator<Item = f32>) -> Self {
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
    scopes: [Scope; 2],
    phosphors: [Phosphor; 2],
    /// One spectrum for each different channel.
    audio: Vec<AudioSpectrum>,
    deemphasis: Deemphasis,
    vector: Vec<f32>,
    mask: MaskMeter,
}

const RF_LEN: usize = 4096;
/// Range of the RF spectrum on each side of the station. With most frequency offsets, it includes the
/// full range of the receiver.
const RF_RANGE: f64 = 1.5e6;
const SPECTRUM_LEN: usize = 8192;
const SCOPE_COLUMNS: usize = 1000;
const VECTOR_POINTS: usize = 1500;

fn db(power: f64) -> f32 {
    (10.0 * power.max(1e-16).log10()) as f32
}

impl Display {
    pub fn new(
        kernels: Kernels,
        view: View,
        detector: MaskDetector,
        deemphasis: Deemphasis,
    ) -> Self {
        Self {
            kernels,
            view,
            rf: PowerSpectrum::new(RF_LEN),
            spectrum: PowerSpectrum::new(SPECTRUM_LEN),
            spectrum_rate: MPX_RATE,
            scopes: [Stream::Scope, Stream::Quadrature].map(Scope::new),
            phosphors: [Stream::Phosphor, Stream::Phosphor2]
                .map(|stream| Phosphor::new(kernels, stream)),
            audio: Vec::new(),
            deemphasis,
            vector: Vec::new(),
            mask: MaskMeter::new(detector),
        }
    }

    pub fn set_view(&mut self, view: View) {
        if view.spectrum_signal != self.view.spectrum_signal {
            self.spectrum = PowerSpectrum::new(SPECTRUM_LEN);
        }
        if view.audio_channels != self.view.audio_channels {
            self.audio.clear();
        }
        for scope in &mut self.scopes {
            scope.samples.clear();
        }
        self.phosphors.iter_mut().for_each(Phosphor::clear);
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
        let scope_signals = [self.view.scope_signal, self.view.second_scope_signal];
        for (scope, signal) in self.scopes.iter_mut().zip(scope_signals) {
            if streams.contains(&scope.stream) {
                scope.add(signal.select(&signals), &self.view);
            }
        }
        for (phosphor, signal) in self.phosphors.iter_mut().zip(scope_signals) {
            if streams.contains(&phosphor.stream) {
                let (samples, rate) = signal.select(&signals);
                phosphor.add(samples, rate, self.view.sweep(signal));
            } else {
                phosphor.clear();
            }
        }
        if streams.contains(&Stream::Audio) {
            let [left, right, sum, difference] = signals.channels;
            let channels = match self.view.audio_channels {
                MonitorChannels::Stereo => vec![left, right],
                MonitorChannels::Swapped => vec![right, left],
                MonitorChannels::Sum => vec![sum],
                MonitorChannels::Difference => vec![difference],
                MonitorChannels::PhaseTest => vec![signals.quadrature],
                MonitorChannels::Left => vec![left],
                MonitorChannels::Right => vec![right],
            };
            self.audio.resize_with(channels.len(), || {
                AudioSpectrum::new(signals.audio_rate, self.deemphasis)
            });
            for (spectrum, samples) in self.audio.iter_mut().zip(channels) {
                spectrum.add(samples);
            }
        }
        if streams.contains(&Stream::Vector) {
            let [left, right] = signals.audio;
            let pairs = left.iter().zip(right).step_by(5);
            self.vector.extend(pairs.flat_map(|(&l, &r)| [l, r]));
        }
    }

    /// Curves since the last call.
    pub fn frames(&mut self, carrier_offset: f64, streams: &HashSet<Stream>) -> Vec<Frame> {
        let mut frames = Vec::new();
        if let Some(frame) = self.rf_frame(carrier_offset) {
            frames.push(frame);
        }
        frames.extend(self.spectrum_frame());
        for scope in &self.scopes {
            if streams.contains(&scope.stream) {
                frames.extend(scope.frame(&self.view));
            }
        }
        let phosphors = self.phosphors.iter_mut();
        frames.extend(phosphors.filter_map(Phosphor::take_frame));
        frames.extend(self.audio_frame());
        if !self.vector.is_empty() {
            let start = self.vector.len().saturating_sub(2 * VECTOR_POINTS);
            let points = self.vector.drain(..).skip(start);
            let points = points.map(|x| x / FULL_DEVIATION as f32);
            frames.push(Frame::new(Stream::Vector, points));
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

    /// The first frequency, the number of values for each octave, the number of channels, and their
    /// levels in dB.
    fn audio_frame(&mut self) -> Option<Frame> {
        // All channels have the same samples, thus they are new at the same time.
        let is_new = self.audio.iter_mut().map(|a| std::mem::take(&mut a.is_new));
        if !is_new.fold(false, |any, new| any | new) {
            return None;
        }
        let axis = [AudioSpectrum::START, AudioSpectrum::POINTS].map(|x| x as f32);
        let levels = self.audio.iter().flat_map(AudioSpectrum::mean).map(db);
        let count = [self.audio.len() as f32];
        let values = axis.into_iter().chain(count).chain(levels);
        Some(Frame::new(Stream::Audio, values))
    }

    /// Mean and highest level in dBFS. Outside the range of the receiver, there is no value.
    fn rf_frame(&mut self, carrier_offset: f64) -> Option<Frame> {
        let (mean, highest) = self.rf.take_tone_power()?;
        let step = INPUT_RATE / RF_LEN as f64;
        let first = ((carrier_offset - RF_RANGE) / step).ceil() as i64;
        let count = (2.0 * RF_RANGE / step) as i64;
        let start = first as f64 * step - carrier_offset;
        let axis = [start as f32, step as f32, count as f32];
        let half = RF_LEN as i64 / 2;
        let curve = |values: Vec<f64>| {
            (first..first + count).map(move |bin| {
                if (-half..half).contains(&bin) {
                    db(values[bin.rem_euclid(RF_LEN as i64) as usize])
                } else {
                    f32::NAN
                }
            })
        };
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
}

/// Newest part of a signal for one scope display.
struct Scope {
    stream: Stream,
    samples: Vec<f32>,
    rate: f64,
}

impl Scope {
    fn new(stream: Stream) -> Self {
        Self {
            stream,
            samples: Vec::new(),
            rate: MPX_RATE,
        }
    }

    fn add(&mut self, (samples, rate): (&[f32], f64), view: &View) {
        self.rate = rate;
        // Two display widths are sufficient to find the trigger.
        let needed = (2.0 * view.scope_ms / 1e3 * rate) as usize + samples.len();
        self.samples.extend_from_slice(samples);
        let old = self.samples.len().saturating_sub(needed);
        self.samples.drain(..old);
    }

    /// Lowest and highest value for each column of the display, in kHz.
    fn frame(&self, view: &View) -> Option<Frame> {
        let len = (view.scope_ms / 1e3 * self.rate) as usize;
        let last_start = self.samples.len().checked_sub(len)?;
        let start = match view.scope_trigger {
            Some(level) => {
                let level = (level * 1e3) as f32;
                let crossing = |w: &[f32]| w[0] < level && w[1] >= level;
                // Without a trigger event, the display shows the newest signal.
                self.samples[..=last_start.min(self.samples.len() - 1)]
                    .windows(2)
                    .rposition(crossing)
                    .unwrap_or(last_start)
            }
            None => last_start,
        };
        let samples = &self.samples[start..start + len];
        let per_column = len.div_ceil(SCOPE_COLUMNS).max(1);
        let columns = samples.chunks(per_column);
        let step = per_column as f64 / self.rate * 1e3;
        let axis = [step as f32, columns.len() as f32];
        let extreme = |choose: fn(f32, f32) -> f32| {
            samples
                .chunks(per_column)
                .map(move |c| c.iter().copied().reduce(choose).unwrap_or(0.0) / 1e3)
        };
        let frame = Frame::new(
            self.stream,
            axis.into_iter()
                .chain(extreme(f32::min))
                .chain(extreme(f32::max)),
        );
        Some(frame)
    }
}

/// Energy of an audio channel in the last seconds on a logarithmic frequency axis.
///
/// Each value is the power in a band of 1/12 octave. Thus it does not change with the length of the
/// spectrum. 1 is a sine wave with a deviation of 75 kHz.
struct AudioSpectrum {
    spectrum: ShortSpectrum,
    /// Bands with their edges in steps of the spectrum, and with the gain of the de-emphasis.
    bands: Vec<Band>,
    /// Number of spectra in the mean value.
    count: usize,
    silence: Vec<f32>,
    recent: VecDeque<Vec<f64>>,
    is_new: bool,
}

struct Band {
    low: f64,
    high: f64,
    /// Power gain.
    gain: f64,
}

impl AudioSpectrum {
    const START: f64 = 10.0;
    const END: f64 = 22e3;
    /// Values and bands for each octave.
    const POINTS: f64 = 48.0;
    const BANDS: f64 = 12.0;
    /// Duration of the mean value in seconds.
    const AVERAGE: f64 = 10.0;
    const LEN: usize = 32768;
    /// The window is as long as possible for this length of the spectrum.
    const RESOLUTION: f64 = 1.91;

    fn new(rate: f64, deemphasis: Deemphasis) -> Self {
        let step = rate / Self::LEN as f64;
        let spectrum = ShortSpectrum::new(Self::RESOLUTION * step, rate, Self::LEN);
        let count = ((Self::END / Self::START).log2() * Self::POINTS) as usize;
        let band = |n| {
            let center = Self::START * 2f64.powf(n as f64 / Self::POINTS);
            let edge = |side: f64| center * 2f64.powf(side / Self::BANDS) / step;
            Band {
                low: edge(-0.5),
                high: edge(0.5),
                gain: 1.0 / (1.0 + (TAU * center * deemphasis.time_constant()).powi(2)),
            }
        };
        Self {
            count: (Self::AVERAGE * rate / spectrum.hop() as f64) as usize,
            spectrum,
            bands: (0..count).map(band).collect(),
            silence: Vec::new(),
            recent: VecDeque::new(),
            is_new: false,
        }
    }

    fn add(&mut self, samples: &[f32]) {
        self.silence.resize(samples.len(), 0.0);
        // A real signal has only half of its power at the positive frequencies.
        let scale = 4.0 / FULL_DEVIATION.powi(2) * self.spectrum.power_scale();
        self.spectrum.process([samples, &self.silence], |part| {
            let power = part.power();
            // Integral of the straight lines between the values, from 0 to each value.
            let mut sum = 0.0;
            let sums: Vec<f64> = power
                .windows(2)
                .map(|pair| {
                    let start = sum;
                    sum += f64::from(pair[0] + pair[1]) / 2.0;
                    start
                })
                .collect();
            let integral = |x: f64| {
                let (n, t) = (x as usize, x.fract());
                let (first, second) = (f64::from(power[n]), f64::from(power[n + 1]));
                sums[n] + t * first + t * t / 2.0 * (second - first)
            };
            let level = |b: &Band| (integral(b.high) - integral(b.low)) * b.gain * scale;
            if self.recent.len() == self.count {
                self.recent.pop_front();
            }
            self.recent
                .push_back(self.bands.iter().map(level).collect());
            self.is_new = true;
        });
    }

    /// Mean power of each band.
    fn mean(&self) -> impl Iterator<Item = f64> {
        let count = self.recent.len() as f64;
        (0..self.bands.len())
            .map(move |n| self.recent.iter().map(|power| power[n]).sum::<f64>() / count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_spectrum_shows_the_level_of_a_tone() {
        for frequency in [200.0, 1e3, 10e3] {
            let mut audio = AudioSpectrum::new(75e3, Deemphasis::Us50);
            let tone: Vec<f32> = (0..75_000)
                .map(|n| (TAU * frequency * f64::from(n) / 75e3).sin())
                .map(|x| (0.1 * FULL_DEVIATION * x) as f32)
                .collect();
            audio.add(&tone);
            let point = (frequency / AudioSpectrum::START).log2() * AudioSpectrum::POINTS;
            let mean: Vec<f64> = audio.mean().collect();
            let level = |offset: i32| db(mean[(point.round() as i32 + offset) as usize]);
            let deemphasis = 10.0 * (1.0 + (TAU * frequency * 50e-6).powi(2)).log10() as f32;
            let error = level(0) + 20.0 + deemphasis;
            assert!(error.abs() < 0.3, "{frequency}: {error}");
            assert!(level(24) < -90.0, "{frequency}: {}", level(24));
        }
    }
}
