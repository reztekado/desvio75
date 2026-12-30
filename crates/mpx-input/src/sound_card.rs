//! MPX signal from the input of a sound card.

use crate::Error;
use crate::mpx_file::mpx_resampler;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
};
use mpx_dsp::resample::Resampler;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

const QUEUE_BLOCKS: usize = 256;

/// The inputs that do not change the samples. A sound system such as PipeWire converts its inputs to
/// its own sample rate, usually 48 kHz, and gives no message. This removes the stereo and RDS parts
/// of an MPX signal. Thus, on Linux, only the direct inputs of the hardware are suitable.
#[cfg(target_os = "linux")]
fn devices() -> Result<Vec<Device>, Error> {
    let devices = mpx_sound::alsa_host()?.input_devices()?;
    let is_direct = |device: &Device| device.id().is_ok_and(|id| is_hardware(&id.to_string()));
    Ok(devices.filter(is_direct).collect())
}

/// On Windows, the standard input is the first one.
#[cfg(not(target_os = "linux"))]
fn devices() -> Result<Vec<Device>, Error> {
    let host = mpx_sound::default_host()?;
    let standard = host.default_input_device();
    let others = host.input_devices()?;
    let others = others.filter(|device| Some(device) != standard.as_ref());
    let others: Vec<_> = others.collect();
    Ok(standard.into_iter().chain(others).collect())
}

/// Each hardware input also has an identifier with the number of the card, which can change at each
/// start of the computer. Only the identifier with the name is used.
#[cfg(any(target_os = "linux", test))]
fn is_hardware(id: &str) -> bool {
    let card = id.strip_prefix("alsa:hw:CARD=");
    let name = card.and_then(|card| card.split(',').next());
    name.is_some_and(|name| name.parse::<u32>().is_err())
}

/// Names of the inputs, with their identifiers.
pub fn inputs() -> Result<Vec<(String, String)>, Error> {
    Ok(devices()?
        .into_iter()
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device.description().ok()?.name().to_owned();
            Some((id, name))
        })
        .collect())
}

/// An open sound card input.
pub struct SoundCard {
    /// The input stops when this value is dropped.
    _stream: Stream,
    blocks: Receiver<Vec<f32>>,
    /// Number of samples that the program did not get.
    lost_samples: Arc<AtomicU64>,
    sample_rate: u32,
    resampler: Resampler,
    bandwidth: f64,
    /// Changes the sample values to Hz.
    scale: f32,
}

impl SoundCard {
    /// Opens an input by its identifier, or the first input. `full_scale` is the deviation in
    /// Hz for the full range of the input. `channel` starts with 0.
    pub fn open(
        id: Option<&str>,
        sample_rate: u32,
        full_scale: f64,
        channel: usize,
    ) -> Result<Self, Error> {
        let mut devices = devices()?.into_iter();
        let device = match id {
            Some(id) => devices
                .find(|device| device.id().is_ok_and(|found| found.to_string() == id))
                .ok_or_else(|| format!("there is no sound card input '{id}'"))?,
            None => devices.next().ok_or("there is no sound card input")?,
        };
        let (resampler, bandwidth) = mpx_resampler(sample_rate)?;
        // The format with the highest resolution is the best one.
        let resolution = |format: SampleFormat| match format {
            SampleFormat::F32 => 4,
            SampleFormat::I32 => 3,
            SampleFormat::I24 => 2,
            SampleFormat::I16 => 1,
            _ => 0,
        };
        let supported = device
            .supported_input_configs()?
            .filter(|c| (c.min_sample_rate()..=c.max_sample_rate()).contains(&sample_rate))
            .filter(|c| usize::from(c.channels()) > channel && resolution(c.sample_format()) > 0)
            .max_by_key(|c| (resolution(c.sample_format()), u16::MAX - c.channels()))
            .ok_or_else(|| format!("this input does not support {sample_rate} Hz"))?;
        let config = StreamConfig {
            channels: supported.channels(),
            sample_rate,
            buffer_size: BufferSize::Default,
        };

        let (sender, blocks) = sync_channel(QUEUE_BLOCKS);
        let lost_samples = Arc::new(AtomicU64::new(0));
        let queue = Queue {
            sender,
            lost_samples: Arc::clone(&lost_samples),
            channel,
        };
        let stream = match supported.sample_format() {
            SampleFormat::F32 => queue.start::<f32>(&device, config),
            SampleFormat::I32 => queue.start::<i32>(&device, config),
            SampleFormat::I24 => queue.start::<cpal::I24>(&device, config),
            _ => queue.start::<i16>(&device, config),
        }?;
        stream.play()?;
        Ok(Self {
            _stream: stream,
            blocks,
            lost_samples,
            sample_rate,
            resampler,
            bandwidth,
            scale: full_scale as f32,
        })
    }

    /// Highest frequency of the MPX signal that this input can measure.
    pub fn bandwidth(&self) -> f64 {
        self.bandwidth
    }

    /// Duration of the lost samples in seconds. After an interruption in the sound system, this is only
    /// an estimate.
    pub fn lost_seconds(&self) -> f64 {
        self.lost_samples.load(Ordering::Relaxed) as f64 / f64::from(self.sample_rate)
    }

    /// Waits for the next samples in Hz at the MPX sample rate.
    pub fn read(&mut self) -> Result<Vec<f32>, Error> {
        const TIMEOUT: Duration = Duration::from_secs(3);
        let mut block = self
            .blocks
            .recv_timeout(TIMEOUT)
            .map_err(|_| "the sound card does not send data")?;
        block.iter_mut().for_each(|x| *x *= self.scale);
        let mut output = Vec::new();
        self.resampler.process(&block, &mut output);
        Ok(output)
    }
}

/// Sends the samples from the thread of the sound card.
struct Queue {
    sender: SyncSender<Vec<f32>>,
    lost_samples: Arc<AtomicU64>,
    channel: usize,
}

impl Queue {
    fn start<T>(self, device: &Device, config: StreamConfig) -> Result<Stream, cpal::Error>
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let channels = usize::from(config.channels);
        let interruptions = Arc::clone(&self.lost_samples);
        // The sound system does not tell the length of an interruption: 10 ms.
        let interruption = u64::from(config.sample_rate / 100);
        device.build_input_stream(
            config,
            move |data: &[T], _| {
                let samples = data.iter().skip(self.channel).step_by(channels);
                let block: Vec<f32> = samples.map(|&x| f32::from_sample(x)).collect();
                let count = block.len() as u64;
                // This function must not wait, because the sound card would lose samples.
                if self.sender.try_send(block).is_err() {
                    self.lost_samples.fetch_add(count, Ordering::Relaxed);
                }
            },
            move |error| {
                // After a permanent error, no more samples come, and `read` gives an error.
                if error.kind() == cpal::ErrorKind::Xrun {
                    interruptions.fetch_add(interruption, Ordering::Relaxed);
                }
            },
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::is_hardware;

    #[test]
    fn only_direct_inputs_are_used() {
        assert!(is_hardware("alsa:hw:CARD=Generic,DEV=0"));
        for id in [
            "alsa:hw:CARD=0,DEV=0",
            "alsa:plughw:CARD=Generic,DEV=0",
            "alsa:default",
            "alsa:pipewire",
        ] {
            assert!(!is_hardware(id), "{id}");
        }
    }
}
