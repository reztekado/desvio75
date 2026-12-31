//! The thread that receives and measures the signal.

use crate::audio::{AudioFormat, AudioPacket, AudioStatus, AudioStreamer};
use crate::display::{Display, Frame, Stream, View};
use crate::history::{LongHistory, Minute, Origin, Values};
use crate::inspection::{ActiveInspection, Entry, Plan, Progress, ReportFiles};
use crate::monitoring::{Monitoring, MonitoringSettings, MonitoringStatus, Update};
use crate::receiver::{ReceiverMeter, ReceiverReport, ReceiverTest, TestKind, TestResults};
use crate::recorder::{
    self, Progress as RecordingProgress, Recorder, RecorderSettings, RecorderStatus, Signal,
};
use crate::remote::{RemoteSettings, RemoteStatus};
use crate::settings::{Settings, SourceKind};
use crate::source::{Samples, Source, TunerSource, duration};
use crate::speaker::{self, Speaker};
use crate::speech;
use crate::storage::{Reading, Reference, Storage, StoredReading};
use crate::uecp::{Uecp, UecpSettings, UecpStatus};
use mpx_dsp::{FrontEndConfig, Kernels};
use mpx_input::{
    AdcMeter, CalibrationProgress, Error, InputStatus, LevelCalibrator, LevelPlan, Profile, TinySa,
    clock_error, sound_card,
};
use mpx_meter::{
    Analyzer, AnalyzerConfig, BlockSignals, ConditionMeter, Finding, IntervalMeter, MASK_SECONDS,
    MaskReport, Monitor, Report, SpeechNetworks, Surroundings, TestTone, TestToneMeter,
};
use mpx_rtlsdr::devices;
use mpx_scan::{Change, KnownStation, compare};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// Time between two updates of the display in seconds of the signal.
const UPDATE_TIME: f64 = 0.1;
/// Time between two results of a test signal in seconds.
const TONE_TIME: f64 = 0.5;
/// One hour with one point for each second.
const HISTORY_LEN: usize = 3600;
/// The estimate of the clock error uses the carrier offsets of 20 s, and needs 5 s.
const CLOCK_VALUES: usize = 200;
const MIN_CLOCK_VALUES: usize = 50;
/// Time until the next attempt to start the receiver after an error, if the program operates
/// without a user.
const RETRY_TIME: Duration = Duration::from_secs(10);

/// Request from the display.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    /// Uses new settings, and starts the source if it is not active.
    Settings {
        settings: Box<Settings>,
    },
    View {
        view: View,
    },
    Start,
    Stop,
    /// Starts all maximum values and statistics again.
    Reset,
    ResetMask,
    /// Sends the full state again, for a new display.
    Refresh,
    /// Starts or stops the audio output.
    Listen {
        on: bool,
    },
    /// Stores a value of the web page.
    Prefer {
        key: String,
        value: Value,
    },
    /// Stores the clock error of the receiver in ppm.
    ClockError {
        ppm: Option<f64>,
    },
    /// Starts the calibration of the input level.
    CalibrateLevel {
        plan: LevelPlan,
        /// The program controls a tinySA Basic. If this is false, the user sets the generator.
        #[serde(default)]
        with_tinysa: bool,
    },
    /// Measures. The user has set the generator to this level.
    GeneratorReady {
        level_dbm: f64,
    },
    CancelCalibration,
    /// Interrupts the measurements to test the receiver.
    TestReceiver {
        test: TestKind,
    },
    CancelTest,
    /// Stores the stations of the last scan. The next scans show the changes.
    StoreReference,
    DeleteReference,
    /// Starts the measurement of the USB connection again.
    ResetLink,
    DeleteLevelCalibration,
    /// Stores the settings of the remote access. The next start uses them.
    Remote {
        settings: RemoteSettings,
    },
    /// Starts an inspection of the station. It starts all statistics again.
    StartInspection {
        plan: Plan,
    },
    /// Makes the report before the end of the time.
    EndInspection,
    CancelInspection,
    DeleteReport {
        id: String,
    },
    /// Settings of the log and the alarms. `None` keeps the password of the email server.
    Monitoring {
        settings: Box<MonitoringSettings>,
        email_password: Option<String>,
    },
    /// Settings for sending the RDS data.
    Uecp {
        settings: UecpSettings,
    },
    /// Settings of the permanent audio recording.
    Recorder {
        settings: RecorderSettings,
    },
    StartRecording {
        signal: Signal,
        seconds: f64,
    },
    StopRecording {
        signal: Signal,
    },
    DeleteRecording {
        name: String,
    },
    /// Stores the last results for a comparison.
    StoreReading {
        name: String,
    },
    DeleteReading {
        index: usize,
    },
    /// Sends a test message by email, SNMP and syslog.
    TestAlarm,
    /// Looks for dongles and sound cards.
    FindDevices,
    /// The web server cannot read a request. The page then gets the error and the active settings.
    #[serde(skip)]
    Unknown {
        reason: String,
    },
    /// Gives the last 24 hours of the active station as JSON.
    #[serde(skip)]
    LongHistory {
        answer: tokio::sync::mpsc::Sender<String>,
    },
}

/// Message for the display.
#[derive(Clone)]
pub enum Message {
    Text(Arc<str>),
    Frame(Arc<Frame>),
    Audio(Arc<AudioPacket>),
}

