//! Permanent monitoring: the log, the change between stations, and the alarms.

use crate::log::{LogDirectory, LogFile, LogWriter, Row};
use jiff::ZonedDateTime;
use mpx_alarm::{
    Condition, EmailSecurity, Event, Notifier, NotifyResult, NotifySettings, RuleSet, Station,
    Watcher,
};
use mpx_input::{Error, InputStatus};
use mpx_meter::{IntervalMeter, Report};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const MAX_CHANNELS: usize = 50;
/// Events that the display shows. The file has all of them.
const MAX_EVENTS: usize = 100;
/// The measurements need this time after a change of the station.
const SETTLING_SECONDS: f64 = 2.0;

/// Station in the list of the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub frequency_mhz: f64,
    #[serde(default)]
    pub name: String,
    /// The expected PI for the alarm.
    #[serde(default)]
    pub pi: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitoringSettings {
    pub logs: bool,
    /// Time of one line in the log. This is also the time at each station.
    pub seconds: f64,
    pub keep_days: u32,
    /// True if the receiver changes between the stations of the list.
    pub rotates: bool,
    pub channels: Vec<Channel>,
    pub has_alarms: bool,
    pub rules: RuleSet,
    pub notify: NotifySettings,
}

impl Default for MonitoringSettings {
    fn default() -> Self {
        Self {
            logs: false,
            seconds: 60.0,
            keep_days: 90,
            rotates: false,
            channels: Vec::new(),
            has_alarms: false,
            rules: RuleSet::default(),
            notify: NotifySettings::default(),
        }
    }
}

fn is_same(a: f64, b: f64) -> bool {
    (a - b).abs() < 5e-4
}

impl MonitoringSettings {
    pub fn check(&self) -> Result<(), Error> {
        if !(5.0..=3600.0).contains(&self.seconds) {
            return Err("the time of one line must be from 5 to 3600 s".into());
        }
        if !(1..=3650).contains(&self.keep_days) {
            return Err("the log files can stay from 1 to 3650 days".into());
        }
        if self.channels.len() > MAX_CHANNELS {
            return Err(format!("{MAX_CHANNELS} stations are the maximum").into());
        }
        if self.rotates && self.channels.is_empty() {
            return Err("the list of the stations is empty".into());
        }
        for channel in &self.channels {
            let is_correct = (24.0..=1700.0).contains(&channel.frequency_mhz);
            if !is_correct || channel.name.chars().count() > 100 {
                return Err(format!("{} MHz is not correct", channel.frequency_mhz).into());
            }
        }
        self.rules.check()?;
        self.notify.check()
    }

    /// True if the program must operate without a user.
    pub fn is_on(&self) -> bool {
        self.logs || self.has_alarms
    }

    /// True if the receiver must change between the stations of the list.
    pub fn is_rotating(&self) -> bool {
        self.rotates && self.is_on()
    }

    fn channel(&self, frequency_mhz: f64) -> Option<&Channel> {
        let mut channels = self.channels.iter();
        channels.find(|channel| is_same(channel.frequency_mhz, frequency_mhz))
    }

    /// Frequency of the next station. `None` if the receiver must stay.
    pub fn next_frequency(&self, now: f64) -> Option<f64> {
        if !self.is_rotating() {
            return None;
        }
        let frequencies = self.channels.iter().map(|channel| channel.frequency_mhz);
        let position = frequencies.clone().position(|f| is_same(f, now));
        // The list can have the same frequency more than one time.
        let next = frequencies.cycle().skip(position.map_or(0, |n| n + 1));
        next.take(self.channels.len()).find(|&f| !is_same(f, now))
    }
}

/// Settings and the password of the email server. The display does not get the password.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitoringStorage {
    pub settings: MonitoringSettings,
    email_password: String,
}

