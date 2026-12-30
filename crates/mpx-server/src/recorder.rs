//! Records the receiver samples, the MPX signal and the audio.
//!
//! Each recording has its own thread, because a slow drive must not stop the measurements.

use crate::audio::{AudioConverter, AudioFormat, FileEncoder, PACKET_FRAMES, STREAM_RATE};
use hound::{SampleFormat, WavSpec, WavWriter};
use jiff::ZonedDateTime;
use jiff::civil::Date;
use mpx_dsp::Kernels;
use mpx_dsp::frontend::{INPUT_RATE, MPX_RATE};
use mpx_input::Error;
use mpx_meter::{BlockSignals, Deemphasis, Monitor, MonitorChannels, MonitorConfig};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::{self, JoinHandle};

const DIRECTORY: &str = "desvio75-recordings";
/// Deviation in Hz for the full range of an MPX file.
const MPX_FULL_SCALE: f64 = 150e3;
/// Blocks that can wait for the drive. For receiver samples, this is approximately 8 s.
const QUEUE: usize = 600;

/// Settings of the permanent audio recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecorderSettings {
    pub audio: bool,
    pub format: AudioFormat,
    /// Length of each file. The files start at full multiples of it.
    pub minutes: u32,
    pub keep_days: u32,
}

impl Default for RecorderSettings {
    fn default() -> Self {
        Self {
            audio: false,
            format: AudioFormat::Opus64,
            minutes: 60,
            keep_days: 30,
        }
    }
}

impl RecorderSettings {
    pub fn check(&self) -> Result<(), Error> {
        if !(1..=1440).contains(&self.minutes) {
            return Err("an audio file can have from 1 to 1440 minutes".into());
        }
        if !(1..=3650).contains(&self.keep_days) {
            return Err("the recordings can stay from 1 to 3650 days".into());
        }
        Ok(())
    }
}

/// Signal of a recording that the user starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signal {
    /// Receiver samples with 8 bits.
    Iq,
    Mpx,
}

/// The settings that a recording needs.
#[derive(Clone, Copy, Debug)]
pub struct Station {
    pub frequency_mhz: f64,
    /// Nominal frequency of the station relative to the center of the receiver.
    pub offset_khz: f64,
    pub deemphasis: Deemphasis,
    /// Deviation in Hz for 0 dBFS of the audio.
    pub full_scale: f64,
}

enum Data {
    Bytes(Vec<u8>),
    Mpx(Vec<f32>),
    Audio(Vec<[f32; 2]>),
}

enum Writer {
    Raw(BufWriter<File>),
    Wav(WavWriter<BufWriter<File>>),
    Audio(Box<FileEncoder>),
}

impl Writer {
    fn write(&mut self, data: Data) -> Result<(), Error> {
        match (self, data) {
            (Self::Raw(file), Data::Bytes(bytes)) => file.write_all(&bytes)?,
            (Self::Wav(file), Data::Mpx(samples)) => {
                let mut writer = file.get_i16_writer(samples.len() as u32);
                for x in samples {
                    let value = f64::from(x) / MPX_FULL_SCALE * 32768.0;
                    // The conversion limits the value.
                    writer.write_sample(value.round() as i16);
                }
                writer.flush()?;
            }
            (Self::Audio(encoder), Data::Audio(frames)) => encoder.write(&frames)?,
            _ => unreachable!("each recording has only one type of data"),
        }
        Ok(())
    }

    fn finish(self) -> Result<(), Error> {
        match self {
            Self::Raw(mut file) => file.flush()?,
            Self::Wav(file) => file.finalize()?,
            Self::Audio(encoder) => encoder.finish()?,
        }
        Ok(())
    }
}

/// An active recording for the display.
#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    name: String,
    seconds: f64,
    /// `None` without a fixed end.
    total: Option<f64>,
}

struct Recording {
    progress: Progress,
    data: SyncSender<Data>,
    thread: JoinHandle<Result<(), Error>>,
}

impl Recording {
    fn start(path: &Path, writer: Writer, total: Option<f64>) -> Result<Self, Error> {
        let (data, blocks) = sync_channel(QUEUE);
        let thread = thread::Builder::new()
            .name("recorder".to_owned())
            .spawn(move || run(writer, &blocks))?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Ok(Self {
            progress: Progress {
                name: name.into_owned(),
                seconds: 0.0,
                total,
            },
            data,
            thread,
        })
    }