/// Condition of the program.
#[derive(Clone, Debug, Serialize)]
struct State {
    version: String,
    /// Number of the last start of the measurements. Data from before it are not valid any more.
    session: u64,
    running: bool,
    /// True if the source came to its end. The last results are then still valid.
    is_finished: bool,
    listening: bool,
    error: Option<String>,
    /// File with the settings, and the reason if the program cannot write it.
    settings_file: String,
    settings_error: Option<String>,
    /// Reason if the speech meter is on, but cannot operate.
    speech_error: Option<String>,
    /// Available gains in dB.
    gains: Vec<f64>,
    /// Name of the profile of the last receiver.
    receiver: Option<String>,
    calibration: Option<CalibrationProgress>,
    /// Results of the last tests of the receiver, and the progress of the active one from 0 to 1.
    tests: TestResults,
    test_progress: Option<f64>,
    mask_seconds: f64,
    /// Reports of the inspections, with the newest one first.
    reports: Vec<Entry>,
    reports_directory: String,
    simd: Vec<(&'static str, String)>,
}

/// Results for the graphs, once in each second.
#[derive(Clone, Copy, Debug, Serialize)]
struct HistoryPoint {
    /// Seconds since the start of the source.
    time: f64,
    #[serde(flatten)]
    values: Values,
}

#[derive(Serialize)]
struct DeviceEntry {
    id: String,
    name: String,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Text<'a> {
    State {
        #[serde(flatten)]
        state: &'a State,
        settings: &'a Settings,
        view: &'a View,
        preferences: &'a Map<String, Value>,
        /// Calibration of the last receiver.
        profile: Option<&'a Profile>,
        remote: RemoteStatus<'a>,
        plan: &'a Plan,
        monitoring: MonitoringStatus<'a>,
        recorder: RecorderStatus<'a>,
        uecp: &'a UecpSettings,
        readings: &'a [StoredReading],
        /// Date of the reference for the scan, and the changes since then.
        reference_date: Option<&'a str>,
        changes: Vec<Change>,
    },
    Report {
        time: f64,
        /// Signal time since the start of the program. The audio packets use the same time.
        clock: f64,
        input: &'a InputStatus,
        mask: &'a MaskReport,
        /// `None` if nobody listens.
        audio: Option<AudioStatus>,
        /// Clock error in ppm, if the frequency of the station is exact.
        clock_error: Option<f64>,
        inspection: Option<Progress>,
        recordings: Vec<RecordingProgress>,
        uecp: UecpStatus,
        /// `None` if no display needs it.
        receiver: Option<&'a ReceiverReport>,
        #[serde(flatten)]
        report: &'a Report,
    },
    History {
        /// True if the points replace all points before them.
        full: bool,
        points: Vec<HistoryPoint>,
    },
    /// A new minute for the graphs of the last 24 hours. A page requests the minutes before it.
    Minute {
        point: &'a Minute,
    },
    /// Mean values of the last seconds.
    Reading {
        reading: &'a Reading,
    },
    Condition {
        findings: &'a [Finding],
    },
    Tone {
        #[serde(flatten)]
        tone: &'a TestTone,
    },
    /// New line of the log file.
    Log {
        line: &'a str,
    },
    Devices {
        dongles: Vec<DeviceEntry>,
        sound_cards: Vec<DeviceEntry>,
        audio_outputs: Vec<DeviceEntry>,
    },
    Error {
        message: String,
    },
}

/// Data that a display needs.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Needs {
    pub streams: HashSet<Stream>,
    pub audio: Option<AudioFormat>,
}

/// Needs of each display, with its number.
pub type Subscriptions = Arc<Mutex<HashMap<u64, Needs>>>;

pub struct Engine {
    kernels: Kernels,
    commands: Receiver<Command>,
    messages: broadcast::Sender<Message>,
    subscriptions: Subscriptions,
    storage: Storage,
    /// `None` until the speech meter is on for the first time.
    speech: Option<SpeechNetworks>,
    reports: ReportFiles,
    monitoring: Monitoring,
    recorder: Recorder,
    uecp: Uecp,
    /// Last complete reading of the active station.
    reading: Option<Reading>,
    findings: Vec<Finding>,
    /// Time of the next attempt to start after an error.
    retry: Option<Instant>,
    /// Station of the user, while the receiver is at one of the list. The settings have the active one.
    home_mhz: Option<f64>,
    state: State,
    active: Option<Active>,
    /// The source belongs to the calibration while it operates.
    calibration: Option<Calibration>,
    /// The source belongs to the test while it operates.
    test: Option<(TunerSource, ReceiverTest)>,
    speaker: Option<Speaker>,
    /// `None` if no browser plays the audio.
    streamer: Option<AudioStreamer>,
    history: VecDeque<HistoryPoint>,
    long_history: LongHistory,
    /// Signal time since the start of the program.
    clock: f64,
}

struct Calibration {
    source: TunerSource,
    calibrator: LevelCalibrator,
}

/// The source and its measurements.
struct Active {
    source: Source,
    analyzer: Analyzer,
    display: Display,
    monitor: Monitor,
    adc: AdcMeter,
    receiver: ReceiverMeter,
    time: f64,
    next_update: f64,
    next_history: f64,
    /// Offsets of the carrier in the last seconds.
    carrier_offsets: VecDeque<f64>,
    inspection: Option<ActiveInspection>,
    interval: IntervalMeter,
    /// Time of the last call of `interval`.
    interval_time: f64,
    condition: ConditionMeter,
    next_condition: f64,
    tone: TestToneMeter,
    next_tone: f64,
}

impl Active {
    fn new(
        source: Source,
        kernels: Kernels,
        settings: &Settings,
        view: View,
        speech: Option<SpeechNetworks>,
    ) -> Self {
        let clock_ppm = match &source {
            Source::Tuner(tuner) => tuner.ppm(),
            _ => 0.0,
        };
        let config = AnalyzerConfig {
            front_end: FrontEndConfig {
                carrier_offset: source.carrier_offset(),
                ..settings.front_end()
            },
            clock_ppm,
            speech,
            ..settings.analyzer()
        };
        Self {
            source,
            analyzer: Analyzer::new(kernels, &config),
            display: Display::new(kernels, view, settings.mask_detector, settings.deemphasis),
            monitor: Monitor::new(kernels, settings.monitor()),
            adc: AdcMeter::default(),
            receiver: ReceiverMeter::new(kernels),
            time: 0.0,
            next_update: 0.0,
            next_history: 1.0,
            carrier_offsets: VecDeque::with_capacity(CLOCK_VALUES),
            inspection: None,
            interval: IntervalMeter::default(),
            interval_time: 0.0,
            condition: ConditionMeter::default(),
            next_condition: 2.0,
            tone: TestToneMeter::default(),
            next_tone: 0.0,
        }
    }