impl MonitoringStorage {
    /// Uses new settings. Without a new password, the old one stays only for the same server and
    /// user. Thus nobody can send it to a different server.
    pub fn change(
        &mut self,
        settings: MonitoringSettings,
        password: Option<String>,
    ) -> Result<(), Error> {
        settings.check()?;
        let account = |settings: &MonitoringSettings| {
            let email = &settings.notify.email;
            (email.server.clone(), email.port, email.user.clone())
        };
        let is_safe = settings.notify.email.security != EmailSecurity::None;
        if let Some(password) = password {
            self.email_password = password;
        } else if account(&settings) != account(&self.settings) || !is_safe {
            self.email_password.clear();
        }
        self.settings = settings;
        Ok(())
    }

    fn password(&self) -> String {
        self.email_password.clone()
    }
}

/// Data for the display.
#[derive(Serialize)]
pub struct MonitoringStatus<'a> {
    settings: &'a MonitoringSettings,
    has_email_password: bool,
    active: Vec<&'a Event>,
    /// The last events, with the newest one first.
    events: &'a VecDeque<Event>,
    results: &'a NotifyResult,
    files: &'a [LogFile],
    directory: String,
    error: Option<&'a str>,
}

/// Results of the measurements for one call.
pub struct Update<'a> {
    /// Time since the start of the source.
    pub time: f64,
    pub frequency_mhz: f64,
    pub power_limit_db: f64,
    pub report: &'a Report,
    pub input: &'a InputStatus,
    /// False if the receiver must stay at the station now.
    pub can_rotate: bool,
}

/// Actions after a call.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The status is different.
    pub is_changed: bool,
    /// A new line of the log.
    pub line: Option<String>,
    /// The receiver must change to this frequency.
    pub next: Option<f64>,
}

pub struct Monitoring {
    interval: IntervalMeter,
    /// Time of the last call.
    time: f64,
    watcher: Watcher,
    notifier: Notifier,
    results: NotifyResult,
    events: VecDeque<Event>,
    directory: LogDirectory,
    writer: LogWriter,
}

impl Monitoring {
    pub fn new(directory: LogDirectory, storage: &MonitoringStorage) -> Result<Self, Error> {
        Ok(Self {
            interval: IntervalMeter::default(),
            time: 0.0,
            watcher: Watcher::default(),
            notifier: Notifier::new(storage.settings.notify.clone(), storage.password())?,
            results: NotifyResult::default(),
            events: VecDeque::new(),
            writer: LogWriter::new(directory.clone())?,
            directory,
        })
    }

    pub fn status<'a>(&'a self, storage: &'a MonitoringStorage) -> MonitoringStatus<'a> {
        MonitoringStatus {
            settings: &storage.settings,
            has_email_password: !storage.email_password.is_empty(),
            active: self.watcher.active().collect(),
            events: &self.events,
            results: &self.results,
            files: &self.writer.files,
            directory: self.directory.path().display().to_string(),
            error: self.writer.error.as_deref(),
        }
    }

    /// Uses changed settings.
    pub fn change(&mut self, storage: &MonitoringStorage) {
        self.watcher.clear();
        self.interval = IntervalMeter::default();
        self.results = NotifyResult::default();
        let notify = storage.settings.notify.clone();
        self.notifier.change(notify, storage.password());
    }

    /// The source or the station is new.
    pub fn start(&mut self, settings: &MonitoringSettings, frequency_mhz: f64) {
        self.interval = IntervalMeter::default();
        self.time = 0.0;
        // With a change between stations, the alarms of the others wait for the next visit.
        let events = self.watcher.end_others(|mhz| {
            is_same(mhz, frequency_mhz) || settings.is_rotating() && settings.channel(mhz).is_some()
        });
        self.add_events(events);
        self.set_receiver(settings, frequency_mhz, None);
    }