    /// Gives false if the recording cannot continue.
    fn add(&mut self, data: Data, seconds: f64) -> bool {
        self.progress.seconds += seconds;
        match self.data.try_send(data) {
            Ok(()) => !self.is_complete(),
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }

    fn is_complete(&self) -> bool {
        /// Rounding errors of the sum.
        const TOLERANCE: f64 = 1e-6;
        let Progress { seconds, total, .. } = self.progress;
        total.is_some_and(|total| seconds >= total - TOLERANCE)
    }

    /// Ends the signal. The thread then writes the data that still wait.
    fn finish(self) -> Finishing {
        Finishing {
            name: self.progress.name,
            thread: self.thread,
        }
    }
}

/// A recording that is complete, but a part of its data can still wait for the drive.
struct Finishing {
    name: String,
    thread: JoinHandle<Result<(), Error>>,
}

impl Finishing {
    /// Waits until all data are in the file.
    fn result(self) -> Result<(), Error> {
        let result = self
            .thread
            .join()
            .map_err(|_| "the recording stopped with an error")?;
        result.map_err(|error| format!("{}: {error}", self.name).into())
    }
}

fn run(mut writer: Writer, blocks: &Receiver<Data>) -> Result<(), Error> {
    for data in blocks {
        writer.write(data)?;
    }
    writer.finish()
}

/// Name and size of a file for the display.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecordingFile {
    name: String,
    size: u64,
}

/// The directory with the recordings. It is near the settings file.
#[derive(Clone, Debug)]
pub struct RecordingDirectory(PathBuf);

impl RecordingDirectory {
    pub fn new(settings: &Path) -> Self {
        Self(settings.with_file_name(DIRECTORY))
    }

    /// Path of a recording. Other files are not possible, because the name can come from the
    /// browser.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let (start, extension) = name.rsplit_once('.')?;
        let is_simple = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        let is_recording = day_of(name).is_some()
            && start.chars().all(is_simple)
            && ["cu8", "wav", "flac", "opus"].contains(&extension);
        is_recording.then(|| self.0.join(name))
    }

    /// All recordings, with the newest one first.
    fn list(&self) -> Vec<RecordingFile> {
        let files = fs::read_dir(&self.0).into_iter().flatten().flatten();
        let mut files: Vec<RecordingFile> = files
            .filter_map(|file| {
                let name = file.file_name().into_string().ok()?;
                self.path(&name)?;
                let size = file.metadata().ok()?.len();
                Some(RecordingFile { name, size })
            })
            .collect();
        files.sort_by(|a, b| b.name.cmp(&a.name));
        files
    }

    /// Deletes old audio files. The user must delete the other recordings.
    fn delete_old_audio(&self, keep_days: u32) {
        let days = jiff::Span::new().days(i64::from(keep_days));
        let Ok(first) = ZonedDateTime::now().date().checked_sub(days) else {
            return;
        };
        for RecordingFile { name, .. } in self.list() {
            let is_audio = name.ends_with(".opus") || name.ends_with(".flac");
            if is_audio && day_of(&name).is_some_and(|day| day < first) {
                let _ = fs::remove_file(self.0.join(name));
            }
        }
    }
}

/// The name of a recording starts with its date.
fn day_of(name: &str) -> Option<Date> {
    let date = name.get(..10)?;
    date.parse()
        .ok()
        .filter(|day: &Date| day.to_string() == date)
}

/// Permanent recording of the audio. It has its own decoder, thus the selections for listening have
/// no effect.
struct AudioRecorder {
    monitor: Monitor,
    converter: AudioConverter,
    waiting: Vec<[f32; 2]>,
    recording: Recording,
}

/// All recordings.
pub struct Recorder {
    kernels: Kernels,
    directory: RecordingDirectory,
    station: Option<Station>,
    signals: Vec<(Signal, Recording)>,
    audio: Option<AudioRecorder>,
    /// Number of the interval of the last audio file. `None` if the audio recording is off. After an error,
    /// there is an interval without a recording, and the next one makes a new attempt.
    slot: Option<i64>,
    finishing: Vec<Finishing>,
    /// Errors since the last call of [`Self::poll`].
    errors: Vec<String>,
    is_changed: bool,
    files: Vec<RecordingFile>,
    error: Option<String>,
}

#[derive(Serialize)]
pub struct RecorderStatus<'a> {
    settings: &'a RecorderSettings,
    directory: String,
    files: &'a [RecordingFile],
    error: Option<&'a str>,
}