    /// Processes the next samples. Gives false at the end of the source.
    fn step(
        &mut self,
        streams: &HashSet<Stream>,
        mut speaker: Option<&mut Speaker>,
        mut streamer: Option<&mut AudioStreamer>,
        recorder: &mut Recorder,
    ) -> Result<bool, Error> {
        let Some(samples) = self.source.read()? else {
            return Ok(false);
        };
        let start = Instant::now();
        let signal_time = duration(&samples);
        self.time += signal_time;
        let (display, monitor) = (&mut self.display, &mut self.monitor);
        if let Samples::Receiver(bytes) = &samples {
            self.adc.add(bytes);
            recorder.add_samples(bytes);
            display.add_receiver(bytes, streams);
            if let Some(inspection) = &mut self.inspection {
                inspection.meter().add_samples(bytes);
            }
            if streams.contains(&Stream::Receiver) {
                self.receiver.add(bytes);
            }
        }
        let has_tone = streams.contains(&Stream::Tone);
        let tone = &mut self.tone;
        let mut inspection = self.inspection.as_mut();
        if !has_tone {
            tone.clear();
        }
        let observe = |signals: BlockSignals| {
            display.add_block(signals, streams);
            recorder.add_block(&signals);
            if has_tone {
                tone.add_mpx(signals.mpx);
            }
            if let Some(inspection) = &mut inspection {
                inspection.meter().add_mpx(signals.mpx);
            }
            if speaker.is_none() && streamer.is_none() {
                return;
            }
            let rate = monitor.rate();
            let audio = monitor.process(&signals);
            if let Some(speaker) = &mut speaker {
                speaker.play(audio, rate);
            }
            if let Some(streamer) = &mut streamer {
                streamer.add(audio, rate);
            }
        };
        match &samples {
            Samples::Receiver(bytes) => {
                self.analyzer.process_u8_with(bytes, observe);
                self.display.add_mask(self.analyzer.wide());
                if has_tone {
                    self.tone.add_wide(self.analyzer.wide());
                }
            }
            Samples::Mpx(mpx) => self.analyzer.process_mpx_with(mpx, observe),
        }
        self.receiver.add_time(start.elapsed(), signal_time);
        Ok(true)
    }

    fn input_status(&mut self, report: &Report, settings: &Settings) -> InputStatus {
        let adc = std::mem::take(&mut self.adc);
        let mut status = InputStatus {
            converter_peak_dbfs: adc.peak_dbfs(),
            clipped_percent: adc.clipped_fraction() * 100.0,
            lost_seconds: self.source.lost_seconds(),
            ..Default::default()
        };
        if let Source::Tuner(tuner) = &self.source {
            status.gain = Some(tuner.gain);
            status.level = report.reflection.as_ref().and_then(|reflection| {
                tuner.profile.level.as_ref()?.input_level(
                    reflection.level_dbfs,
                    tuner.gain,
                    settings.frequency_mhz * 1e6,
                    settings.loss_db,
                )
            });
        }
        status
    }

    /// Clock error of the receiver in ppm, if the station has exactly its nominal frequency.
    fn clock_error(&mut self, report: &Report, settings: &Settings) -> Option<f64> {
        let Source::Tuner(tuner) = &self.source else {
            return None;
        };
        let has_carrier = report
            .reflection
            .as_ref()
            .is_some_and(|r| r.carrier_present);
        let Some(offset) = report.carrier_offset.filter(|_| has_carrier) else {
            self.carrier_offsets.clear();
            return None;
        };
        if self.carrier_offsets.len() == CLOCK_VALUES {
            self.carrier_offsets.pop_front();
        }
        self.carrier_offsets.push_back(offset);
        let count = self.carrier_offsets.len();
        let mean = self.carrier_offsets.iter().sum::<f64>() / count as f64;
        (count >= MIN_CLOCK_VALUES)
            .then(|| clock_error(tuner.ppm(), mean, settings.frequency_mhz * 1e6))
    }
}

impl Engine {
    pub fn new(
        kernels: Kernels,
        storage: Storage,
        commands: Receiver<Command>,
        messages: broadcast::Sender<Message>,
        subscriptions: Subscriptions,
        monitoring: Monitoring,
        recorder: Recorder,
    ) -> Self {
        let levels = kernels.levels().into_iter();
        let reports = ReportFiles::new(storage.path());
        Self {
            kernels,
            commands,
            messages,
            subscriptions,
            state: State {
                version: crate::version(),
                session: 0,
                running: false,
                is_finished: false,
                listening: false,
                error: None,
                settings_file: storage.path().display().to_string(),
                settings_error: None,
                speech_error: None,
                gains: Vec::new(),
                receiver: None,
                calibration: None,
                tests: TestResults::default(),
                test_progress: None,
                mask_seconds: MASK_SECONDS,
                reports: reports.list(),
                reports_directory: reports.directory().display().to_string(),
                simd: levels
                    .map(|(name, level)| (name, level.to_string()))
                    .collect(),
            },
            storage,
            speech: None,
            reports,
            monitoring,
            recorder,
            uecp: Uecp::default(),
            reading: None,
            findings: Vec::new(),
            retry: None,
            home_mhz: None,
            active: None,
            calibration: None,
            test: None,
            speaker: None,
            streamer: None,
            history: VecDeque::with_capacity(HISTORY_LEN),
            long_history: LongHistory::default(),
            clock: 0.0,
        }
    }