    /// Reports the condition of the receiver. `error` is the reason of a stop.
    pub fn set_receiver(
        &mut self,
        settings: &MonitoringSettings,
        frequency_mhz: f64,
        error: Option<&str>,
    ) {
        if settings.has_alarms {
            let station = station(settings, frequency_mhz, None);
            let event = self.watcher.set_receiver(&settings.rules, &station, error);
            self.add_events(event);
        }
    }

    /// Sends a message to all receivers of the alarms.
    pub fn send_test(&mut self, settings: &MonitoringSettings, frequency_mhz: f64) {
        self.notifier.send(Event {
            time: ZonedDateTime::now(),
            is_start: true,
            kind: mpx_alarm::AlarmKind::Receiver,
            station: station(settings, frequency_mhz, None),
            text: "This is a test message of Desvio75.".to_owned(),
        });
    }

    fn add_events(&mut self, events: impl IntoIterator<Item = Event>) -> bool {
        let mut is_changed = false;
        for event in events {
            is_changed = true;
            self.writer.add_alarm(&event);
            self.notifier.send(event.clone());
            self.events.push_front(event);
            self.events.truncate(MAX_EVENTS);
        }
        is_changed
    }

    /// Looks for results of the other threads. Gives true if the status is different.
    pub fn poll(&mut self) -> bool {
        let is_new = self.writer.update();
        match self.notifier.result() {
            Some(results) if results != self.results => {
                self.results = results;
                true
            }
            _ => is_new,
        }
    }

    pub fn update(&mut self, settings: &MonitoringSettings, update: &Update) -> Outcome {
        let seconds = update.time - std::mem::replace(&mut self.time, update.time);
        let mut outcome = Outcome::default();
        if !settings.is_on() || update.time < SETTLING_SECONDS {
            return outcome;
        }
        let (report, frequency) = (update.report, update.frequency_mhz);
        let dbuv = update.input.level.as_ref().map(|level| level.dbuv);
        let ps = report.rds.data.ps.as_deref();
        let station = station(settings, frequency, ps);
        // `None` also if the list has only this station.
        let next = settings.next_frequency(frequency);
        if settings.has_alarms {
            let channel = settings.channel(frequency);
            let condition = Condition {
                report,
                input_dbuv: dbuv,
                power_limit_db: update.power_limit_db,
                expected_pi: channel.and_then(|channel| channel.pi),
                visit_seconds: next.map(|_| settings.seconds),
            };
            let events = self
                .watcher
                .update(&settings.rules, &station, &condition, seconds);
            outcome.is_changed = self.add_events(events);
        }
        self.interval.update(report, seconds);
        let is_complete = if next.is_some() && update.can_rotate {
            update.time >= settings.seconds
        } else {
            self.interval.seconds() >= settings.seconds
        };
        if !is_complete {
            return outcome;
        }
        let row = Row {
            time: ZonedDateTime::now(),
            frequency_mhz: frequency,
            name: station.name,
            pi: report.rds.data.pi,
            ps: report.rds.data.ps.clone(),
            gain: update.input.gain,
            dbuv,
            report: self.interval.take(),
        };
        if settings.logs {
            self.writer.add(&row, settings.keep_days);
            outcome.line = Some(row.line());
        }
        if update.can_rotate {
            outcome.next = next;
        }
        outcome
    }
}

