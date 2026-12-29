//! Comparison of a scan with an earlier one, to find new and missing stations.

use crate::band::Station;
use serde::{Deserialize, Serialize};

/// A smaller change of the level is normal.
const LEVEL_CHANGE: f64 = 10.0;

/// Data of a station that the program stores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KnownStation {
    pub frequency_mhz: f64,
    pub pi: Option<u16>,
    pub ps: Option<String>,
    /// Level minus the gain of the receiver in dB.
    pub level: f64,
}

impl From<&Station> for KnownStation {
    fn from(station: &Station) -> Self {
        Self {
            frequency_mhz: station.frequency_mhz,
            pi: station.pi,
            ps: station.ps.clone(),
            level: station.level,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum Change {
    New {
        frequency_mhz: f64,
    },
    Missing {
        station: KnownStation,
    },
    /// A different station uses the frequency.
    Identification {
        frequency_mhz: f64,
        before: u16,
    },
    /// Difference of the level in dB.
    Level {
        frequency_mhz: f64,
        difference: f64,
    },
}

/// Finds the changes in the range of the scan. Signals that the receiver makes are not stations.
pub fn compare(known: &[KnownStation], stations: &[Station], range: (f64, f64)) -> Vec<Change> {
    let same = |a: f64, b: f64| (a - b).abs() < 0.05;
    let real = || {
        let is_real = |s: &&Station| s.is_receiver_product != Some(true);
        stations.iter().filter(is_real)
    };
    let mut changes = Vec::new();
    for station in real() {
        let frequency_mhz = station.frequency_mhz;
        let Some(before) = known.iter().find(|k| same(k.frequency_mhz, frequency_mhz)) else {
            changes.push(Change::New { frequency_mhz });
            continue;
        };
        if let (Some(old), Some(new)) = (before.pi, station.pi)
            && old != new
        {
            changes.push(Change::Identification {
                frequency_mhz,
                before: old,
            });
        }
        let difference = station.level - before.level;
        if difference.abs() >= LEVEL_CHANGE {
            changes.push(Change::Level {
                frequency_mhz,
                difference,
            });
        }
    }
    let missing = known
        .iter()
        .filter(|k| k.frequency_mhz >= range.0 - 0.01 && k.frequency_mhz <= range.1 + 0.01)
        .filter(|k| !real().any(|s| same(s.frequency_mhz, k.frequency_mhz)));
    changes.extend(missing.cloned().map(|station| Change::Missing { station }));
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station(frequency_mhz: f64, pi: u16, level: f64) -> Station {
        Station {
            frequency_mhz,
            pi: Some(pi),
            level,
            ..Default::default()
        }
    }

    #[test]
    fn changes_are_found() {
        let known: Vec<KnownStation> = [(89.1, 1), (94.5, 2), (99.9, 3), (104.5, 4), (107.9, 5)]
            .map(|(frequency_mhz, pi)| KnownStation {
                frequency_mhz,
                pi: Some(pi),
                ps: None,
                level: -50.0,
            })
            .into();
        let mut ghost = station(91.3, 9, -60.0);
        ghost.is_receiver_product = Some(true);
        let stations = [
            ghost,
            station(94.5, 2, -53.0),
            station(98.1, 6, -55.0),
            station(99.9, 7, -51.0),
            station(104.5, 4, -35.0),
        ];
        let changes = compare(&known, &stations, (87.5, 107.0));
        // 107.9 MHz is not in the range.
        let expected = [
            Change::New {
                frequency_mhz: 98.1,
            },
            Change::Identification {
                frequency_mhz: 99.9,
                before: 3,
            },
            Change::Level {
                frequency_mhz: 104.5,
                difference: 15.0,
            },
            Change::Missing {
                station: known[0].clone(),
            },
        ];
        assert_eq!(changes, expected);
    }
}
