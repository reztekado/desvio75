//! Audio output through the sound system of the computer: PipeWire on Linux and WASAPI on Windows.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream,
    StreamConfig,
};
use mpx_dsp::resample::Resampler;
use mpx_input::Error;
use mpx_meter::MonitorConfig;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Highest number of waiting frames, relative to the target.
const LIMIT: usize = 4;

/// Identifiers and names of the audio outputs.
pub fn outputs() -> Result<Vec<(String, String)>, Error> {
    let devices = cpal::default_host().output_devices()?;
    Ok(devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device.description().ok()?.name().to_owned();
            Some((id, name))
        })
        .collect())
}

/// Audio that waits for the sound system.
#[derive(Debug)]
struct Queue {
    /// Usual number of waiting frames.
    target: usize,
    frames: VecDeque<[f32; 2]>,
    /// False until sufficient audio waits, at the start and after an interruption.
    is_playing: bool,
    /// Position between the first two frames, from 0 to 1.
    position: f64,
}

impl Queue {
    /// A queue of 200 ms.
    fn new(rate: u32) -> Self {
        Self {
            target: rate as usize / 5,
            frames: VecDeque::new(),
            is_playing: false,
            position: 0.0,
        }
    }

    fn push(&mut self, frames: impl Iterator<Item = [f32; 2]>) {
        self.frames.extend(frames);
        // After an interruption, continue with the newest audio.
        if self.frames.len() > LIMIT * self.target {
            self.frames.drain(..self.frames.len() - self.target);
        }
    }

    /// The next frame, or silence.
    fn next(&mut self) -> [f32; 2] {
        /// Highest change of the speed. It cannot be heard.
        const MAX_CORRECTION: f64 = 0.002;
        let waiting = self.frames.len();
        if waiting >= self.target {
            self.is_playing = true;
        } else if waiting < 2 {
            self.is_playing = false;
        }
        if !self.is_playing {
            return [0.0; 2];
        }
        let (first, second) = (self.frames[0], self.frames[1]);
        let part = self.position as f32;
        let frame = [0, 1].map(|n| first[n] + part * (second[n] - first[n]));
        // The clocks of the receiver and of the sound card are different. A small change of the
        // speed keeps the queue at its target.
        let error = (waiting as f64 / self.target as f64 - 1.0).clamp(-1.0, 1.0);
        self.position += 1.0 + MAX_CORRECTION * error;
        while self.position >= 1.0 {
            self.position -= 1.0;
            self.frames.pop_front();
        }
        frame
    }
}

/// Data for the measurement thread and the audio thread.
struct Shared {
    queue: Mutex<Queue>,
    /// Bits of the 32-bit volume.
    volume: AtomicU32,
    has_failed: AtomicBool,
}

/// Level of the audio since the last report.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct AudioStatus {
    /// Peak in dBFS at the highest volume.
    pub peak_db: f64,
    /// True if the peaks are too high for the output at the current volume.
    pub is_clipped: bool,
}

/// An open audio output.
pub struct Speaker {
    /// The output stops when this value is dropped.
    _stream: Stream,
    shared: Arc<Shared>,
    /// Sample rate of the output. The sound system selects it.
    rate: u32,
    filters: Option<[Resampler; 2]>,
    /// Changes a deviation in Hz to the range from -1 to +1.
    scale: f32,
    /// Highest value since the last report.
    peak: f32,
}