/// The name comes from the user, or from RDS.
fn station(settings: &MonitoringSettings, frequency_mhz: f64, ps: Option<&str>) -> Station {
    let channel = settings.channel(frequency_mhz);
    let name = channel
        .map(|channel| channel.name.trim())
        .filter(|name| !name.is_empty())
        .or(ps.map(str::trim))
        .unwrap_or("");
    Station {
        frequency_mhz,
        // A line break must not change the structure of a message.
        name: name.chars().filter(|c| !c.is_control()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(frequencies: &[f64]) -> MonitoringSettings {
        let channel = |&frequency_mhz: &f64| Channel {
            frequency_mhz,
            name: String::new(),
            pi: None,
        };
        MonitoringSettings {
            logs: true,
            rotates: true,
            channels: frequencies.iter().map(channel).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn receiver_visits_all_stations() {
        let list = settings(&[89.1, 94.5, 104.5]);
        assert_eq!(list.next_frequency(89.1), Some(94.5));
        assert_eq!(list.next_frequency(104.5), Some(89.1));
        // The user selected a station that is not in the list.
        assert_eq!(list.next_frequency(99.9), Some(89.1));
        assert_eq!(settings(&[89.1]).next_frequency(89.1), None);
        let double = settings(&[89.1, 89.1, 94.5]);
        assert_eq!(double.next_frequency(89.1), Some(94.5));
        assert_eq!(double.next_frequency(94.5), Some(89.1));
        let off = MonitoringSettings {
            logs: false,
            ..list
        };
        assert_eq!(off.next_frequency(89.1), None);
    }

    #[test]
    fn one_station_has_one_line_in_each_interval() {
        use mpx_dsp::{Kernels, SimdLevel};
        use mpx_meter::{Analyzer, AnalyzerConfig};
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let report = Analyzer::new(kernels, &AnalyzerConfig::default()).report();
        let name = format!("desvio75-monitoring-{}/x", std::process::id());
        let path = std::env::temp_dir().join(name);
        let directory = LogDirectory::new(&path);
        let mut monitoring = Monitoring::new(directory, &MonitoringStorage::default()).unwrap();
        for (list, expected) in [(&[89.1][..], 5), (&[89.1, 89.1], 5)] {
            let settings = MonitoringSettings {
                seconds: 5.0,
                ..settings(list)
            };
            monitoring.start(&settings, 89.1);
            let update = |n: u32| {
                let update = Update {
                    time: f64::from(n) * 0.1,
                    frequency_mhz: 89.1,
                    power_limit_db: 0.0,
                    report: &report,
                    input: &InputStatus::default(),
                    can_rotate: true,
                };
                let outcome = monitoring.update(&settings, &update);
                assert_eq!(outcome.next, None);
                outcome.line.is_some()
            };
            // The first 2 s are not in the log.
            let lines = (1..=275).map(update).filter(|&is_line| is_line).count();
            assert_eq!(lines, expected);
        }
        drop(monitoring);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn password_stays_only_for_the_same_server() {
        let with = |server: &str, security| {
            let mut settings = MonitoringSettings::default();
            settings.notify.email.server = server.to_owned();
            settings.notify.email.security = security;
            settings
        };
        let (a, b) = (
            with("a.example", EmailSecurity::Tls),
            with("b.example", EmailSecurity::Tls),
        );
        let mut storage = MonitoringStorage::default();
        storage
            .change(a.clone(), Some("secret".to_owned()))
            .unwrap();
        storage.change(a.clone(), None).unwrap();
        assert_eq!(storage.password(), "secret");
        storage.change(b, None).unwrap();
        assert_eq!(storage.password(), "");
        storage
            .change(a.clone(), Some("secret".to_owned()))
            .unwrap();
        let without_encryption = with("a.example", EmailSecurity::None);
        storage.change(without_encryption, None).unwrap();
        assert_eq!(storage.password(), "");
    }

    #[test]
    fn wrong_settings_are_rejected() {
        assert!(settings(&[89.1]).check().is_ok());
        assert!(settings(&[]).check().is_err());
        assert!(settings(&[5.0]).check().is_err());
        assert!(settings(&[100.0; 51]).check().is_err());
        let mut email = settings(&[89.1]);
        email.notify.email.is_on = true;
        assert!(email.check().is_err());
        email.notify.email.server = "mail.example".to_owned();
        email.notify.email.from = "a@mail.example".to_owned();
        email.notify.email.to = "b@mail.example, c@mail.example".to_owned();
        assert!(email.check().is_ok());
        email.notify.email.to = "nobody".to_owned();
        assert!(email.check().is_err());
    }
}