fn slot(minutes: u32) -> i64 {
    let now = ZonedDateTime::now();
    let minute = i64::from(now.hour()) * 60 + i64::from(now.minute());
    i64::from(now.day_of_year()) * 10_000 + minute / i64::from(minutes)
}

impl Recorder {
    pub fn new(kernels: Kernels, directory: RecordingDirectory) -> Self {
        Self {
            kernels,
            files: directory.list(),
            directory,
            station: None,
            signals: Vec::new(),
            audio: None,
            slot: None,
            finishing: Vec::new(),
            errors: Vec::new(),
            is_changed: false,
            error: None,
        }
    }

    pub fn status<'a>(&'a self, settings: &'a RecorderSettings) -> RecorderStatus<'a> {
        RecorderStatus {
            settings,
            directory: self.directory.0.display().to_string(),
            files: &self.files,
            error: self.error.as_deref(),
        }
    }

    pub fn progress(&self) -> Vec<Progress> {
        let signals = self.signals.iter().map(|(_, recording)| recording);
        let audio = self.audio.iter().map(|audio| &audio.recording);
        signals
            .chain(audio)
            .map(|recording| recording.progress.clone())
            .collect()
    }

    /// A new station or new settings. All recordings end, and the audio recording starts again.
    pub fn start(&mut self, station: Station, settings: &RecorderSettings) {
        self.stop();
        self.station = Some(station);
        self.error = None;
        if settings.audio {
            self.start_audio(settings);
        }
    }

    /// Ends all recordings.
    pub fn stop(&mut self) {
        self.station = None;
        for signal in [Signal::Iq, Signal::Mpx] {
            self.stop_signal(signal);
        }
        self.stop_audio();
        self.slot = None;
    }

    fn report(&mut self, error: &Error) {
        self.errors.push(error.to_string());
    }

    fn create(&mut self, kind: &str, extension: &str) -> Result<(PathBuf, Station), Error> {
        let station = self.station.ok_or("Start a receiver first.")?;
        fs::create_dir_all(&self.directory.0)?;
        let time = ZonedDateTime::now().strftime("%Y-%m-%d_%H%M%S").to_string();
        let frequency = station.frequency_mhz;
        // Two recordings can start in the same second.
        let number = |n: u32| {
            if n == 1 {
                String::new()
            } else {
                format!("_{n}")
            }
        };
        let path = (1..)
            .map(|n| format!("{time}_{frequency}MHz{kind}{}.{extension}", number(n)))
            .map(|name| self.directory.0.join(name))
            .find(|path| !path.exists())
            .ok_or("there is no free file name")?;
        self.is_changed = true;
        Ok((path, station))
    }

    /// Records a signal for some seconds.
    pub fn start_signal(&mut self, signal: Signal, seconds: f64) -> Result<(), Error> {
        // A WAV file with more than 4 GB is not possible.
        const MAX_SECONDS: f64 = 6600.0;
        if !(1.0..=MAX_SECONDS).contains(&seconds) {
            return Err(format!("the recording can have from 1 to {MAX_SECONDS} s").into());
        }
        self.stop_signal(signal);
        let (path, writer) = match signal {
            Signal::Iq => {
                let offset = self.station.map_or(0.0, |station| station.offset_khz);
                let (path, _) = self.create(&format!("_iq_{offset}kHz"), "cu8")?;
                let file = File::create_new(&path)?;
                (path, Writer::Raw(BufWriter::with_capacity(1 << 20, file)))
            }
            Signal::Mpx => {
                let (path, _) = self.create("_mpx_150kHz", "wav")?;
                let spec = WavSpec {
                    channels: 1,
                    sample_rate: MPX_RATE as u32,
                    bits_per_sample: 16,
                    sample_format: SampleFormat::Int,
                };
                (path.clone(), Writer::Wav(WavWriter::create(path, spec)?))
            }
        };
        let recording = Recording::start(&path, writer, Some(seconds))?;
        self.signals.push((signal, recording));
        Ok(())
    }

    pub fn stop_signal(&mut self, signal: Signal) {
        if let Some(index) = self.signals.iter().position(|(s, _)| *s == signal) {
            let (_, recording) = self.signals.remove(index);
            self.finish(recording);
        }
    }

    fn finish(&mut self, recording: Recording) {
        // A slow drive must not stop the measurements, thus `poll` gets the result.
        self.finishing.push(recording.finish());
    }