impl Speaker {
    /// Opens an output by its identifier, or the standard output. `volume` is from 0 to 1, and
    /// `full_scale` is the deviation in Hz for 0 dBFS.
    pub fn open(id: Option<&str>, volume: f64, full_scale: f64) -> Result<Self, Error> {
        let host = cpal::default_host();
        let device = match id {
            Some(id) => host
                .output_devices()?
                .find(|device| device.id().is_ok_and(|found| found.to_string() == id))
                .ok_or_else(|| format!("There is no audio output '{id}'."))?,
            None => host
                .default_output_device()
                .ok_or("There is no audio output.")?,
        };
        let usable = |format: SampleFormat| match format {
            SampleFormat::F32 => 3,
            SampleFormat::I32 => 2,
            SampleFormat::I16 => 1,
            _ => 0,
        };
        // The output operates with the current sample rate of the system, and the program changes
        // the rate of the audio.
        let current = device.default_output_config()?;
        let rate = current.sample_rate();
        let selected = if usable(current.sample_format()) > 0 {
            current
        } else {
            device
                .supported_output_configs()?
                .filter(|c| (c.min_sample_rate()..=c.max_sample_rate()).contains(&rate))
                .filter(|c| usable(c.sample_format()) > 0)
                .max_by_key(|c| (c.channels() == 2, usable(c.sample_format())))
                .ok_or_else(|| format!("The output has no usable format with {rate} Hz."))?
                .with_sample_rate(rate)
        };
        let config = StreamConfig {
            channels: selected.channels(),
            sample_rate: rate,
            buffer_size: BufferSize::Default,
        };
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::new(rate)),
            volume: AtomicU32::default(),
            has_failed: AtomicBool::default(),
        });
        let stream = match selected.sample_format() {
            SampleFormat::F32 => start::<f32>(&device, config, &shared),
            SampleFormat::I32 => start::<i32>(&device, config, &shared),
            _ => start::<i16>(&device, config, &shared),
        }?;
        stream.play()?;
        let speaker = Self {
            _stream: stream,
            shared,
            rate,
            filters: None,
            scale: (1.0 / full_scale) as f32,
            peak: 0.0,
        };
        speaker.set_volume(volume);
        Ok(speaker)
    }

    pub fn set_volume(&self, volume: f64) {
        // The square gives an even change of the loudness.
        let gain = volume.clamp(0.0, 1.0).powi(2) as f32;
        self.shared.volume.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub fn set_full_scale(&mut self, full_scale: f64) {
        self.scale = (1.0 / full_scale) as f32;
    }

    /// Level since the last call.
    pub fn take_status(&mut self) -> AudioStatus {
        let peak = std::mem::take(&mut self.peak);
        let volume = f32::from_bits(self.shared.volume.load(Ordering::Relaxed));
        AudioStatus {
            peak_db: 20.0 * f64::from(peak.max(1e-6)).log10(),
            is_clipped: peak * volume > 1.0,
        }
    }

    /// Plays L and R, which are deviations in Hz.
    pub fn play(&mut self, audio: [&[f32]; 2], sample_rate: f64) {
        if self.filters.is_none() {
            self.filters = resampler(sample_rate, self.rate).map(|filter| [filter.clone(), filter]);
        }
        let Some([left, right]) = &mut self.filters else {
            self.shared.has_failed.store(true, Ordering::Relaxed);
            return;
        };
        let mut output = [Vec::new(), Vec::new()];
        left.process(audio[0], &mut output[0]);
        right.process(audio[1], &mut output[1]);
        let highest = |peak: f32, x: &f32| peak.max(x.abs());
        let peak = output.iter().flatten().fold(0.0, highest) * self.scale;
        self.peak = self.peak.max(peak);
        let scale = self.scale;
        let frames = output[0].iter().zip(&output[1]);
        let frames = frames.map(|(&l, &r)| [l * scale, r * scale]);
        let mut queue = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.push(frames);
    }

    /// True if the output does not operate, for example because it was disconnected.
    pub fn has_failed(&self) -> bool {
        self.shared.has_failed.load(Ordering::Relaxed)
    }
}

/// Changes the audio to the sample rate of the output.
fn resampler(input_rate: f64, output_rate: u32) -> Option<Resampler> {
    /// End of the flat range, relative to a low output rate.
    const PASS: f64 = 0.45;
    let pass = MonitorConfig::FULL_BANDWIDTH.min(PASS * f64::from(output_rate));
    Resampler::new(input_rate as u32, output_rate, pass)
}

