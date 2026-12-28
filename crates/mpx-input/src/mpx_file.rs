//! WAV files with an MPX signal.

use crate::Error;
use hound::{SampleFormat, WavReader};
use mpx_dsp::frontend::{MPX_BANDWIDTH, MPX_RATE};
use mpx_dsp::resample::Resampler;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

/// Resampler for an MPX signal, and the highest frequency that it keeps.
pub fn mpx_resampler(sample_rate: u32) -> Result<(Resampler, f64), Error> {
    // A sound card has a filter below half of its sample rate.
    let bandwidth = (f64::from(sample_rate) * 0.458).min(MPX_BANDWIDTH);
    let resampler = Resampler::new(sample_rate, MPX_RATE as u32, bandwidth)
        .filter(|_| bandwidth > 60e3)
        .ok_or_else(|| {
            format!("the sample rate {sample_rate} Hz is not suitable for MPX (use 192000 Hz)")
        })?;
    Ok((resampler, bandwidth))
}

/// Reads an MPX signal from a WAV file.
pub struct MpxFile {
    reader: WavReader<BufReader<File>>,
    resampler: Resampler,
    bandwidth: f64,
    /// Changes the sample values to Hz.
    scale: f64,
    channel: usize,
}

impl MpxFile {
    /// `full_scale` is the deviation in Hz for a sample value of 1.0. `channel` starts with 0.
    pub fn open(path: &Path, full_scale: f64, channel: usize) -> Result<Self, Error> {
        let reader =
            WavReader::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let spec = reader.spec();
        if channel >= usize::from(spec.channels) {
            return Err(format!("the file has only {} channels", spec.channels).into());
        }
        let (resampler, bandwidth) = mpx_resampler(spec.sample_rate)?;
        let scale = match spec.sample_format {
            SampleFormat::Float => full_scale,
            SampleFormat::Int => full_scale / f64::from(1u32 << (spec.bits_per_sample - 1)),
        };
        Ok(Self {
            reader,
            resampler,
            bandwidth,
            scale,
            channel,
        })
    }

    /// Highest frequency of the MPX signal in the file.
    pub fn bandwidth(&self) -> f64 {
        self.bandwidth
    }

    /// The next samples in Hz at [`MPX_RATE`]. `None` at the end of the file.
    pub fn read(&mut self) -> Result<Option<Vec<f32>>, Error> {
        const FRAMES: usize = 16_384;
        let channels = usize::from(self.reader.spec().channels);
        let count = FRAMES * channels;
        let samples: Vec<f64> = match self.reader.spec().sample_format {
            SampleFormat::Float => self
                .reader
                .samples::<f32>()
                .take(count)
                .map(|x| x.map(f64::from))
                .collect::<Result<_, _>>()?,
            SampleFormat::Int => self
                .reader
                .samples::<i32>()
                .take(count)
                .map(|x| x.map(f64::from))
                .collect::<Result<_, _>>()?,
        };
        if samples.is_empty() {
            return Ok(None);
        }
        let input: Vec<f32> = samples
            .iter()
            .skip(self.channel)
            .step_by(channels)
            .map(|x| (x * self.scale) as f32)
            .collect();
        let mut output = Vec::new();
        self.resampler.process(&input, &mut output);
        Ok(Some(output))
    }
}