    /// Gets the results of the recordings that are fully in their files.
    fn collect(&mut self) {
        let complete: Vec<Finishing> = self
            .finishing
            .extract_if(.., |recording| recording.thread.is_finished())
            .collect();
        for recording in complete {
            self.is_changed = true;
            if let Err(error) = recording.result() {
                self.report(&error);
            }
        }
    }

    fn start_audio(&mut self, settings: &RecorderSettings) {
        self.slot = Some(slot(settings.minutes));
        match self.audio_recorder(settings) {
            Ok(audio) => self.audio = Some(audio),
            Err(error) => self.report(&error),
        }
    }

    fn audio_recorder(&mut self, settings: &RecorderSettings) -> Result<AudioRecorder, Error> {
        /// The recording has no pilot.
        const LOW_PASS: f64 = 15e3;
        let extension = match settings.format {
            AudioFormat::Flac => "flac",
            _ => "opus",
        };
        let (path, station) = self.create("", extension)?;
        self.directory.delete_old_audio(settings.keep_days);
        let encoder = FileEncoder::create(&path, settings.format)?;
        Ok(AudioRecorder {
            monitor: Monitor::new(
                self.kernels,
                MonitorConfig {
                    channels: MonitorChannels::Stereo,
                    low_pass: LOW_PASS,
                    deemphasis: station.deemphasis,
                },
            ),
            converter: AudioConverter::new(STREAM_RATE, station.full_scale),
            waiting: Vec::new(),
            recording: Recording::start(&path, Writer::Audio(Box::new(encoder)), None)?,
        })
    }

    fn stop_audio(&mut self) {
        if let Some(audio) = self.audio.take() {
            self.finish(audio.recording);
        }
    }

    fn add(&mut self, signal: Signal, data: impl FnOnce() -> Data, seconds: f64) {
        let Some((_, recording)) = self.signals.iter_mut().find(|(s, _)| *s == signal) else {
            return;
        };
        if !recording.add(data(), seconds) {
            if !recording.is_complete() {
                self.errors
                    .push("The drive is too slow or full. The recording ended early.".to_owned());
            }
            self.stop_signal(signal);
        }
    }

    /// Adds interleaved 8-bit receiver samples.
    pub fn add_samples(&mut self, bytes: &[u8]) {
        let seconds = bytes.len() as f64 / 2.0 / INPUT_RATE;
        self.add(Signal::Iq, || Data::Bytes(bytes.to_vec()), seconds);
    }

    pub fn add_block(&mut self, signals: &BlockSignals) {
        let seconds = signals.mpx.len() as f64 / MPX_RATE;
        self.add(Signal::Mpx, || Data::Mpx(signals.mpx.to_vec()), seconds);
        let Some(audio) = &mut self.audio else {
            return;
        };
        let rate = audio.monitor.rate();
        let samples = audio.monitor.process(signals);
        let frames = audio.converter.process(samples, rate).into_iter().flatten();
        audio
            .waiting
            .extend(frames.map(|frame| frame.map(|x| x.clamp(-1.0, 1.0))));
        let complete = audio.waiting.len() / PACKET_FRAMES * PACKET_FRAMES;
        if complete == 0 {
            return;
        }
        let rest = audio.waiting.split_off(complete);
        let data = Data::Audio(std::mem::replace(&mut audio.waiting, rest));
        let seconds = complete as f64 / f64::from(STREAM_RATE);
        if !audio.recording.add(data, seconds) {
            self.errors
                .push("The drive is too slow or full. The audio recording ended.".to_owned());
            self.stop_audio();
        }
    }

    /// Starts the next audio file at the end of its interval. Gives true if the status is different.
    pub fn poll(&mut self, settings: &RecorderSettings) -> bool {
        if self.slot.is_some_and(|last| last != slot(settings.minutes)) {
            self.stop_audio();
            self.error = None;
            self.start_audio(settings);
        }
        self.collect();
        if let Some(error) = self.errors.drain(..).next_back() {
            self.error = Some(error);
            self.is_changed = true;
        }
        let is_changed = std::mem::take(&mut self.is_changed);
        if is_changed {
            self.files = self.directory.list();
        }
        is_changed
    }

    pub fn delete(&mut self, name: &str) -> Result<(), Error> {
        let is_active = self.progress().iter().any(|active| active.name == name)
            || self.finishing.iter().any(|active| active.name == name);
        if is_active {
            return Err("First, stop this recording.".into());
        }
        let path = self.directory.path(name).ok_or("this is not a recording")?;
        fs::remove_file(path)?;
        self.is_changed = true;
        Ok(())
    }