    /// Operates until the web server stops. The user starts the measurements.
    pub fn run(mut self) {
        self.uecp.start(&self.storage.contents.uecp);
        loop {
            self.check_storage();
            self.return_home();
            let recorder = &self.storage.contents.recorder;
            if self.monitoring.poll() | self.recorder.poll(recorder) {
                self.send_state();
            }
            let is_calibrating = self
                .calibration
                .as_ref()
                .is_some_and(|c| c.calibrator.is_active());
            let is_busy = self.active.is_some() || self.test.is_some() || is_calibrating;
            let command = if is_busy {
                match self.commands.try_recv() {
                    Ok(command) => Some(command),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => return,
                }
            } else {
                match self.commands.recv_timeout(Duration::from_secs(1)) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            if let Some(command) = command {
                self.execute(command);
                continue;
            }
            if is_calibrating {
                self.continue_calibration();
                continue;
            }
            if self.test.is_some() {
                self.continue_test();
                continue;
            }
            if self.retry.is_some_and(|time| time <= Instant::now()) {
                self.start();
                continue;
            }
            let (streams, formats) = self.needs();
            self.prepare_streamer(!formats.is_empty());
            if let Some(active) = &mut self.active {
                let start = active.time;
                match active.step(
                    &streams,
                    self.speaker.as_mut(),
                    self.streamer.as_mut(),
                    &mut self.recorder,
                ) {
                    Ok(true) => {
                        self.clock += active.time - start;
                        self.send_audio(&formats);
                        self.update(&streams);
                    }
                    Ok(false) => {
                        self.finish_inspection();
                        self.recorder.stop();
                        self.active = None;
                        self.state.running = false;
                        self.state.is_finished = true;
                        self.send_state();
                    }
                    Err(error) => self.stop(Some(error.to_string())),
                }
            }
        }
    }

    /// Data that at least one display needs.
    fn needs(&self) -> (HashSet<Stream>, HashSet<AudioFormat>) {
        let subscriptions = self.subscriptions.lock().unwrap_or_else(|e| e.into_inner());
        let needs = || subscriptions.values();
        (
            needs().flat_map(|n| n.streams.iter().copied()).collect(),
            needs().filter_map(|n| n.audio).collect(),
        )
    }

    fn prepare_streamer(&mut self, is_necessary: bool) {
        if is_necessary == self.streamer.is_some() {
            return;
        }
        self.streamer = is_necessary
            .then(|| AudioStreamer::new(self.storage.contents.settings.audio.full_scale_khz * 1e3));
        if is_necessary && self.speaker.is_none() {
            self.restart_monitor();
        }
    }

    /// The monitor must start again if it did not operate, or with new settings.
    fn restart_monitor(&mut self) {
        if let Some(active) = &mut self.active {
            active.monitor = Monitor::new(self.kernels, self.storage.contents.settings.monitor());
        }
    }

    fn send_audio(&mut self, formats: &HashSet<AudioFormat>) {
        let Some(streamer) = &mut self.streamer else {
            return;
        };
        match streamer.take_packets(formats, self.clock) {
            Ok(packets) => {
                for packet in packets {
                    let _ = self.messages.send(Message::Audio(Arc::new(packet)));
                }
            }
            Err(error) => self.reject(&error),
        }
    }

    /// Sends a message. Without a display, there is no receiver, which is not an error.
    fn send(&self, text: &Text) {
        if let Ok(json) = serde_json::to_string(text) {
            let _ = self.messages.send(Message::Text(json.into()));
        }
    }

    fn send_state(&self) {
        let contents = &self.storage.contents;
        let name = self.state.receiver.as_ref();
        self.send(&Text::State {
            state: &self.state,
            settings: &contents.settings,
            view: &contents.view,
            preferences: &contents.preferences,
            profile: name.and_then(|name| contents.receivers.get(name)),
            remote: contents.remote.status(),
            plan: &contents.inspection,
            monitoring: self.monitoring.status(&contents.monitoring),
            recorder: self.recorder.status(&contents.recorder),
            uecp: &contents.uecp,
            readings: &contents.readings,
            reference_date: contents.reference.as_ref().map(|r| r.date.as_str()),
            changes: self.changes(),
        });
    }

    /// Differences between the last complete scan and the reference.
    fn changes(&self) -> Vec<Change> {
        let scan = self.state.tests.scan.as_ref().filter(|s| s.is_complete);
        let reference = self.storage.contents.reference.as_ref();
        scan.zip(reference).map_or(Vec::new(), |(scan, reference)| {
            let range = (scan.start_mhz, scan.stop_mhz);
            compare(&reference.stations, &scan.stations, range)
        })
    }

    fn store_reference(&mut self) -> Result<(), Error> {
        let scan = self.state.tests.scan.as_ref().filter(|s| s.is_complete);
        let scan = scan.ok_or("There is no complete scan.")?;
        let real = |s: &&mpx_scan::Station| s.is_receiver_product != Some(true);
        let stations = scan.stations.iter().filter(real);
        self.storage.contents.reference = Some(Reference {
            date: today(),
            stations: stations.map(KnownStation::from).collect(),
        });
        Ok(())
    }

    /// The error comes last, because a new state removes the message of an old error.
    fn reject(&self, error: &Error) {
        self.send_state();
        let message = error.to_string();
        self.send(&Text::Error { message });
    }

    /// Tells the display if the program cannot write the settings.
    fn check_storage(&mut self) {
        if let Some(result) = self.storage.result() {
            let error = result.err();
            if error != self.state.settings_error {
                self.state.settings_error = error;
                self.send_state();
            }
        }
    }

    /// Writes the settings file. It gets the station of the user, and not the one of the list.
    fn save(&mut self) {
        let active = self.storage.contents.settings.frequency_mhz;
        self.storage.contents.settings.frequency_mhz = self.home_mhz.unwrap_or(active);
        let result = self.storage.save();
        self.storage.contents.settings.frequency_mhz = active;
        if let Err(error) = result {
            self.reject(&error);
        }
    }

    fn start(&mut self) {
        // A dongle must be closed before it can be opened again.
        self.active = None;
        self.end_calibration();
        self.end_test();
        self.state.error = None;
        self.retry = None;
        let contents = &self.storage.contents;
        match Source::open(&contents.settings, &contents.receivers) {
            Ok(source) => self.activate(source),
            Err(error) => self.stop(Some(error.to_string())),
        }
    }

    fn activate(&mut self, source: Source) {
        if let Source::Tuner(tuner) = &source {
            self.state.gains = tuner.gains().to_vec();
            self.state.receiver = Some(tuner.name.clone());
        }
        self.state.running = true;
        self.state.is_finished = false;
        self.state.session += 1;
        let contents = &self.storage.contents;
        let frequency = contents.settings.frequency_mhz;
        self.monitoring
            .start(&contents.monitoring.settings, frequency);
        self.start_recorder();
        self.reading = None;
        self.findings.clear();
        let speech = self.speech_networks();
        // The audio of the last station must not continue.
        self.streamer = None;
        self.active = Some(Active::new(
            source,
            self.kernels,
            &self.storage.contents.settings,
            self.storage.contents.view,
            speech,
        ));
        self.history.clear();
        self.send_state();
        // The page must remove the problems of the last station.
        self.send_findings();
        self.send_history();
    }

    /// Networks for the speech meter, if it is on.
    fn speech_networks(&mut self) -> Option<SpeechNetworks> {
        self.state.speech_error = None;
        if !self.storage.contents.settings.speech {
            return None;
        }
        if self.speech.is_none() {
            match speech::read_networks() {
                Ok(networks) => self.speech = Some(networks),
                Err(error) => self.state.speech_error = Some(error.to_string()),
            }
        }
        self.speech.clone()
    }

    fn origin(&self) -> Origin {
        Origin::new(&self.storage.contents.settings)
    }

    fn stop(&mut self, error: Option<String>) {
        self.active = None;
        self.recorder.stop();
        self.end_calibration();
        self.end_test();
        self.state.running = false;
        self.state.is_finished = false;
        let contents = &self.storage.contents;
        let settings = &contents.monitoring.settings;
        // Without an error, the user stopped the program.
        self.retry = None;
        if let Some(error) = &error
            && settings.is_on()
        {
            self.retry = Some(Instant::now() + RETRY_TIME);
            let frequency = contents.settings.frequency_mhz;
            self.monitoring
                .set_receiver(settings, frequency, Some(error));
        }
        self.state.error = error;
        self.send_state();
    }

    fn send_history(&self) {
        self.send(&Text::History {
            full: true,
            points: self.history.iter().copied().collect(),
        });
    }

    fn send_findings(&self) {
        self.send(&Text::Condition {
            findings: &self.findings,
        });
    }

    fn execute(&mut self, command: Command) {
        match command {
            Command::Settings { settings } => self.change_settings(*settings),
            Command::View { view } => match view.check() {
                Ok(()) => {
                    self.storage.contents.view = view;
                    if let Some(active) = &mut self.active {
                        active.display.set_view(view);
                    }
                    self.save();
                    self.send_state();
                }
                Err(error) => self.reject(&error),
            },
            Command::Start => self.start(),
            Command::Stop => self.stop(None),
            Command::Reset | Command::ResetMask | Command::TestReceiver { .. }
                if self.has_inspection() =>
            {
                self.reject(&"First, cancel the inspection.".into());
            }
            Command::Reset => {
                if let Some(active) = &mut self.active {
                    active.analyzer.reset_statistics();
                }
            }
            Command::ResetMask => {
                if let Some(active) = &mut self.active {
                    active.display.reset_mask();
                }
            }
            Command::Refresh => {
                self.send_state();
                self.send_history();
                self.send_findings();
                if let Some(reading) = &self.reading {
                    self.send(&Text::Reading { reading });
                }
            }
            Command::Listen { on } => self.listen(on),
            Command::Prefer { key, value } => {
                self.storage.contents.preferences.insert(key, value);
                self.save();
            }
            Command::ClockError { ppm } => {
                self.change_profile(|profile| profile.ppm = ppm);
            }
            Command::CalibrateLevel { plan, with_tinysa } => {
                // Without the tinySA, the measurements continue.
                match with_tinysa.then(TinySa::open).transpose() {
                    Ok(tinysa) => {
                        if let Err(error) = self.start_calibration(plan, tinysa) {
                            self.stop(Some(error.to_string()));
                        }
                    }
                    Err(error) => self.reject(&error),
                }
            }
            Command::GeneratorReady { level_dbm } => {
                let calibrator = self.calibration.as_mut().map(|c| &mut c.calibrator);
                match calibrator.map(|c| c.begin(level_dbm)) {
                    Some(Err(error)) => self.reject(&error),
                    _ => self.show_calibration(),
                }
            }
            Command::CancelCalibration => {
                if self.calibration.is_some() {
                    self.start();
                }
            }
            Command::TestReceiver { test } => {
                if let Err(error) = self.start_test(test) {
                    self.reject(&error);
                }
            }
            Command::CancelTest => {
                if self.test.is_some() {
                    self.start();
                }
            }
            Command::StoreReference => match self.store_reference() {
                Ok(()) => {
                    self.save();
                    self.send_state();
                }
                Err(error) => self.reject(&error),
            },
            Command::DeleteReference => {
                self.storage.contents.reference = None;
                self.save();
                self.send_state();
            }
            Command::ResetLink => {
                if let Some(Source::Tuner(source)) = self.active.as_mut().map(|a| &mut a.source) {
                    source.tuner.reset_link();
                }
            }
            Command::DeleteLevelCalibration => self.change_profile(|profile| profile.level = None),
            Command::Remote { settings } => match self.storage.contents.remote.change(settings) {
                Ok(()) => {
                    self.save();
                    self.send_state();
                }
                Err(error) => self.reject(&error),
            },
            Command::StartInspection { plan } => match self.start_inspection(plan) {
                Ok(()) => self.send_state(),
                Err(error) => self.reject(&error),
            },
            Command::EndInspection => self.finish_inspection(),
            Command::CancelInspection => {
                if let Some(active) = &mut self.active {
                    active.inspection = None;
                }
            }
            Command::DeleteReport { id } => {
                let result = self.reports.delete(&id);
                self.state.reports = self.reports.list();
                match result {
                    Ok(()) => self.send_state(),
                    Err(error) => self.reject(&error),
                }
            }
            Command::Monitoring {
                settings,
                email_password,
            } => {
                let storage = &mut self.storage.contents.monitoring;
                match storage.change(*settings, email_password) {
                    Ok(()) => self.change_monitoring(),
                    Err(error) => self.reject(&error),
                }
            }
            Command::Uecp { settings } => match settings.check() {
                Ok(()) => {
                    self.uecp.start(&settings);
                    self.storage.contents.uecp = settings;
                    self.save();
                    self.send_state();
                }
                Err(error) => self.reject(&error),
            },
            Command::Recorder { settings } => match settings.check() {
                Ok(()) => {
                    self.storage.contents.recorder = settings;
                    self.save();
                    self.start_recorder();
                    self.send_state();
                }
                Err(error) => self.reject(&error),
            },
            Command::StartRecording { signal, seconds } => {
                let source = self.active.as_ref().map(|active| &active.source);
                let has_samples =
                    matches!(source, Some(Source::Tuner(_) | Source::SampleFile { .. }));
                let result = if signal == Signal::Iq && !has_samples {
                    Err("This source has no receiver samples.".into())
                } else {
                    self.recorder.start_signal(signal, seconds)
                };
                if let Err(error) = result {
                    self.reject(&error);
                }
            }
            Command::StopRecording { signal } => self.recorder.stop_signal(signal),
            Command::DeleteRecording { name } => {
                if let Err(error) = self.recorder.delete(&name) {
                    self.reject(&error);
                }
            }
            Command::StoreReading { name } => match self.store_reading(name) {
                Ok(()) => {
                    self.save();
                    self.send_state();
                }
                Err(error) => self.reject(&error),
            },
            Command::DeleteReading { index } => {
                let readings = &mut self.storage.contents.readings;
                if index < readings.len() {
                    readings.remove(index);
                    self.save();
                }
                self.send_state();
            }
            Command::TestAlarm => {
                let contents = &self.storage.contents;
                let frequency = contents.settings.frequency_mhz;
                self.monitoring
                    .send_test(&contents.monitoring.settings, frequency);
            }
            Command::FindDevices => self.send_devices(),
            Command::Unknown { reason } => self.reject(&reason.into()),
            Command::LongHistory { answer } => {
                let minutes = self.long_history.of(&self.origin());
                if let Ok(text) = serde_json::to_string(&minutes) {
                    // The page can be closed now.
                    let _ = answer.try_send(text);
                }
            }
        }
    }

    /// Settings of the audio recording for the present condition. With a change between stations,
    /// there is no audio recording, because it would make a very large number of files.
    fn recorder_settings(&self) -> RecorderSettings {
        let contents = &self.storage.contents;
        let monitoring = &contents.monitoring.settings;
        let is_moving = monitoring.is_rotating();
        let is_file = contents.settings.source == SourceKind::File;
        RecorderSettings {
            audio: contents.recorder.audio && !is_moving && !is_file && self.state.running,
            ..contents.recorder.clone()
        }
    }

    /// Ends all recordings, and starts the audio recording if it is on.
    fn start_recorder(&mut self) {
        let settings = self.recorder_settings();
        let contents = &self.storage.contents;
        let station = recorder::Station {
            frequency_mhz: contents.settings.frequency_mhz,
            offset_khz: contents.settings.offset_khz,
            deemphasis: contents.settings.deemphasis,
            full_scale: contents.settings.audio.full_scale_khz * 1e3,
        };
        self.recorder.start(station, &settings);
    }

    fn store_reading(&mut self, name: String) -> Result<(), Error> {
        const MAX_READINGS: usize = 20;
        let reading = self.reading.clone().ok_or("Wait for the first results.")?;
        let readings = &mut self.storage.contents.readings;
        if readings.len() >= MAX_READINGS {
            return Err(format!("{MAX_READINGS} stored results are the maximum.").into());
        }
        if name.chars().count() > 100 {
            return Err("The name is too long.".into());
        }
        let time = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S");
        readings.push(StoredReading {
            name,
            time: time.to_string(),
            reading,
        });
        Ok(())
    }

    fn send_tone(&mut self, report: &Report) {
        let Some(active) = &mut self.active else {
            return;
        };
        if active.time < active.next_tone {
            return;
        }
        active.next_tone = active.time + TONE_TIME;
        let offset = report.carrier_offset.unwrap_or(0.0);
        if let Some(tone) = &active.tone.report(offset) {
            self.send(&Text::Tone { tone });
        }
    }

    /// Gives the mean values of some seconds, and the summary of the condition.
    fn update_condition(&mut self, report: &Report, input: &InputStatus) {
        const READING_SECONDS: f64 = 5.0;
        let settings = &self.storage.contents.settings;
        let Some(active) = &mut self.active else {
            return;
        };
        let seconds = active.time - std::mem::replace(&mut active.interval_time, active.time);
        if report.rds.synchronized {
            let data = &report.rds.data;
            self.uecp.update(&self.storage.contents.uecp, data, seconds);
        }
        active.interval.update(report, seconds);
        if active.interval.seconds() >= READING_SECONDS {
            self.reading = Some(Reading {
                frequency_mhz: settings.frequency_mhz,
                gain: input.gain,
                dbuv: input.level.as_ref().map(|level| level.dbuv),
                report: active.interval.take(),
            });
        }
        let is_new_reading = active.interval.seconds() == 0.0;
        let mut findings = None;
        if active.time >= active.next_condition {
            active.next_condition += 1.0;
            let around = Surroundings {
                converter_peak_dbfs: input.converter_peak_dbfs,
                clipped_percent: input.clipped_percent,
                power_limit_db: settings.power_limit_db,
            };
            findings = Some(active.condition.update(report, &around));
        }
        if let Some(reading) = self.reading.as_ref().filter(|_| is_new_reading) {
            self.send(&Text::Reading { reading });
        }
        if let Some(findings) = findings.filter(|findings| *findings != self.findings) {
            self.findings = findings;
            self.send_findings();
        }
    }

    fn change_monitoring(&mut self) {
        let contents = &self.storage.contents;
        self.monitoring.change(&contents.monitoring);
        self.save();
        if self.return_home() {
            return;
        }
        let settings = &self.storage.contents.monitoring.settings;
        let next = settings.next_frequency(self.storage.contents.settings.frequency_mhz);
        match next {
            Some(frequency) if self.can_rotate() => self.rotate(frequency),
            _ => {
                if self.recorder.is_missing(&self.recorder_settings()) {
                    self.start_recorder();
                }
                self.send_state();
            }
        }
    }

    /// The receiver can change to a different station now.
    fn can_rotate(&self) -> bool {
        self.active.as_ref().is_some_and(|active| {
            matches!(active.source, Source::Tuner(_)) && active.inspection.is_none()
        })
    }

    /// Goes back to the station of the user after the end of the changes between stations, as soon as this
    /// is possible. Gives true if the station is different now.
    fn return_home(&mut self) -> bool {
        let contents = &mut self.storage.contents;
        if self.home_mhz.is_none() || contents.monitoring.settings.is_rotating() {
            return false;
        }
        if self.can_rotate() {
            if let Some(home) = self.home_mhz.take() {
                self.change_station(home);
            }
            return true;
        }
        // During an inspection, a test or a calibration, the receiver must stay.
        let is_free = self.active.is_none() && self.test.is_none() && self.calibration.is_none();
        let settings = &mut self.storage.contents.settings;
        if !is_free || !matches!(settings.source, SourceKind::RtlSdr | SourceKind::Simulator) {
            return false;
        }
        if let Some(home) = self.home_mhz.take() {
            settings.frequency_mhz = home;
        }
        self.send_state();
        true
    }

    /// Changes to a station of the list. This does not change the file with the settings.
    fn rotate(&mut self, frequency_mhz: f64) {
        let now = self.storage.contents.settings.frequency_mhz;
        self.home_mhz.get_or_insert(now);
        self.change_station(frequency_mhz);
    }

    fn change_station(&mut self, frequency_mhz: f64) {
        self.storage.contents.settings.frequency_mhz = frequency_mhz;
        if let Some(Source::Tuner(tuner)) = self.active.take().map(|active| active.source) {
            self.tune(tuner);
        }
    }

    fn has_inspection(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.inspection.is_some())
    }

