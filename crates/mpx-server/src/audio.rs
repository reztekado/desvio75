//! Audio for listening: for the audio output of this computer and for the browsers.

use crate::display::Stream;
use crate::flac::FlacEncoder;
use mpx_dsp::resample::Resampler;
use mpx_input::Error;
use mpx_meter::MonitorConfig;
use ogg::PacketWriter;
use ogg::writing::PacketWriteEndInfo;
use opusic_c::{Application, Bitrate, Channels, Encoder as OpusEncoder, SampleRate};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

/// Sample rate of the audio for the browsers.
pub const STREAM_RATE: u32 = 48_000;
/// Frames in one packet: 40 ms.
pub const PACKET_FRAMES: usize = 1920;

/// Level of the audio since the last report.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct AudioStatus {
    /// Peak in dBFS at the highest volume.
    pub peak_db: f64,
    /// True if the peaks are too high for the output at the current volume.
    pub is_clipped: bool,
}

/// Changes deviations in Hz to audio samples with the sample rate of an output.
pub struct AudioConverter {
    rate: u32,
    filters: Option<[Resampler; 2]>,
    /// Changes a deviation in Hz to the range from -1 to +1.
    scale: f32,
    /// Highest value since the last report.
    peak: f32,
}

impl AudioConverter {
    /// `full_scale` is the deviation in Hz for 0 dBFS.
    pub fn new(rate: u32, full_scale: f64) -> Self {
        Self {
            rate,
            filters: None,
            scale: (1.0 / full_scale) as f32,
            peak: 0.0,
        }
    }

    pub fn set_full_scale(&mut self, full_scale: f64) {
        self.scale = (1.0 / full_scale) as f32;
    }

    /// Level since the last call. `volume` is the gain after this converter.
    pub fn take_status(&mut self, volume: f32) -> AudioStatus {
        let peak = std::mem::take(&mut self.peak);
        AudioStatus {
            peak_db: 20.0 * f64::from(peak.max(1e-6)).log10(),
            is_clipped: peak * volume > 1.0,
        }
    }

    /// `None` if the sample rate is not possible.
    pub fn process(&mut self, audio: [&[f32]; 2], sample_rate: f64) -> Option<Vec<[f32; 2]>> {
        if self.filters.is_none() {
            self.filters = resampler(sample_rate, self.rate).map(|filter| [filter.clone(), filter]);
        }
        let filters = self.filters.as_mut()?;
        let mut output = [Vec::new(), Vec::new()];
        for ((filter, input), output) in filters.iter_mut().zip(audio).zip(&mut output) {
            filter.process(input, output);
        }
        let highest = |peak: f32, x: &f32| peak.max(x.abs());
        let peak = output.iter().flatten().fold(0.0, highest) * self.scale;
        self.peak = self.peak.max(peak);
        let frames = output[0].iter().zip(&output[1]);
        Some(
            frames
                .map(|(&l, &r)| [l * self.scale, r * self.scale])
                .collect(),
        )
    }
}

/// Changes the audio to the sample rate of the output.
fn resampler(input_rate: f64, output_rate: u32) -> Option<Resampler> {
    /// End of the flat range, relative to a low output rate.
    const PASS: f64 = 0.45;
    let pass = MonitorConfig::FULL_BANDWIDTH.min(PASS * f64::from(output_rate));
    Resampler::new(input_rate as u32, output_rate, pass)
}

/// Format of the audio for a browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioFormat {
    #[serde(rename = "opus_64")]
    Opus64,
    #[serde(rename = "opus_128")]
    Opus128,
    #[serde(rename = "opus_256")]
    Opus256,
    /// 16 bits, without loss.
    Flac,
}

/// Message with the audio of 40 ms.
///
/// It has the number of the stream as a 32-bit value, four bytes without a function, the signal
/// time of the first sample as a 64-bit value, and the data of the encoder.
pub struct AudioPacket {
    pub format: AudioFormat,
    pub bytes: Vec<u8>,
}

pub enum Codec {
    Opus(OpusEncoder),
    Flac(FlacEncoder),
}

struct Encoder {
    codec: Codec,
    /// Times of the blocks that the codec did not give back until now.
    times: VecDeque<f64>,
}

fn sample_16(x: f32) -> i32 {
    (x * 32767.0).round() as i32
}

impl Codec {
    fn new(format: AudioFormat) -> Result<Self, Error> {
        let kilobits = match format {
            AudioFormat::Opus64 => 64,
            AudioFormat::Opus128 => 128,
            AudioFormat::Opus256 => 256,
            AudioFormat::Flac => {
                return Ok(Self::Flac(FlacEncoder::new(STREAM_RATE, PACKET_FRAMES)?));
            }
        };
        let failed = |error| format!("Opus encoder: {error:?}");
        let mut encoder =
            OpusEncoder::new(Channels::Stereo, SampleRate::Hz48000, Application::Audio)
                .map_err(failed)?;
        encoder
            .set_bitrate(Bitrate::Value(kilobits * 1000))
            .map_err(failed)?;
        Ok(Self::Opus(encoder))
    }