fn start<T>(
    device: &Device,
    config: StreamConfig,
    shared: &Arc<Shared>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let (audio, errors) = (Arc::clone(shared), Arc::clone(shared));
    device.build_output_stream(
        config,
        move |output: &mut [T], _: &OutputCallbackInfo| {
            let volume = f32::from_bits(audio.volume.load(Ordering::Relaxed));
            let mut queue = audio.queue.lock().unwrap_or_else(|e| e.into_inner());
            for frame in output.chunks_mut(channels) {
                let [left, right] = queue.next().map(|x| (x * volume).clamp(-1.0, 1.0));
                let samples = if channels == 1 {
                    [(left + right) / 2.0; 2]
                } else {
                    [left, right]
                };
                // Additional channels, for example of a surround system, are silent.
                for (n, out) in frame.iter_mut().enumerate() {
                    *out = T::from_sample(samples.get(n).copied().unwrap_or(0.0));
                }
            }
        },
        move |error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            // These events are not permanent errors.
            if !matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun) {
                errors.has_failed.store(true, Ordering::Relaxed);
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::tone::measure_tone;
    use std::f64::consts::TAU;

    const RATE: u32 = 48_000;
    const TARGET: usize = RATE as usize / 5;

    /// Plays with different clocks, and gives the lowest and highest number of waiting frames.
    fn play(received: usize, played: usize) -> (usize, usize) {
        let mut queue = Queue::new(RATE);
        let mut range = (usize::MAX, 0);
        for block in 0..4000 {
            queue.push(std::iter::repeat_n([0.5, -0.5], received));
            for _ in 0..played {
                let frame = queue.next();
                if block > 100 {
                    assert_eq!(frame, [0.5, -0.5], "interruption in block {block}");
                }
            }
            if block > 100 {
                range = (
                    range.0.min(queue.frames.len()),
                    range.1.max(queue.frames.len()),
                );
            }
        }
        range
    }

    #[test]
    fn different_clocks_cause_no_interruption() {
        // 0.1% is much more than the error of a real clock.
        for (received, played) in [(1000, 1000), (1001, 1000), (1000, 1001)] {
            let (low, high) = play(received, played);
            println!("{received}/{played}: {low} to {high} frames");
            assert!(low > TARGET / 4 && high < 2 * TARGET);
        }
    }

    #[test]
    fn interruption_gives_silence_and_then_new_audio() {
        let mut queue = Queue::new(RATE);
        assert_eq!(queue.next(), [0.0; 2]);
        queue.push(std::iter::repeat_n([1.0; 2], TARGET - 1));
        assert_eq!(queue.next(), [0.0; 2]);
        queue.push(std::iter::repeat_n([1.0; 2], 1));
        assert_eq!(queue.next(), [1.0; 2]);
        // Too much audio: the queue keeps only the newest part.
        queue.push(std::iter::repeat_n([0.25; 2], 2 * LIMIT * TARGET));
        assert_eq!(queue.frames.len(), TARGET);
    }
    #[test]
    fn all_usual_sample_rates_have_the_correct_level() {
        const INPUT: f64 = 75e3;
        let tone: Vec<f32> = (0..INPUT as usize / 2)
            .map(|n| (TAU * 1e3 / INPUT * n as f64).sin() as f32)
            .collect();
        for rate in [
            16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 384_000,
        ] {
            let mut output = Vec::new();
            let mut filter = resampler(INPUT, rate).unwrap();
            filter.process(&tone, &mut output);
            let expected = f64::from(rate) / 2.0;
            assert!((output.len() as f64 - expected).abs() < 0.01 * expected);
            let (amplitude, _) = measure_tone(&output[1000..], 1e3, f64::from(rate));
            assert!((amplitude - 1.0).abs() < 1e-3, "{rate} Hz: {amplitude}");
        }
    }
}