    fn start_inspection(&mut self, plan: Plan) -> Result<(), Error> {
        plan.check()?;
        let Some(active) = &mut self.active else {
            return Err("Start a receiver first.".into());
        };
        active.analyzer.reset_statistics();
        active.display.reset_mask();
        let station = active.source.carrier_offset();
        active.inspection = Some(ActiveInspection::new(plan.clone(), station));
        self.storage.contents.inspection = plan;
        self.save();
        Ok(())
    }

    /// Makes and stores the report of the active inspection.
    fn finish_inspection(&mut self) {
        let Some(active) = &mut self.active else {
            return;
        };
        let Some(inspection) = active.inspection.take() else {
            return;
        };
        let is_calibrated =
            matches!(&active.source, Source::Tuner(tuner) if tuner.profile.ppm.is_some());
        let document = inspection.finish(
            &active.analyzer.report(),
            &active.display.mask_report(),
            &self.storage.contents.settings,
            is_calibrated,
        );
        let result = document.and_then(|document| self.reports.save(&document));
        self.state.reports = self.reports.list();
        match result {
            Ok(()) => self.send_state(),
            Err(error) => self.reject(&error),
        }
    }

    fn listen(&mut self, on: bool) {
        self.speaker = None;
        let mut error = None;
        if on {
            if self.streamer.is_none() {
                self.restart_monitor();
            }
            let audio = &self.storage.contents.settings.audio;
            let full_scale = audio.full_scale_khz * 1e3;
            match Speaker::open(audio.output.as_deref(), audio.volume, full_scale) {
                Ok(speaker) => self.speaker = Some(speaker),
                Err(reason) => error = Some(format!("Audio output: {reason}")),
            }
        }
        self.state.listening = self.speaker.is_some();
        self.send_state();
        if let Some(message) = error {
            self.send(&Text::Error { message });
        }
    }

