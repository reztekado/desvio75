//! The thread that receives and measures the signal.

use crate::display::{Display, Frame, Stream, View};
use crate::settings::Settings;
use crate::source::{Samples, Source, duration};
use crate::speaker::{self, AudioStatus, Speaker};
use mpx_dsp::Kernels;
use mpx_input::{AdcMeter, Error, InputStatus, sound_card};
use mpx_meter::{
    Analyzer, AnalyzerConfig, BlockSignals, MASK_SECONDS, MaskReport, Monitor, Report,
};
use mpx_rtlsdr::devices;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

/// Time between two updates of the display in seconds of the signal.
const UPDATE_TIME: f64 = 0.1;
/// One hour with one point for each second.
const HISTORY_LEN: usize = 3600;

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
    /// From 0 to 1.
    Volume {
        volume: f64,
    },
    /// Looks for dongles and sound cards.
    FindDevices,
}

/// Message for the display.
#[derive(Clone)]
pub enum Message {
    Text(Arc<str>),
    Frame(Arc<Frame>),
}

/// Condition of the program.
#[derive(Clone, Debug, Serialize)]
struct State {
    running: bool,
    listening: bool,
    volume: f64,
    error: Option<String>,
    settings: Settings,
    view: View,
    /// Available gains in dB.
    gains: Vec<f64>,
    is_calibrated: bool,
    mask_seconds: f64,
    simd: Vec<(&'static str, String)>,
}

/// Results for the graphs, once in each second.
#[derive(Clone, Copy, Debug, Serialize)]
struct HistoryPoint {
    /// Seconds since the start of the source.
    time: f64,
    positive: f64,
    negative: f64,
    pilot: f64,
    rds: f64,
    power: Option<f64>,
    power_60s: Option<f64>,
    level: Option<f64>,
    loudness: Option<f64>,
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
    },
    Report {
        time: f64,
        input: &'a InputStatus,
        mask: &'a MaskReport,
        /// `None` without an audio output.
        audio: Option<AudioStatus>,
        #[serde(flatten)]
        report: &'a Report,
    },
    History {
        /// True if the points replace all points before them.
        full: bool,
        points: Vec<HistoryPoint>,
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

/// Streams that at least one display needs.
pub type Subscriptions = Arc<Mutex<Vec<(u64, HashSet<Stream>)>>>;

pub struct Engine {
    kernels: Kernels,
    commands: Receiver<Command>,
    messages: broadcast::Sender<Message>,
    subscriptions: Subscriptions,
    state: State,
    active: Option<Active>,
    speaker: Option<Speaker>,
    history: VecDeque<HistoryPoint>,
}

/// The source and its measurements.
struct Active {
    source: Source,
    analyzer: Analyzer,
    display: Display,
    monitor: Monitor,
    adc: AdcMeter,
    time: f64,
    next_update: f64,
    next_history: f64,
}

impl Active {
    fn new(source: Source, kernels: Kernels, settings: &Settings, view: View) -> Self {
        let mut config = settings.analyzer();
        if let Source::Tuner(tuner) = &source {
            config = AnalyzerConfig {
                front_end: tuner.front_end(settings),
                clock_ppm: tuner.profile.ppm.unwrap_or(0.0),
                ..config
            };
        }
        Self {
            source,
            analyzer: Analyzer::new(kernels, &config),
            display: Display::new(kernels, view, settings.mask_detector),
            monitor: Monitor::new(kernels, settings.monitor()),
            adc: AdcMeter::default(),
            time: 0.0,
            next_update: 0.0,
            next_history: 1.0,
        }
    }

    fn step(
        &mut self,
        streams: &HashSet<Stream>,
        mut speaker: Option<&mut Speaker>,
    ) -> Result<(), Error> {
        let samples = self.source.read()?;
        self.time += duration(&samples);
        let (display, monitor) = (&mut self.display, &mut self.monitor);
        if let Samples::Receiver(bytes) = &samples {
            self.adc.add(bytes);
            display.add_receiver(bytes, streams);
        }
        let observe = |signals: BlockSignals| {
            display.add_block(signals, streams);
            if let Some(speaker) = &mut speaker {
                let rate = monitor.rate();
                speaker.play(monitor.process(&signals), rate);
            }
        };
        match &samples {
            Samples::Receiver(bytes) => {
                self.analyzer.process_u8_with(bytes, observe);
                self.display.add_mask(self.analyzer.wide());
            }
            Samples::Mpx(mpx) => self.analyzer.process_mpx_with(mpx, observe),
        }
        Ok(())
    }

    fn input_status(&mut self, report: &Report, settings: &Settings) -> InputStatus {
        let adc = std::mem::take(&mut self.adc);
        let mut status = InputStatus {
            converter_peak_dbfs: adc.peak_dbfs(),
            clipped_percent: adc.clipped_fraction() * 100.0,
            ..Default::default()
        };
        if let Source::Tuner(tuner) = &self.source {
            status.gain = Some(tuner.gain);
            status.lost_seconds = tuner.lost_seconds();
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

    fn carrier_offset(&self) -> f64 {
        match &self.source {
            Source::Tuner(tuner) => tuner.carrier_offset,
            Source::SoundCard(_) => 0.0,
        }
    }
}

impl Engine {
    pub fn new(
        kernels: Kernels,
        settings: Settings,
        commands: Receiver<Command>,
        messages: broadcast::Sender<Message>,
        subscriptions: Subscriptions,
    ) -> Self {
        let levels = kernels.levels().into_iter();
        Self {
            kernels,
            commands,
            messages,
            subscriptions,
            state: State {
                running: false,
                listening: false,
                volume: 0.5,
                error: None,
                settings,
                view: View::default(),
                gains: Vec::new(),
                is_calibrated: false,
                mask_seconds: MASK_SECONDS,
                simd: levels
                    .map(|(name, level)| (name, level.to_string()))
                    .collect(),
            },
            active: None,
            speaker: None,
            history: VecDeque::with_capacity(HISTORY_LEN),
        }
    }

    /// Operates until the web server stops.
    pub fn run(mut self) {
        self.start();
        loop {
            let command = if self.active.is_some() {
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
            let streams = self.streams();
            if let Some(active) = &mut self.active {
                match active.step(&streams, self.speaker.as_mut()) {
                    Ok(()) => self.update(&streams),
                    Err(error) => self.stop(Some(error.to_string())),
                }
            }
        }
    }

    fn streams(&self) -> HashSet<Stream> {
        let subscriptions = self.subscriptions.lock().unwrap_or_else(|e| e.into_inner());
        subscriptions
            .iter()
            .flat_map(|(_, streams)| streams.iter().copied())
            .collect()
    }

    /// Sends a message. Without a display, there is no receiver, which is not an error.
    fn send(&self, text: &Text) {
        if let Ok(json) = serde_json::to_string(text) {
            let _ = self.messages.send(Message::Text(json.into()));
        }
    }

    fn send_state(&self) {
        self.send(&Text::State { state: &self.state });
    }

    fn start(&mut self) {
        // A dongle must be closed before it can be opened again.
        self.active = None;
        self.state.error = None;
        match Source::open(&self.state.settings) {
            Ok(source) => self.activate(source),
            Err(error) => self.stop(Some(error.to_string())),
        }
    }

    fn activate(&mut self, source: Source) {
        if let Source::Tuner(tuner) = &source {
            self.state.gains = tuner.gains().to_vec();
            self.state.is_calibrated = tuner.profile.level.is_some();
        }
        self.state.running = true;
        self.active = Some(Active::new(
            source,
            self.kernels,
            &self.state.settings,
            self.state.view,
        ));
        self.history.clear();
        self.send_state();
        self.send_history();
    }

    fn stop(&mut self, error: Option<String>) {
        self.active = None;
        self.state.running = false;
        self.state.error = error;
        self.send_state();
    }

    fn send_history(&self) {
        self.send(&Text::History {
            full: true,
            points: self.history.iter().copied().collect(),
        });
    }

    fn execute(&mut self, command: Command) {
        match command {
            Command::Settings { settings } => self.change_settings(*settings),
            Command::View { view } => {
                if view.is_valid() {
                    self.state.view = view;
                    if let Some(active) = &mut self.active {
                        active.display.set_view(view);
                    }
                    self.send_state();
                }
            }
            Command::Start => self.start(),
            Command::Stop => self.stop(None),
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
            }
            Command::Listen { on } => self.listen(on),
            Command::Volume { volume } => {
                self.state.volume = volume.clamp(0.0, 1.0);
                if let Some(speaker) = &self.speaker {
                    speaker.set_volume(self.state.volume);
                }
            }
            Command::FindDevices => self.send_devices(),
        }
    }

    fn listen(&mut self, on: bool) {
        self.speaker = None;
        let mut error = None;
        if on {
            // The monitor did not operate, thus it must start again.
            if let Some(active) = &mut self.active {
                active.monitor = Monitor::new(self.kernels, self.state.settings.monitor());
            }
            let audio = &self.state.settings.audio;
            let full_scale = audio.full_scale_khz * 1e3;
            match Speaker::open(audio.output.as_deref(), self.state.volume, full_scale) {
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
            // The display must show the settings that are active. The error comes last, because a
            // new state removes the message of an old error.
            self.send_state();
            let message = error.to_string();
            self.send(&Text::Error { message });
            return;
        }
        let saved = settings.save();
        let old = std::mem::replace(&mut self.state.settings, settings);
        self.apply_settings(&old);
        // The messages of errors come last.
        if self.state.listening && old.audio.output != self.state.settings.audio.output {
            self.listen(true);
        }
        if let Err(error) = saved {
            let message = format!("The settings were not saved: {error}");
            self.send(&Text::Error { message });
        }
    }

    fn apply_settings(&mut self, old: &Settings) {
        let new = &self.state.settings;
        if let Some(speaker) = &mut self.speaker {
            speaker.set_full_scale(new.audio.full_scale_khz * 1e3);
        }
        // "Apply" without a change starts the measurements again.
        let can_continue = old != new && old.measures_the_same_as(new);
        if let Some(active) = self.active.as_mut().filter(|_| can_continue) {
            if old.monitor() != new.monitor() {
                active.monitor = Monitor::new(self.kernels, new.monitor());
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
            Some(Source::Tuner(mut tuner)) if same_source => {
                let changes_tuner = old.frequency_mhz != new.frequency_mhz
                    || old.offset_khz != new.offset_khz
                    || old.gain != new.gain;
                let result = if changes_tuner {
                    tuner.tune(new)
                } else {
                    Ok(())
                };
                match result {
                    Ok(()) => self.activate(Source::Tuner(tuner)),
                    Err(error) => self.stop(Some(error.to_string())),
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
        let audio = self.speaker.as_mut().map(Speaker::take_status);
        let report = active.analyzer.report();
        let input = active.input_status(&report, &self.state.settings);
        let mask = active.display.mask_report();
        let frames = active.display.frames(active.carrier_offset(), streams);
        let time = active.time;

        let point = (time >= active.next_history && report.carrier_offset.is_some()).then(|| {
            active.next_history = time + 1.0;
            HistoryPoint {
                time,
                positive: report.deviation.positive,
                negative: report.deviation.negative,
                pilot: report.pilot.deviation,
                rds: report.rds.deviation,
                power: report.power.one_second,
                power_60s: report.power.sixty_seconds,
                level: report.reflection.as_ref().map(|r| r.level_dbfs),
                loudness: report.loudness.short_term,
            }
        });
        for frame in frames {
            let _ = self.messages.send(Message::Frame(Arc::new(frame)));
        }
        self.send(&Text::Report {
            time,
            input: &input,
            mask: &mask,
            audio,
            report: &report,
        });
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
        }
    }
}
