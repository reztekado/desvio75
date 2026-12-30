//! Conditions for an alarm.

use jiff::ZonedDateTime;
use mpx_input::Error;
use mpx_meter::{Report, SM1268_LIMIT};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlarmKind {
    /// The receiver does not operate.
    Receiver,
    NoSignal,
    Level,
    Peak,
    Power,
    Pilot,
    Rds,
    /// The PI is not the expected one.
    WrongStation,
    Silence,
    /// One of the two audio channels has no signal.
    OneChannel,
    /// The signal comes on more than one way.
    Reflections,
    /// Amplitude modulation of the pilot, for example from clipping of the composite signal.
    PilotAm,
}

impl AlarmKind {
    pub const ALL: [Self; 12] = [
        Self::Receiver,
        Self::NoSignal,
        Self::Level,
        Self::Peak,
        Self::Power,
        Self::Pilot,
        Self::Rds,
        Self::WrongStation,
        Self::Silence,
        Self::OneChannel,
        Self::Reflections,
        Self::PilotAm,
    ];

    /// Number in the SNMP messages. It must not change.
    pub fn number(self) -> u32 {
        match self {
            Self::Receiver => 1,
            Self::NoSignal => 2,
            Self::Level => 3,
            Self::Peak => 4,
            Self::Power => 5,
            Self::Pilot => 6,
            Self::Rds => 7,
            Self::WrongStation => 8,
            Self::Silence => 9,
            Self::OneChannel => 10,
            Self::Reflections => 11,
            Self::PilotAm => 12,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Receiver => "Receiver",
            Self::NoSignal => "No signal",
            Self::Level => "Input level",
            Self::Peak => "Peak deviation",
            Self::Power => "MPX power",
            Self::Pilot => "Pilot",
            Self::Rds => "RDS",
            Self::WrongStation => "Wrong station",
            Self::Silence => "Silence",
            Self::OneChannel => "One audio channel",
            Self::Reflections => "Reflections",
            Self::PilotAm => "Pilot AM",
        }
    }

    /// True if the end of the measurement also ends the alarm. For the other alarms, for example a wrong
    /// station, a missing value is no sign of an improvement.
    fn ends_without_decision(self) -> bool {
        matches!(self, Self::Reflections | Self::PilotAm)
    }

    fn default_rule(self) -> Rule {
        let (is_on, limit, seconds) = match self {
            Self::Receiver => (true, None, 0.0),
            Self::NoSignal => (true, Some(15.0), 10.0),
            Self::Level => (false, Some(50.0), 10.0),
            Self::Peak => (true, Some(SM1268_LIMIT / 1e3), 10.0),
            // The limit is a setting of the program.
            Self::Power => (false, None, 60.0),
            Self::Pilot => (true, None, 10.0),
            Self::Rds => (true, None, 30.0),
            Self::WrongStation => (true, None, 10.0),
            Self::Silence => (true, Some(-40.0), 20.0),
            Self::OneChannel => (false, Some(20.0), 60.0),
            Self::Reflections => (false, Some(10.0), 30.0),
            Self::PilotAm => (false, Some(5.0), 30.0),
        };
        Rule {
            is_on,
            limit,
            seconds,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub is_on: bool,
    /// `None` if the rule has no limit from the user.
    pub limit: Option<f64>,
    /// The condition must be present for this time.
    pub seconds: f64,
}

/// The rules of the user. A rule that is not in the file has its usual values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "BTreeMap<AlarmKind, Rule>")]
pub struct RuleSet(BTreeMap<AlarmKind, Rule>);

impl From<BTreeMap<AlarmKind, Rule>> for RuleSet {
    fn from(rules: BTreeMap<AlarmKind, Rule>) -> Self {
        let mut all = Self::default();
        all.0.extend(rules);
        all
    }
}

impl Default for RuleSet {
    fn default() -> Self {
        Self(
            AlarmKind::ALL
                .map(|kind| (kind, kind.default_rule()))
                .into(),
        )
    }
}

impl RuleSet {
    pub fn check(&self) -> Result<(), Error> {
        for (kind, rule) in &self.0 {
            let is_limit = |limit: f64| (-200.0..=300.0).contains(&limit);
            if !(0.0..=3600.0).contains(&rule.seconds) || !rule.limit.is_none_or(is_limit) {
                return Err(format!("the alarm '{}' has a wrong value", kind.name()).into());
            }
        }
        Ok(())
    }

    fn get(&self, kind: AlarmKind) -> Rule {
        self.0
            .get(&kind)
            .copied()
            .unwrap_or_else(|| kind.default_rule())
    }
}

/// Station of an alarm.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Station {
    pub frequency_mhz: f64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    /// Local time with the difference from UTC.
    #[serde(serialize_with = "seconds_only")]
    pub time: ZonedDateTime,
    /// True at the start of the alarm, and false at its end.
    pub is_start: bool,
    pub kind: AlarmKind,
    pub station: Station,
    pub text: String,
}

fn seconds_only<S: serde::Serializer>(time: &ZonedDateTime, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(&time.strftime("%Y-%m-%d %H:%M:%S %:z"))
}

/// Data for the decision that the report does not have.
#[derive(Clone, Copy, Debug)]
pub struct Condition<'a> {
    pub report: &'a Report,
    pub input_dbuv: Option<f64>,
    pub power_limit_db: f64,
    pub expected_pi: Option<u16>,
    /// Time that the receiver stays at the station. `None` if it does not change.
    pub visit_seconds: Option<f64>,
}