    fn change_settings(&mut self, settings: Settings) {
        if let Err(error) = settings.check() {
            // The display must show the settings that are active.
            self.reject(&error);
            return;
        }
        let new_output = settings.audio.output.clone();
        let old = std::mem::replace(&mut self.storage.contents.settings, settings);
        let contents = &self.storage.contents;
        // A new selection of the user replaces the station before the changes between stations.
        if !contents.monitoring.settings.is_rotating()
            && old.frequency_mhz != contents.settings.frequency_mhz
        {
            self.home_mhz = None;
        }
        self.save();
        self.apply_settings(&old);
        // The messages of errors come last.
        if self.state.listening && old.audio.output != new_output {
            self.listen(true);
        }
    }

    /// Changes and stores the calibration of the receiver, and uses it immediately.
    fn change_profile(&mut self, change: impl FnOnce(&mut Profile)) {
        let Some(name) = &self.state.receiver else {
            self.reject(&"Start a receiver first.".into());
            return;
        };
        let receivers = &mut self.storage.contents.receivers;
        let mut profile = receivers.get(name).cloned().unwrap_or_default();
        change(&mut profile);
        if let Err(error) = profile.check() {
            self.reject(&error);
            return;
        }
        receivers.insert(name.clone(), profile.clone());
        self.save();
        match self.active.take().map(|active| active.source) {
            Some(Source::Tuner(mut tuner)) => {
                tuner.profile = profile;
                self.tune(tuner);
            }
            Some(source) => self.activate(source),
            None => self.send_state(),
        }
    }

