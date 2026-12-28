//! Calibrator: test signals with known results.
//!
//! Many signals are the same as in the internal calibrator of a commercial modulation monitor
//! (Belar FMCS-1). The correct values here are calculated from the signal equation. They agree
//! with the values in its manual (95.7, 96.4 and 96.5% for 1, 5 and 10 kHz left), but the manual
//! gives 95.9% for 15 kHz.

use crate::FULL_DEVIATION;
use crate::mpx::{MpxConfig, Pilot, RdsCarrier, Sca, Tone};
use crate::rds::Program;

/// One test signal.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub name: &'static str,
    pub description: &'static str,
    /// Correct total peak modulation in percent of 75 kHz, if it is known.
    pub total: Option<f64>,
    build: fn() -> MpxConfig,
}

impl Preset {
    pub fn config(&self) -> MpxConfig {
        (self.build)()
    }

    pub fn find(name: &str) -> Option<&'static Self> {
        PRESETS.iter().find(|preset| preset.name == name)
    }
}

const fn percent(value: f64) -> f64 {
    value / 100.0 * FULL_DEVIATION
}

const fn tone(frequency: f64, level: f64) -> Tone {
    Tone {
        frequency,
        deviation: percent(level),
    }
}

const PILOT: Pilot = Pilot {
    frequency: 19e3,
    deviation: percent(9.0),
};

fn mono(frequency: f64, level: f64) -> MpxConfig {
    MpxConfig {
        tones: vec![tone(frequency, level)],
        ..Default::default()
    }
}

fn left_only(frequency: f64) -> MpxConfig {
    MpxConfig {
        left: vec![tone(frequency, 90.0)],
        pilot: Some(PILOT),
        ..Default::default()
    }
}

fn subcarrier(frequency: f64) -> Sca {
    Sca {
        frequency,
        deviation: percent(10.0),
        tone: Tone {
            frequency: 1e3,
            deviation: 0.0,
        },
    }
}

fn station() -> MpxConfig {
    MpxConfig {
        left: vec![tone(400.0, 40.0)],
        right: vec![tone(1500.0, 40.0)],
        pilot: Some(PILOT),
        rds: vec![RdsCarrier {
            frequency: 57e3,
            deviation: percent(4.0),
            phase: 90.0,
            program: Program::default(),
        }],
        ..Default::default()
    }
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "zero",
        description: "Carrier without modulation",
        total: Some(0.0),
        build: MpxConfig::default,
    },
    Preset {
        name: "mono-1k",
        description: "1 kHz mono at 100%",
        total: Some(100.0),
        build: || mono(1e3, 100.0),
    },
    Preset {
        name: "left-1k",
        description: "1 kHz left at 90%, pilot 9%",
        total: Some(95.76),
        build: || left_only(1e3),
    },
    Preset {
        name: "left-5k",
        description: "5 kHz left at 90%, pilot 9%",
        total: Some(96.43),
        build: || left_only(5e3),
    },
    Preset {
        name: "left-10k",
        description: "10 kHz left at 90%, pilot 9%",
        total: Some(96.46),
        build: || left_only(10e3),
    },
    Preset {
        name: "left-15k",
        description: "15 kHz left at 90%, pilot 9%",
        total: Some(96.31),
        build: || left_only(15e3),
    },
    Preset {
        name: "sca-zero",
        description: "SCA carriers at 67 kHz and 92 kHz, 10% each",
        total: Some(20.0),
        build: || MpxConfig {
            sca: vec![subcarrier(67e3), subcarrier(92e3)],
            ..Default::default()
        },
    },
    Preset {
        name: "pilot",
        description: "Pilot only at 9%",
        total: Some(9.0),
        build: || MpxConfig {
            pilot: Some(PILOT),
            ..Default::default()
        },
    },
    Preset {
        name: "tone-76k",
        description: "76 kHz at 10%",
        total: Some(10.0),
        build: || mono(76e3, 10.0),
    },
    Preset {
        name: "bessel-null",
        description: "31.185 kHz at 100%, the carrier line disappears",
        total: Some(100.0),
        build: || mono(31_185.0, 100.0),
    },
    Preset {
        name: "station",
        description: "Stereo tones, pilot 9% and RDS 4% in quadrature",
        total: None,
        build: station,
    },
];