    /// True if the audio recording does not agree with the settings.
    pub fn is_missing(&self, settings: &RecorderSettings) -> bool {
        settings.audio != self.audio.is_some()
    }
}

impl Drop for Recorder {
    /// Waits until all data are in the files.
    fn drop(&mut self) {
        self.stop();
        for recording in self.finishing.drain(..) {
            let _ = recording.result();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;
    use mpx_input::mpx_file::MpxFile;
    use mpx_meter::{Analyzer, AnalyzerConfig};
    use mpx_sim::{FmConfig, FmGenerator, Preset};

    const STATION: Station = Station {
        frequency_mhz: 104.5,
        offset_khz: 300.0,
        deemphasis: Deemphasis::Us75,
        full_scale: 75e3,
    };

    /// Records the simulated station for some seconds in all formats, and measures the files.
    #[test]
    fn recordings_have_the_correct_signals() {
        let directory = std::env::temp_dir().join(format!("desvio75-rec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut generator = FmGenerator::new(&FmConfig {
            sample_rate: INPUT_RATE,
            carrier_offset: 300e3,
            level_dbfs: -3.0,
            noise: None,
            echo: None,
            am: None,
            mpx: Preset::find("station").unwrap().config(),
        });
        let mut bytes = vec![0; 480_000];
        let mut blocks: Vec<Vec<u8>> = Vec::new();
        for _ in 0..40 {
            generator.fill_u8(&mut bytes);
            blocks.push(bytes.clone());
        }
        for format in [AudioFormat::Opus128, AudioFormat::Flac] {
            let files = RecordingDirectory::new(&directory.join("settings.json"));
            let mut recorder = Recorder::new(kernels, files);
            let settings = RecorderSettings {
                audio: true,
                format,
                minutes: 1440,
                ..Default::default()
            };
            recorder.start(STATION, &settings);
            recorder.start_signal(Signal::Iq, 3.0).unwrap();
            recorder.start_signal(Signal::Mpx, 3.0).unwrap();
            let mut analyzer = Analyzer::new(kernels, &AnalyzerConfig::default());
            for block in &blocks {
                recorder.add_samples(block);
                analyzer.process_u8_with(block, |signals| recorder.add_block(&signals));
            }
            assert_eq!(recorder.progress().len(), 1, "only the audio continues");
            recorder.stop();
            wait(&mut recorder, &settings);
            assert_eq!(recorder.error, None);
            let find = |end: &str| {
                let file = recorder.files.iter().find(|file| file.name.ends_with(end));
                recorder.directory.path(&file.unwrap().name).unwrap()
            };
            let iq = fs::read(find("_iq_300kHz.cu8")).unwrap();
            assert_eq!(iq.len(), 14_400_000);
            assert_eq!(iq[..480_000], blocks[0]);

            let mut file = MpxFile::open(&find("_mpx_150kHz.wav"), MPX_FULL_SCALE, 0).unwrap();
            let mut analyzer = Analyzer::new(kernels, &AnalyzerConfig::default());
            while let Some(mpx) = file.read().unwrap() {
                analyzer.process_mpx(&mpx);
            }
            let pilot = analyzer.report().pilot.deviation;
            assert!((pilot - 6750.0).abs() < 10.0, "{pilot}");

            let (path, frames) = match format {
                AudioFormat::Flac => {
                    let path = find(".flac");
                    let mut reader = claxon::FlacReader::open(&path).unwrap();
                    let samples: Vec<f32> = reader
                        .samples()
                        .map(|x| x.unwrap() as f32 / 32768.0)
                        .collect();
                    let frames: Vec<[f32; 2]> = samples.as_chunks::<2>().0.to_vec();
                    let length = reader.streaminfo().samples;
                    assert_eq!(length, Some(frames.len() as u64));
                    (path, frames)
                }
                _ => {
                    let path = find(".opus");
                    (path.clone(), decode_opus(&path))
                }
            };
            assert!((frames.len() as f64 / 48e3 - 4.0).abs() < 0.2, "{path:?}");
            // 400 Hz left and 1500 Hz right with 40% and the de-emphasis.
            for (channel, frequency) in [(0, 400.0), (1, 1500.0)] {
                let samples: Vec<f32> =
                    frames[48_000..144_000].iter().map(|f| f[channel]).collect();
                let level = mpx_dsp::tone::measure_tone(&samples, frequency, 48e3).0;
                let expected = 0.4 / (std::f64::consts::TAU * frequency * 75e-6).hypot(1.0);
                assert!((level / expected - 1.0).abs() < 0.03, "{level} {expected}");
            }
            fs::remove_dir_all(&directory).unwrap();
        }
    }

    /// Waits until all recordings are in their files.
    fn wait(recorder: &mut Recorder, settings: &RecorderSettings) {
        while !recorder.finishing.is_empty() {
            thread::sleep(std::time::Duration::from_millis(5));
            recorder.poll(settings);
        }
    }

    #[test]
    fn audio_recording_continues_after_fast_starts_and_errors() {
        let directory = std::env::temp_dir().join(format!("desvio75-fast-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let files = RecordingDirectory::new(&directory.join("settings.json"));
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut recorder = Recorder::new(kernels, files);
        let settings = RecorderSettings {
            audio: true,
            ..Default::default()
        };
        // These starts are in the same second or in two of them.
        for _ in 0..4 {
            recorder.start(STATION, &settings);
            assert!(recorder.audio.is_some());
        }
        // After an error, the next interval has a recording again.
        recorder.stop_audio();
        recorder.poll(&settings);
        assert!(recorder.is_missing(&settings));
        recorder.slot = Some(-1);
        recorder.poll(&settings);
        assert!(!recorder.is_missing(&settings));
        recorder.stop();
        wait(&mut recorder, &settings);
        assert!(recorder.is_missing(&settings));
        assert_eq!((recorder.files.len(), &recorder.error), (5, &None));
        fs::remove_dir_all(directory).unwrap();
    }

    fn decode_opus(path: &Path) -> Vec<[f32; 2]> {
        use opusic_c::{Channels, Decoder, SampleRate};
        let mut reader = ogg::PacketReader::new(File::open(path).unwrap());
        let head = reader.read_packet().unwrap().unwrap();
        assert!(head.data.starts_with(b"OpusHead"));
        let skip = usize::from(u16::from_le_bytes([head.data[10], head.data[11]]));
        let tags = reader.read_packet().unwrap().unwrap();
        assert!(tags.data.starts_with(b"OpusTags"));
        let mut decoder = Decoder::new(Channels::Stereo, SampleRate::Hz48000).unwrap();
        let mut frames = Vec::new();
        let mut end = 0;
        while let Some(packet) = reader.read_packet().unwrap() {
            let mut output = [0.0; 2 * PACKET_FRAMES];
            let count = decoder
                .decode_float_to_slice(&packet.data, &mut output, false)
                .unwrap();
            assert_eq!(count, PACKET_FRAMES);
            frames.extend_from_slice(output.as_chunks::<2>().0);
            end = packet.absgp_page();
        }
        assert_eq!(end, frames.len() as u64);
        frames.split_off(skip)
    }

    #[test]
    fn only_recordings_have_a_path() {
        let files = RecordingDirectory::new(Path::new("/data/settings.json"));
        assert!(files.path("2026-12-29_153000_104.5MHz.opus").is_some());
        assert!(
            files
                .path("2026-12-29_153000_104.5MHz_iq_-300kHz.cu8")
                .is_some()
        );
        for name in [
            "settings.json",
            "2026-12-29.json",
            "2026-12-29/../x.wav",
            "..",
            "2026-12-29\\x.wav",
        ] {
            assert!(files.path(name).is_none(), "{name}");
        }
    }

    #[test]
    fn only_old_audio_is_deleted() {
        let directory = std::env::temp_dir().join(format!("desvio75-old-{}", std::process::id()));
        let files = RecordingDirectory::new(&directory.join("settings.json"));
        fs::create_dir_all(&files.0).unwrap();
        let today = ZonedDateTime::now().date();
        for name in [
            "2020-01-01_000000_99.9MHz.opus".to_owned(),
            "2020-01-01_000000_99.9MHz_mpx_150kHz.wav".to_owned(),
            format!("{today}_000000_99.9MHz.flac"),
        ] {
            fs::write(files.0.join(name), "").unwrap();
        }
        files.delete_old_audio(10);
        let names: Vec<String> = files.list().into_iter().map(|file| file.name).collect();
        assert_eq!(names.len(), 2);
        assert!(names[1].ends_with(".wav"));
        fs::remove_dir_all(directory).unwrap();
    }
}