    /// Uses the settings for an open receiver, and starts the measurements again.
    fn tune(&mut self, mut tuner: TunerSource) {
        match tuner.tune(&self.storage.contents.settings) {
            Ok(()) => self.activate(Source::Tuner(tuner)),
            Err(error) => self.stop(Some(error.to_string())),
        }
    }

    /// Stops the measurements, and uses the receiver for the calibration.
    fn start_calibration(&mut self, plan: LevelPlan, tinysa: Option<TinySa>) -> Result<(), Error> {
        // Open the receiver again, thus the calibration can also start after a stop.
        self.stop(None);
        let contents = &self.storage.contents;
        let source = Source::open(&contents.settings, &contents.receivers)?;
        let Source::Tuner(source) = source else {
            return Err("The calibration is only possible with a receiver.".into());
        };
        let front_end = FrontEndConfig {
            // The tone must have a distance to the DC error in the center.
            carrier_offset: FrontEndConfig::default().carrier_offset,
            ..contents.settings.front_end()
        };
        let mut calibrator = LevelCalibrator::new(plan, front_end, source.gains())?;
        if let Some(tinysa) = tinysa {
            calibrator = calibrator.with_generator(Box::new(tinysa));
        }
        self.state.receiver = Some(source.name.clone());
        self.calibration = Some(Calibration { source, calibrator });
        self.show_calibration();
        Ok(())
    }

    fn show_calibration(&mut self) {
        let calibration = self.calibration.as_ref();
        self.state.calibration = calibration.map(|c| c.calibrator.progress().clone());
        self.send_state();
    }

    fn end_calibration(&mut self) {
        self.calibration = None;
        self.state.calibration = None;
    }

    /// Makes one reading, thus the program can react to commands between the readings.
    fn continue_calibration(&mut self) {
        let Some(Calibration { source, calibrator }) = &mut self.calibration else {
            return;
        };
        if let Err(error) = calibrator.advance(source.tuner.as_mut(), &self.kernels) {
            self.stop(Some(error.to_string()));
            return;
        }
        if let Some(level) = calibrator.result(today()) {
            // The start uses the new calibration.
            self.change_profile(|profile| profile.level = Some(level));
            self.start();
        } else {
            self.show_calibration();
        }
    }

    /// Interrupts the measurements, and uses the receiver for the test.
    fn start_test(&mut self, kind: TestKind) -> Result<(), Error> {
        let source = match self.active.take() {
            Some(active) => match active.source {
                Source::Tuner(source) => source,
                other => {
                    self.activate(other);
                    return Err("This test is only possible with a dongle or the simulator.".into());
                }
            },
            None => return Err("Start a receiver first.".into()),
        };
        let settings = &self.storage.contents.settings;
        let test = match ReceiverTest::new(kind, self.kernels, &source, settings) {
            Ok(test) => test,
            Err(error) => {
                self.activate(Source::Tuner(source));
                return Err(error);
            }
        };
        self.test = Some((source, test));
        self.state.running = false;
        self.state.test_progress = Some(0.0);
        self.send_state();
        Ok(())
    }

    fn end_test(&mut self) {
        self.test = None;
        self.state.test_progress = None;
    }