    /// Data of the oldest block that is ready. It is empty if no block is ready.
    fn encode(&mut self, block: &[[f32; 2]]) -> Result<Vec<u8>, Error> {
        /// Highest length in RFC 6716 for 40 ms.
        const MAX_OPUS: usize = 2 * 1275 + 7;
        match self {
            Self::Opus(encoder) => {
                let mut output = vec![0; MAX_OPUS];
                let length = encoder
                    .encode_float_to_slice(block.as_flattened(), &mut output)
                    .map_err(|error| format!("Opus encoder: {error:?}"))?;
                output.truncate(length);
                Ok(output)
            }
            Self::Flac(encoder) => {
                let samples: Vec<[i32; 2]> = block.iter().map(|f| f.map(sample_16)).collect();
                encoder.encode(&samples)
            }
        }
    }
}

impl Encoder {
    fn new(format: AudioFormat) -> Result<Self, Error> {
        Ok(Self {
            codec: Codec::new(format)?,
            times: VecDeque::new(),
        })
    }

    /// Adds a block, and gives the message with the oldest block that is ready.
    fn encode(&mut self, block: &[[f32; 2]], time: f64) -> Result<Option<Vec<u8>>, Error> {
        self.times.push_back(time);
        let data = self.codec.encode(block)?;
        if data.is_empty() {
            return Ok(None);
        }
        let time = self.times.pop_front().unwrap_or(time);
        let mut message = Vec::with_capacity(16 + data.len());
        message.extend((Stream::Listen as u8 as f32).to_le_bytes());
        message.extend([0; 4]);
        message.extend(time.to_le_bytes());
        message.extend(data);
        Ok(Some(message))
    }
}

/// Writes audio with 48 kHz into a file.
pub enum FileEncoder {
    Opus {
        codec: Codec,
        file: PacketWriter<'static, BufWriter<File>>,
        /// The last packet waits, because it must have a mark at the end of the file.
        waiting: Option<Vec<u8>>,
        packets: u64,
    },
    Flac {
        encoder: FlacEncoder,
        file: BufWriter<File>,
        frames: u64,
    },
}

/// Number of the only signal in an Ogg file.
const OGG_STREAM: u32 = 1;

impl FileEncoder {
    pub fn create(path: &Path, format: AudioFormat) -> Result<Self, Error> {
        let file = BufWriter::new(File::create_new(path)?);
        Ok(match Codec::new(format)? {
            Codec::Flac(encoder) => {
                let mut file = file;
                file.write_all(encoder.header())?;
                Self::Flac {
                    encoder,
                    file,
                    frames: 0,
                }
            }
            codec @ Codec::Opus(_) => {
                let mut file = PacketWriter::new(file);
                for packet in opus_headers() {
                    file.write_packet(packet, OGG_STREAM, PacketWriteEndInfo::EndPage, 0)?;
                }
                Self::Opus {
                    codec,
                    file,
                    waiting: None,
                    packets: 0,
                }
            }
        })
    }