/// Result of one rule now: true for an alarm, and the explanation.
type Finding = (bool, String);

impl Condition<'_> {
    fn has_signal(&self, min_noise_ratio: f64) -> Finding {
        let report = self.report;
        let is_missing = match &report.reflection {
            Some(reflection) => {
                !reflection.carrier_present
                    || report.carrier_to_noise.is_some_and(|n| n < min_noise_ratio)
            }
            // An MPX signal has no carrier.
            None => report.deviation.peak < 1e3,
        };
        let text = match report.carrier_to_noise {
            Some(ratio) => format!("C/N {ratio:.0} dB, limit {min_noise_ratio:.0} dB"),
            None => format!("peak deviation {:.1} kHz", report.deviation.peak / 1e3),
        };
        (is_missing, text)
    }

    /// True if noise can have the same effect as reflections or clipping.
    fn is_noisy(&self) -> bool {
        /// With this C/N in dB, the noise causes an AM depth of 7% and a pilot AM of 1%.
        const MIN_NOISE_RATIO: f64 = 35.0;
        let ratio = self.report.carrier_to_noise;
        ratio.is_some_and(|ratio| ratio < MIN_NOISE_RATIO)
    }

    /// `None` if a decision is not possible now.
    fn find(&self, kind: AlarmKind, limit: f64) -> Option<Finding> {
        let report = self.report;
        let [left, right] =
            [&report.stereo.left, &report.stereo.right].map(|level| level.rms_deemphasized_db);
        Some(match kind {
            // The program itself knows this.
            AlarmKind::Receiver => return None,
            AlarmKind::Reflections | AlarmKind::PilotAm if self.is_noisy() => return None,
            AlarmKind::NoSignal => self.has_signal(limit),
            AlarmKind::Level => {
                let level = self.input_dbuv?;
                let text = format!("{level:.1} dB\u{b5}V, limit {limit:.1} dB\u{b5}V");
                (level < limit, text)
            }
            AlarmKind::Peak => {
                let peak = report.deviation.peak / 1e3;
                (peak > limit, format!("{peak:.1} kHz, limit {limit:.1} kHz"))
            }
            AlarmKind::Power => {
                /// Permitted measurement error in ITU-R SM.1268.
                const UNCERTAINTY: f64 = 0.2;
                // The mean value of a shorter time has no meaning.
                report.power.maximum?;
                let power = report.power.sixty_seconds?;
                let limit = self.power_limit_db;
                let text = format!("{power:.1} dBr, limit {limit:.1} dBr");
                (power > limit + UNCERTAINTY, text)
            }
            AlarmKind::Pilot => {
                /// Limits of 8% and 10% with the measurement uncertainty.
                const LIMITS: std::ops::RangeInclusive<f64> = 5.9e3..=7.6e3;
                let pilot = report.pilot.deviation;
                if report.pilot.present {
                    let text = format!("{:.2} kHz, limits 6.0 to 7.5 kHz", pilot / 1e3);
                    (!LIMITS.contains(&pilot), text)
                } else {
                    (true, "there is no pilot".to_owned())
                }
            }
            AlarmKind::Rds => {
                let is_missing = !report.rds.synchronized;
                (is_missing, "there are no RDS data".to_owned())
            }
            AlarmKind::WrongStation => {
                let (expected, found) = (self.expected_pi?, report.rds.data.pi?);
                let text = format!("PI {found:04X}, expected {expected:04X}");
                (found != expected, text)
            }
            AlarmKind::Silence => {
                let level = left.max(right);
                (level < limit, format!("{level:.0} dB, limit {limit:.0} dB"))
            }
            AlarmKind::OneChannel => {
                let difference = (left - right).abs();
                let text = format!("the difference of L and R is {difference:.0} dB");
                (difference > limit, text)
            }
            AlarmKind::Reflections => {
                let reflection = report.reflection.as_ref()?;
                let depth = reflection.am_depth;
                // A high AM depth without a slope in the channel has a different cause.
                let is_found = !reflection.suitable? && depth > limit;
                let text = format!("AM depth {depth:.1}%, limit {limit:.1}%");
                (is_found, text)
            }
            AlarmKind::PilotAm => {
                // Without a pilot, there is a different alarm.
                let am = report.pilot.present.then_some(report.pilot.am_percent)?;
                (am > limit, format!("{am:.1}%, limit {limit:.1}%"))
            }
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Status {
    is_active: bool,
    /// Time in which the condition has been different from `is_active`.
    changing: f64,
}

/// Finds the start and the end of the alarms. Each station has its own alarms.
#[derive(Debug, Default)]
pub struct Watcher {
    /// The key has the frequency in kHz.
    status: BTreeMap<(u64, AlarmKind), Status>,
    /// Alarms that are active now, by the same key.
    active: BTreeMap<(u64, AlarmKind), Event>,
}

/// The end of an alarm needs this time without the condition, thus an alarm does not start again and
/// again.
const END_SECONDS: f64 = 10.0;

impl Watcher {
    pub fn active(&self) -> impl Iterator<Item = &Event> {
        self.active.values()
    }

    /// Removes all alarms without an event, for example after a change of the rules.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Checks all rules. `seconds` is the time since the last call.
    pub fn update(
        &mut self,
        rules: &RuleSet,
        station: &Station,
        condition: &Condition,
        seconds: f64,
    ) -> Vec<Event> {
        let no_signal = condition.has_signal(rules.get(AlarmKind::NoSignal).limit.unwrap_or(0.0));
        let mut events = Vec::new();
        for kind in AlarmKind::ALL {
            let rule = rules.get(kind);
            // Without a signal, all other measurements have no meaning.
            if !rule.is_on || (no_signal.0 && kind != AlarmKind::NoSignal) {
                continue;
            }
            let key = key(station, kind);
            let Some((is_found, text)) = condition.find(kind, rule.limit.unwrap_or(0.0)) else {
                if kind.ends_without_decision() && self.is_undecided(key, rule.seconds, seconds) {
                    let text = "there is no decision now".to_owned();
                    events.push(self.change(station, kind, false, text));
                }
                continue;
            };
            let status = self.status.entry(key).or_default();
            if is_found == status.is_active {
                status.changing = 0.0;
                continue;
            }
            status.changing += seconds;
            let wanted = if is_found {
                rule.seconds
            } else {
                rule.seconds.max(END_SECONDS)
            };
            // The time at the station can be shorter than the time of the rule. The first second of
            // a visit has no results.
            let possible = condition
                .visit_seconds
                .map_or(f64::MAX, |s| (s - 2.0) * 0.8);
            if status.changing + 1e-6 >= wanted.min(possible) {
                events.push(self.change(station, kind, is_found, text));
            }
        }
        events
    }

    /// Counts the time of an active alarm without a decision. True if this time is too long.
    fn is_undecided(&mut self, key: (u64, AlarmKind), rule_seconds: f64, seconds: f64) -> bool {
        /// After a change of the station, a decision needs some seconds.
        const LONGEST_TIME: f64 = 60.0;
        let Some(status) = self.status.get_mut(&key).filter(|status| status.is_active) else {
            return false;
        };
        status.changing += seconds;
        status.changing + 1e-6 >= rule_seconds.max(LONGEST_TIME)
    }

    /// Reports the condition of the receiver. `error` is the reason of a stop.
    pub fn set_receiver(
        &mut self,
        rules: &RuleSet,
        station: &Station,
        error: Option<&str>,
    ) -> Option<Event> {
        let kind = AlarmKind::Receiver;
        if !rules.get(kind).is_on {
            return None;
        }
        // The receiver has only one alarm for all stations.
        let active = self
            .active
            .values()
            .find(|event| event.kind == kind)
            .map(|event| event.station.clone());
        match (error, active) {
            (Some(error), None) => Some(self.change(station, kind, true, error.to_owned())),
            (None, Some(station)) => Some(self.change(&station, kind, false, String::new())),
            _ => None,
        }
    }

    /// Ends the alarms of all stations that the receiver does not measure any more. The alarm of the
    /// receiver itself stays. `is_measured` gets a frequency in MHz.
    pub fn end_others(&mut self, is_measured: impl Fn(f64) -> bool) -> Vec<Event> {
        let old = |event: &&Event| {
            event.kind != AlarmKind::Receiver && !is_measured(event.station.frequency_mhz)
        };
        let old: Vec<Event> = self.active.values().filter(old).cloned().collect();
        let text = "the program does not measure this station now";
        let events = old
            .iter()
            .map(|event| self.change(&event.station, event.kind, false, text.to_owned()))
            .collect();
        self.status
            .retain(|&(khz, kind), _| kind == AlarmKind::Receiver || is_measured(khz as f64 / 1e3));
        events
    }

    fn change(
        &mut self,
        station: &Station,
        kind: AlarmKind,
        is_start: bool,
        text: String,
    ) -> Event {
        let key = key(station, kind);
        self.status.insert(
            key,
            Status {
                is_active: is_start,
                changing: 0.0,
            },
        );
        let name = match station.name.as_str() {
            "" => String::new(),
            name => format!(" ({name})"),
        };
        let kind_name = kind.name();
        let place = format!("{} MHz{name}", station.frequency_mhz);
        let event = Event {
            time: ZonedDateTime::now(),
            is_start,
            kind,
            station: station.clone(),
            text: if is_start {
                format!("{place}: {kind_name}: {text}")
            } else if text.is_empty() {
                format!("{place}: {kind_name}: the alarm ended")
            } else {
                format!("{place}: {kind_name}: the alarm ended ({text})")
            },
        };
        if is_start {
            self.active.insert(key, event.clone());
        } else {
            self.active.remove(&key);
        }
        event
    }
}

fn key(station: &Station, kind: AlarmKind) -> (u64, AlarmKind) {
    ((station.frequency_mhz * 1e3).round() as u64, kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::{Kernels, SimdLevel};
    use mpx_meter::{Analyzer, AnalyzerConfig};
    use mpx_sim::{MpxGenerator, Preset};

    fn report() -> Report {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut analyzer = Analyzer::new(kernels, &AnalyzerConfig::default());
        let mut generator = MpxGenerator::new(&Preset::find("station").unwrap().config(), 300e3);
        let mpx: Vec<f32> = (0..1_200_000)
            .map(|_| generator.next_value() as f32)
            .collect();
        analyzer.process_mpx(&mpx);
        analyzer.report()
    }

    fn condition(report: &Report) -> Condition<'_> {
        Condition {
            report,
            input_dbuv: None,
            power_limit_db: 0.0,
            expected_pi: Some(0x8FFF),
            visit_seconds: None,
        }
    }

    fn station(frequency_mhz: f64) -> Station {
        Station {
            frequency_mhz,
            name: "TEST".to_owned(),
        }
    }

    #[test]
    fn alarm_starts_and_ends_after_its_time() {
        let (rules, good) = (RuleSet::default(), report());
        let mut bad = good.clone();
        bad.deviation.peak = 81.24e3;
        let mut watcher = Watcher::default();
        let mut run = |report: &Report, seconds: usize| {
            let mut events = Vec::new();
            for n in 1..=seconds * 10 {
                let new = watcher.update(&rules, &station(104.5), &condition(report), 0.1);
                events.extend(new.into_iter().map(|e| (n, e.is_start, e.text)));
            }
            events
        };
        assert_eq!(run(&good, 100), []);
        // A short condition has no effect.
        assert_eq!(run(&bad, 9), []);
        assert_eq!(run(&good, 1), []);
        let text = "104.5 MHz (TEST): Peak deviation: 81.2 kHz, limit 77.0 kHz";
        assert_eq!(run(&bad, 60), [(100, true, text.to_owned())]);
        let end = run(&good, 60);
        assert_eq!(end.len(), 1);
        assert!(!end[0].1 && end[0].0 == 100, "{end:?}");
    }

    #[test]
    fn without_a_signal_there_is_only_one_alarm() {
        let mut lost = report();
        lost.deviation.peak = 0.0;
        lost.pilot.present = false;
        lost.rds.synchronized = false;
        let mut watcher = Watcher::default();
        let rules = RuleSet::default();
        let events: Vec<AlarmKind> = (0..1000)
            .flat_map(|_| watcher.update(&rules, &station(99.9), &condition(&lost), 0.1))
            .map(|event| event.kind)
            .collect();
        assert_eq!(events, [AlarmKind::NoSignal]);
        assert_eq!(watcher.active().count(), 1);
    }

    #[test]
    fn stations_have_different_alarms() {
        let good = report();
        let mut watcher = Watcher::default();
        let rules = RuleSet::default();
        let mut visit = |frequency, expected_pi| -> Vec<(AlarmKind, bool)> {
            let condition = Condition {
                expected_pi: Some(expected_pi),
                // The rule needs 10 s.
                visit_seconds: Some(6.0),
                ..condition(&good)
            };
            (0..50)
                .flat_map(|_| watcher.update(&rules, &station(frequency), &condition, 0.1))
                .map(|event| (event.kind, event.is_start))
                .collect()
        };
        assert_eq!(visit(89.1, 0x8FFF), []);
        assert_eq!(visit(94.5, 0x1234), [(AlarmKind::WrongStation, true)]);
        assert_eq!(visit(89.1, 0x8FFF), []);
        assert_eq!(visit(94.5, 0x1234), []);
        assert_eq!(visit(94.5, 0x8FFF), [(AlarmKind::WrongStation, false)]);
    }

    #[test]
    fn reflections_and_pilot_am_have_limits() {
        let found = |kind, change: fn(&mut Report)| {
            let mut report = report();
            report.reflection = Some(mpx_meter::ReflectionReport {
                am_depth: 15.0,
                suitable: Some(false),
                ..Default::default()
            });
            change(&mut report);
            let finding = condition(&report).find(kind, 10.0);
            finding.map(|(is_found, _)| is_found)
        };
        use AlarmKind::{PilotAm, Reflections};
        assert_eq!(found(Reflections, |_| {}), Some(true));
        let change = |r: &mut Report| r.reflection.as_mut().unwrap().am_depth = 8.0;
        assert_eq!(found(Reflections, change), Some(false));
        let change = |r: &mut Report| r.reflection.as_mut().unwrap().suitable = Some(true);
        assert_eq!(found(Reflections, change), Some(false));
        assert_eq!(found(Reflections, |r| r.reflection = None), None);
        assert_eq!(found(PilotAm, |_| {}), Some(false));
        assert_eq!(found(PilotAm, |r| r.pilot.am_percent = 12.0), Some(true));
        assert_eq!(found(PilotAm, |r| r.pilot.present = false), None);
        for kind in [Reflections, PilotAm] {
            assert_eq!(found(kind, |r| r.carrier_to_noise = Some(30.0)), None);
        }
    }

    /// For example, the station changes to mono, or the signal becomes too weak for a decision.
    #[test]
    fn alarms_without_a_decision_end() {
        let mut bad = report();
        bad.pilot.am_percent = 12.0;
        let mut mono = bad.clone();
        mono.pilot.present = false;
        let mut rules = RuleSet::default();
        for (&kind, rule) in &mut rules.0 {
            rule.is_on = kind == AlarmKind::PilotAm;
        }
        let mut watcher = Watcher::default();
        let mut run = |report: &Report, seconds: usize| -> Vec<bool> {
            (0..seconds)
                .flat_map(|_| watcher.update(&rules, &station(89.1), &condition(report), 1.0))
                .map(|event| event.is_start)
                .collect()
        };
        assert_eq!(run(&bad, 40), [true]);
        // A short time without a decision has no effect, also many times.
        for _ in 0..5 {
            assert!(run(&mono, 40).is_empty() && run(&bad, 1).is_empty());
        }
        assert_eq!(run(&mono, 100), [false]);
        assert_eq!(run(&bad, 40), [true]);
    }

    #[test]
    fn alarms_end_with_a_different_station() {
        let good = report();
        let mut watcher = Watcher::default();
        let rules = RuleSet::default();
        for frequency in [89.1, 94.5] {
            let condition = Condition {
                expected_pi: Some(0x1234),
                ..condition(&good)
            };
            let events = watcher.update(&rules, &station(frequency), &condition, 60.0);
            assert_eq!(events.len(), 1);
        }
        watcher.set_receiver(&rules, &station(89.1), Some("lost"));
        let events = watcher.end_others(|mhz| mhz == 94.5);
        assert_eq!(events.len(), 1);
        assert!(!events[0].is_start && events[0].station.frequency_mhz == 89.1);
        let active: Vec<AlarmKind> = watcher.active().map(|event| event.kind).collect();
        assert_eq!(active, [AlarmKind::Receiver, AlarmKind::WrongStation]);
        assert!(watcher.end_others(|mhz| mhz == 94.5).is_empty());
    }

    #[test]
    fn receiver_has_one_alarm() {
        let mut watcher = Watcher::default();
        let rules = RuleSet::default();
        let mut set = |mhz, error| {
            let event = watcher.set_receiver(&rules, &station(mhz), error);
            event.map(|event| event.is_start)
        };
        assert_eq!(set(89.1, None), None);
        assert_eq!(set(89.1, Some("lost")), Some(true));
        assert_eq!(set(94.5, Some("lost")), None);
        assert_eq!(set(94.5, None), Some(false));
        assert_eq!(set(94.5, None), None);
    }
}