    /// Does one part of the test, thus the program can react to commands between the parts.
    fn continue_test(&mut self) {
        /// The display does not need each small step.
        const PROGRESS_STEP: f64 = 0.03;
        let Some((source, test)) = &mut self.test else {
            return;
        };
        match test.advance(source.tuner.as_mut(), &mut self.state.tests) {
            Ok(false) => {
                let progress = test.progress();
                if progress >= self.state.test_progress.unwrap_or(0.0) + PROGRESS_STEP {
                    self.state.test_progress = Some(progress);
                    self.send_state();
                }
            }
            Ok(true) => {
                let source = self.test.take().map(|(source, _)| source);
                self.end_test();
                if let Some(source) = source {
                    self.tune(source);
                }
            }
            Err(error) => self.stop(Some(error.to_string())),
        }
    }

    fn apply_settings(&mut self, old: &Settings) {
        let new = &self.storage.contents.settings;
        if let Some(speaker) = &mut self.speaker {
            speaker.set_full_scale(new.audio.full_scale_khz * 1e3);
            speaker.set_volume(new.audio.volume);
        }
        if let Some(streamer) = &mut self.streamer {
            let full_scale = new.audio.full_scale_khz * 1e3;
            streamer.converter().set_full_scale(full_scale);
        }
        // "Apply" without a change starts the measurements again.
        if old != new && old.measures_the_same_as(new) {
            let changes_monitor = old.monitor() != new.monitor();
            if changes_monitor {
                self.restart_monitor();
            }
            self.send_state();
            return;
        }
        // It is not necessary to open the dongle again if only its settings are different.
        let same_source = old.source == new.source
            && old.device == new.device
            && old.profile == new.profile
            && old.bias_tee == new.bias_tee;
        match self.active.take().map(|active| active.source) {
            Some(Source::Tuner(tuner)) if same_source => {
                let changes_tuner = old.frequency_mhz != new.frequency_mhz
                    || old.offset_khz != new.offset_khz
                    || old.gain != new.gain;
                if changes_tuner {
                    self.tune(tuner);
                } else {
                    self.activate(Source::Tuner(tuner));
                }
            }
            source => {
                drop(source);
                self.start();
            }
        }
    }

    fn send_devices(&self) {
        let dongles = devices()
            .into_iter()
            .map(|info| DeviceEntry {
                name: format!("{} {} ({})", info.manufacturer, info.product, info.serial),
                id: info.serial,
            })
            .collect();
        // A computer without a sound card is not an error.
        let entries = |list: Result<Vec<(String, String)>, Error>| {
            let list = list.unwrap_or_default().into_iter();
            list.map(|(id, name)| DeviceEntry { id, name }).collect()
        };
        self.send(&Text::Devices {
            dongles,
            sound_cards: entries(sound_card::inputs()),
            audio_outputs: entries(speaker::outputs()),
        });
    }

    /// Sends the results if it is time.
    fn update(&mut self, streams: &HashSet<Stream>) {
        let Some(active) = &mut self.active else {
            return;
        };
        if active.time < active.next_update {
            return;
        }
        active.next_update = active.time + UPDATE_TIME;
        let audio_failed = self.speaker.as_ref().is_some_and(Speaker::has_failed);
        let audio = match (&mut self.speaker, &mut self.streamer) {
            (Some(speaker), _) => Some(speaker.take_status()),
            // The browser changes the volume.
            (None, Some(streamer)) => Some(streamer.converter().take_status(1.0)),
            (None, None) => None,
        };
        let report = active.analyzer.report();
        let settings = &self.storage.contents.settings;
        let input = active.input_status(&report, settings);
        let clock_error = active.clock_error(&report, settings);
        let mask = active.display.mask_report();
        let mut is_complete = false;
        let inspection = active.inspection.as_mut().map(|inspection| {
            let meter = inspection.meter();
            meter.update(&report, input.clipped_percent, input.lost_seconds);
            is_complete = inspection.is_complete(&report);
            inspection.progress(&report)
        });
        let carrier_offset = active.source.carrier_offset();
        let mut frames = active.display.frames(carrier_offset, streams);
        let link = match &active.source {
            Source::Tuner(source) => source.tuner.link(),
            _ => None,
        };
        if streams.contains(&Stream::Receiver) {
            frames.extend(active.receiver.update(carrier_offset, link));
        }
        let time = active.time;

        let point = (time >= active.next_history && report.carrier_offset.is_some()).then(|| {
            active.next_history = time + 1.0;
            HistoryPoint {
                time,
                values: Values {
                    positive: report.deviation.positive,
                    negative: report.deviation.negative,
                    pilot: report.pilot.deviation,
                    rds: report.rds.deviation,
                    power: report.power.one_second,
                    power_60s: report.power.sixty_seconds,
                    loudness: report.loudness.short_term,
                },
            }
        });
        for frame in frames {
            let _ = self.messages.send(Message::Frame(Arc::new(frame)));
        }
        let receiver = self
            .active
            .as_ref()
            .filter(|_| streams.contains(&Stream::Receiver))
            .and_then(|active| active.receiver.report());
        self.send(&Text::Report {
            time,
            clock: self.clock,
            input: &input,
            mask: &mask,
            audio,
            clock_error,
            inspection,
            recordings: self.recorder.progress(),
            uecp: self.uecp.status(),
            receiver,
            report: &report,
        });
        if is_complete {
            self.finish_inspection();
        }
        self.update_condition(&report, &input);
        if streams.contains(&Stream::Tone) {
            self.send_tone(&report);
        }
        let can_rotate = self.can_rotate();
        let contents = &self.storage.contents;
        let outcome = self.monitoring.update(
            &contents.monitoring.settings,
            &Update {
                time,
                frequency_mhz: contents.settings.frequency_mhz,
                power_limit_db: contents.settings.power_limit_db,
                report: &report,
                input: &input,
                can_rotate,
            },
        );
        if outcome.is_changed {
            self.send_state();
        }
        if let Some(line) = &outcome.line {
            self.send(&Text::Log { line });
        }
        if audio_failed {
            self.listen(false);
            let message = "The audio output does not operate any more.".to_owned();
            self.send(&Text::Error { message });
        }
        if let Some(point) = point {
            if self.history.len() == HISTORY_LEN {
                self.history.pop_front();
            }
            self.history.push_back(point);
            self.send(&Text::History {
                full: false,
                points: vec![point],
            });
            let now = jiff::Timestamp::now().as_second();
            let origin = self.origin();
            if let Some(minute) = self.long_history.add(now, &origin, point.values) {
                self.send(&Text::Minute { point: &minute });
            }
        }
        if let Some(frequency) = outcome.next {
            self.rotate(frequency);
        }
    }
}

/// Local date.
fn today() -> String {
    jiff::ZonedDateTime::now().date().to_string()
}