    /// The number of frames must be a multiple of [`PACKET_FRAMES`].
    pub fn write(&mut self, audio: &[[f32; 2]]) -> Result<(), Error> {
        /// One page of the file has the audio of 1 s, thus little is lost after an error.
        const PAGE: u64 = 25;
        for block in audio.as_chunks::<PACKET_FRAMES>().0 {
            match self {
                Self::Opus {
                    codec,
                    file,
                    waiting,
                    packets,
                } => {
                    if let Some(packet) = waiting.replace(codec.encode(block)?) {
                        *packets += 1;
                        let end = if *packets % PAGE == 0 {
                            PacketWriteEndInfo::EndPage
                        } else {
                            PacketWriteEndInfo::NormalPacket
                        };
                        let time = *packets * PACKET_FRAMES as u64;
                        file.write_packet(packet, OGG_STREAM, end, time)?;
                    }
                }
                Self::Flac {
                    encoder,
                    file,
                    frames,
                } => {
                    let samples: Vec<[i32; 2]> = block.iter().map(|f| f.map(sample_16)).collect();
                    file.write_all(&encoder.encode(&samples)?)?;
                    *frames += block.len() as u64;
                }
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<(), Error> {
        match self {
            Self::Opus {
                mut file,
                waiting,
                packets,
                ..
            } => {
                if let Some(packet) = waiting {
                    let time = (packets + 1) * PACKET_FRAMES as u64;
                    file.write_packet(packet, OGG_STREAM, PacketWriteEndInfo::EndStream, time)?;
                }
                file.into_inner().flush()?;
            }
            Self::Flac {
                encoder,
                mut file,
                frames,
            } => {
                // The number of samples is a value of 36 bits. The first 4 bits of the byte before
                // the last 32 bits belong to a different value.
                const LENGTH_POSITION: u64 = 21;
                let mut length = (frames & 0xF_FFFF_FFFF).to_be_bytes();
                length[3] |= encoder.header().get(21).copied().unwrap_or(0) & 0xF0;
                file.write_all(&encoder.finish()?)?;
                file.seek(SeekFrom::Start(LENGTH_POSITION))?;
                file.write_all(&length[3..])?;
                file.flush()?;
            }
        }
        Ok(())
    }
}

/// The two first packets of an Opus file (RFC 7845).
fn opus_headers() -> [Vec<u8>; 2] {
    /// Delay of the encoder in samples.
    const PRE_SKIP: u16 = 312;
    let mut head = b"OpusHead".to_vec();
    // The version and the number of channels.
    head.extend([1, 2]);
    head.extend(PRE_SKIP.to_le_bytes());
    head.extend(STREAM_RATE.to_le_bytes());
    // No gain, and the usual order of the channels.
    head.extend([0, 0, 0]);
    let vendor = b"Desvio75";
    let mut tags = b"OpusTags".to_vec();
    tags.extend((vendor.len() as u32).to_le_bytes());
    tags.extend(vendor);
    tags.extend(0u32.to_le_bytes());
    [head, tags]
}

/// Makes packets in all formats that the browsers need.
pub struct AudioStreamer {
    converter: AudioConverter,
    encoders: HashMap<AudioFormat, Encoder>,
    waiting: Vec<[f32; 2]>,
}

impl AudioStreamer {
    pub fn new(full_scale: f64) -> Self {
        Self {
            converter: AudioConverter::new(STREAM_RATE, full_scale),
            encoders: HashMap::new(),
            waiting: Vec::new(),
        }
    }

    pub fn converter(&mut self) -> &mut AudioConverter {
        &mut self.converter
    }

    /// Adds L and R, which are deviations in Hz.
    pub fn add(&mut self, audio: [&[f32]; 2], sample_rate: f64) {
        let frames = self.converter.process(audio, sample_rate).into_iter();
        let limited = frames.flatten().map(|f| f.map(|x| x.clamp(-1.0, 1.0)));
        self.waiting.extend(limited);
    }

    /// Complete packets. `clock` is the signal time of the last sample that was added.
    pub fn take_packets(
        &mut self,
        formats: &HashSet<AudioFormat>,
        clock: f64,
    ) -> Result<Vec<AudioPacket>, Error> {
        self.encoders.retain(|format, _| formats.contains(format));
        for &format in formats {
            if let Entry::Vacant(entry) = self.encoders.entry(format) {
                entry.insert(Encoder::new(format)?);
            }
        }
        let start = clock - self.waiting.len() as f64 / f64::from(STREAM_RATE);
        let (blocks, rest) = self.waiting.as_chunks::<PACKET_FRAMES>();
        let mut packets = Vec::new();
        for (n, block) in blocks.iter().enumerate() {
            let time = start + (n * PACKET_FRAMES) as f64 / f64::from(STREAM_RATE);
            for (&format, encoder) in &mut self.encoders {
                if let Some(bytes) = encoder.encode(block, time)? {
                    packets.push(AudioPacket { format, bytes });
                }
            }
        }
        self.waiting = rest.to_vec();
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::tone::measure_tone;
    use std::f64::consts::TAU;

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

    #[test]
    fn packets_have_the_time_of_their_first_sample() {
        const RATE: f64 = 75e3;
        const BLOCK: usize = 3750;
        let mut streamer = AudioStreamer::new(75e3);
        let formats = HashSet::from([AudioFormat::Opus128, AudioFormat::Flac]);
        let mut times = HashMap::<AudioFormat, Vec<f64>>::new();
        for n in 1..=100 {
            streamer.add([&[0.0; BLOCK]; 2], RATE);
            let clock = 1000.0 + (n * BLOCK) as f64 / RATE;
            for packet in streamer.take_packets(&formats, clock).unwrap() {
                assert_eq!(packet.bytes[..4], 9f32.to_le_bytes());
                let time = f64::from_le_bytes(packet.bytes[8..16].try_into().unwrap());
                times.entry(packet.format).or_default().push(time);
            }
        }
        for times in times.values() {
            assert!(times.len() >= 124);
            for (n, time) in times.iter().enumerate() {
                assert!(
                    (time - 1000.0 - 0.04 * n as f64).abs() < 2e-3,
                    "{n}: {time}"
                );
            }
        }
    }
}
