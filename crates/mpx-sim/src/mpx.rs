//! Generator of the MPX signal.

use crate::oscillator::Oscillator;
use crate::rds::{DataSignal, Program};
use std::f64::consts::TAU;

/// Sine wave. All levels are peak deviations in Hz.
#[derive(Clone, Copy, Debug)]
pub struct Tone {
    pub frequency: f64,
    pub deviation: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Pilot {
    pub frequency: f64,
    pub deviation: f64,
}

/// RDS or RDS2 signal.
#[derive(Clone, Copy, Debug)]
pub struct RdsCarrier {
    pub frequency: f64,
    /// Peak deviation.
    pub deviation: f64,
    /// Phase in degrees. For 57 kHz, this is the phase relative to the third harmonic of the
    /// pilot.
    pub phase: f64,
    pub program: Program,
}

/// Subcarrier with frequency modulation by a sine wave.
#[derive(Clone, Copy, Debug)]
pub struct Sca {
    pub frequency: f64,
    pub deviation: f64,
    /// Modulation of the subcarrier.
    pub tone: Tone,
}

/// Components of the MPX signal. All oscillators start with a phase of zero.
#[derive(Clone, Debug, Default)]
pub struct MpxConfig {
    /// Tones that are added directly to the MPX signal.
    pub tones: Vec<Tone>,
    /// Audio of the left channel. The deviation is the total deviation of the main signal and
    /// the stereo signal together, when only this channel has audio.
    pub left: Vec<Tone>,
    pub right: Vec<Tone>,
    /// Without a pilot, the stereo subcarrier has a frequency of 38 kHz.
    pub pilot: Option<Pilot>,
    pub rds: Vec<RdsCarrier>,
    pub sca: Vec<Sca>,
}

#[derive(Clone, Copy, Debug)]
struct ToneSource {
    oscillator: Oscillator,
    deviation: f64,
}

impl ToneSource {
    fn next_sum(sources: &mut [Self]) -> f64 {
        let next = |source: &mut Self| source.deviation * source.oscillator.next_value();
        sources.iter_mut().map(next).sum()
    }
}

#[derive(Clone, Debug)]
struct RdsSource {
    carrier: ToneSource,
    data: DataSignal,
}

#[derive(Clone, Copy, Debug)]
struct ScaSource {
    config: Sca,
    /// Turns of the carrier, from 0 to 1.
    phase: f64,
    step: f64,
    /// Starts at -90 degrees, because the integral of the sine wave is the negative cosine.
    modulation: Oscillator,
}

impl ScaSource {
    fn next_value(&mut self) -> f64 {
        let Tone {
            frequency,
            deviation,
        } = self.config.tone;
        let index = if deviation == 0.0 {
            0.0
        } else {
            deviation / frequency
        };
        let angle = TAU * self.phase + index * self.modulation.next_value();
        self.phase = (self.phase + self.step).fract();
        self.config.deviation * angle.sin()
    }
}

/// Calculates one MPX value after the other.
#[derive(Clone, Debug)]
pub struct MpxGenerator {
    tones: Vec<ToneSource>,
    left: Vec<ToneSource>,
    right: Vec<ToneSource>,
    pilot: ToneSource,
    stereo: Oscillator,
    rds: Vec<RdsSource>,
    sca: Vec<ScaSource>,
}

impl MpxGenerator {
    pub fn new(config: &MpxConfig, rate: f64) -> Self {
        let tone = |frequency, deviation, degrees: f64| ToneSource {
            oscillator: Oscillator::new(frequency, degrees.to_radians(), rate),
            deviation,
        };
        let tones = |list: &[Tone]| -> Vec<ToneSource> {
            list.iter()
                .map(|t| tone(t.frequency, t.deviation, 0.0))
                .collect()
        };
        let pilot = config.pilot.unwrap_or(Pilot {
            frequency: 19e3,
            deviation: 0.0,
        });
        Self {
            tones: tones(&config.tones),
            left: tones(&config.left),
            right: tones(&config.right),
            pilot: tone(pilot.frequency, pilot.deviation, 0.0),
            stereo: Oscillator::new(2.0 * pilot.frequency, 0.0, rate),
            rds: config
                .rds
                .iter()
                .map(|rds| RdsSource {
                    carrier: tone(rds.frequency, rds.deviation, rds.phase),
                    data: DataSignal::new(&rds.program, rate),
                })
                .collect(),
            sca: config
                .sca
                .iter()
                .map(|&config| ScaSource {
                    config,
                    phase: 0.0,
                    step: config.frequency / rate,
                    modulation: Oscillator::new(config.tone.frequency, -TAU / 4.0, rate),
                })
                .collect(),
        }
    }

    /// The next value, as deviation in Hz.
    pub fn next_value(&mut self) -> f64 {
        let left = ToneSource::next_sum(&mut self.left);
        let right = ToneSource::next_sum(&mut self.right);
        let mono = (left + right) / 2.0;
        let stereo = (left - right) / 2.0 * self.stereo.next_value();
        let pilot = self.pilot.deviation * self.pilot.oscillator.next_value();
        let rds: f64 = self
            .rds
            .iter_mut()
            .map(|rds| {
                rds.carrier.deviation * rds.carrier.oscillator.next_value() * rds.data.next_value()
            })
            .sum();
        let sca: f64 = self.sca.iter_mut().map(ScaSource::next_value).sum();
        ToneSource::next_sum(&mut self.tones) + mono + stereo + pilot + rds + sca
    }
}
