//! Results of the last 24 hours for the graphs.

use crate::settings::{Settings, SourceKind};
use serde::Serialize;
use std::collections::VecDeque;

const MINUTE: i64 = 60;
const LENGTH: i64 = 24 * 60 * MINUTE;

/// Results at one time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Values {
    pub positive: f64,
    pub negative: f64,
    pub pilot: f64,
    pub rds: f64,
    pub power: Option<f64>,
    pub power_60s: Option<f64>,
    pub loudness: Option<f64>,
}

impl Values {
    /// Uses a function for each pair of values. A missing value has no effect.
    fn combine(self, other: Self, function: fn(f64, f64) -> f64) -> Self {
        let optional = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => Some(function(a, b)),
            _ => a.or(b),
        };
        Self {
            positive: function(self.positive, other.positive),
            negative: function(self.negative, other.negative),
            pilot: function(self.pilot, other.pilot),
            rds: function(self.rds, other.rds),
            power: optional(self.power, other.power),
            power_60s: optional(self.power_60s, other.power_60s),
            loudness: optional(self.loudness, other.loudness),
        }
    }

    /// The graphs do not need more decimals than 1 Hz and 0.01 dB. This keeps the messages small.
    fn rounded(self) -> Self {
        let decibels = |value: Option<f64>| value.map(|x| (100.0 * x).round() / 100.0);
        Self {
            positive: self.positive.round(),
            negative: self.negative.round(),
            pilot: self.pilot.round(),
            rds: self.rds.round(),
            power: decibels(self.power),
            power_60s: decibels(self.power_60s),
            loudness: decibels(self.loudness),
        }
    }
}

/// The station that the results come from.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    source: SourceKind,
    frequency_mhz: f64,
}

impl Origin {
    pub fn new(settings: &Settings) -> Self {
        Self {
            source: settings.source,
            frequency_mhz: settings.frequency_mhz,
        }
    }
}

/// Lowest and highest values of one minute.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Minute {
    #[serde(skip)]
    origin: Origin,
    /// Start of the minute in seconds since 1970 (UTC).
    time: i64,
    low: Values,
    high: Values,
}

/// The minutes of all stations. The change between stations thus does not delete the results.
#[derive(Debug, Default)]
pub struct LongHistory {
    minutes: VecDeque<Minute>,
    active: Option<Minute>,
}

impl LongHistory {
    /// Adds values. `time` is in seconds since 1970. Gives the last minute if it is complete. After a
    /// change between stations, the station can come back in the same minute, which then continues.
    pub fn add(&mut self, time: i64, origin: &Origin, values: Values) -> Option<Minute> {
        let time = time.div_euclid(MINUTE) * MINUTE;
        let values = values.rounded();
        if let Some(minute) = &mut self.active
            && (minute.time, &minute.origin) == (time, origin)
        {
            minute.low = minute.low.combine(values, f64::min);
            minute.high = minute.high.combine(values, f64::max);
            return None;
        }
        let is_same = |m: &Minute| (m.time, &m.origin) == (time, origin);
        let earlier = self.minutes.iter().rposition(is_same);
        let earlier = earlier.and_then(|index| self.minutes.remove(index));
        let (low, high) = earlier.map_or((values, values), |minute| {
            (
                minute.low.combine(values, f64::min),
                minute.high.combine(values, f64::max),
            )
        });
        let complete = self.active.replace(Minute {
            origin: origin.clone(),
            time,
            low,
            high,
        })?;
        self.minutes.push_back(complete.clone());
        while self
            .minutes
            .front()
            .is_some_and(|m| m.time <= time - LENGTH)
        {
            self.minutes.pop_front();
        }
        (complete.origin == *origin).then_some(complete)
    }

    /// The complete minutes of one station.
    pub fn of(&self, origin: &Origin) -> Vec<Minute> {
        let minutes = self.minutes.iter();
        minutes.filter(|m| m.origin == *origin).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(positive: f64, loudness: Option<f64>) -> Values {
        Values {
            positive,
            negative: 70e3,
            pilot: 6750.0,
            rds: 3000.0,
            power: Some(1.0),
            power_60s: None,
            loudness,
        }
    }

    fn origin(frequency_mhz: f64) -> Origin {
        Origin {
            source: SourceKind::RtlSdr,
            frequency_mhz,
        }
    }

    #[test]
    fn minutes_have_the_range_of_the_values() {
        let mut history = LongHistory::default();
        let station = origin(100.0);
        assert_eq!(history.add(6000, &station, values(60_000.4, None)), None);
        history.add(6030, &station, values(74e3, Some(-20.123)));
        history.add(6059, &station, values(50e3, Some(-10.0)));
        assert!(history.of(&station).is_empty());
        let minute = history.add(6060, &station, values(1.0, None)).unwrap();
        assert_eq!(minute.time, 6000);
        assert_eq!(minute.low, values(50e3, Some(-20.12)));
        assert_eq!(minute.high, values(74e3, Some(-10.0)));
        assert_eq!(history.of(&station), [minute]);
    }

    #[test]
    fn each_station_has_its_own_minutes() {
        let mut history = LongHistory::default();
        let stations = [origin(100.0), origin(104.5)];
        for second in 0..600 {
            let station = &stations[second / 90 % 2];
            history.add(second as i64, station, values(60e3, None));
        }
        let times = |n: usize| -> Vec<i64> {
            let minutes = history.of(&stations[n]);
            minutes.iter().map(|m| m.time).collect()
        };
        assert_eq!(times(0), [0, 60, 180, 240, 360, 420]);
        assert_eq!(times(1), [60, 120, 240, 300, 420, 480]);
    }

    #[test]
    fn a_minute_has_all_visits() {
        let mut history = LongHistory::default();
        let stations = [origin(100.0), origin(104.5)];
        for second in 0..180 {
            // Each visit has a different value.
            let visit = second / 10;
            let value = values(1e3 * f64::from(visit), None);
            history.add(second.into(), &stations[visit as usize % 2], value);
        }
        let minutes = history.of(&stations[0]);
        let ranges: Vec<_> = minutes
            .iter()
            .map(|m| (m.time, m.low.positive, m.high.positive))
            .collect();
        let expected = [(0, 0.0, 4e3), (60, 6e3, 10e3), (120, 12e3, 16e3)];
        assert_eq!(ranges, expected);
    }

    #[test]
    fn old_minutes_are_deleted() {
        let mut history = LongHistory::default();
        let station = origin(100.0);
        for minute in 0..3000 {
            history.add(60 * minute, &station, values(60e3, None));
        }
        let minutes = history.of(&station);
        assert_eq!(minutes.len(), 1439);
        assert_eq!(minutes[0].time, 60 * 1560);
    }
}
