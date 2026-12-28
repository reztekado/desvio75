//! The open signal source.

use crate::settings::{Settings, SourceKind};
use mpx_dsp::FrontEndConfig;
use mpx_dsp::frontend::{INPUT_RATE, MPX_RATE};
use mpx_input::sound_card::SoundCard;
use mpx_input::{Error, Profile, RtlSdr, SimulatedTuner, Tuner, select_gain};
use mpx_rtlsdr::devices;
use mpx_sim::Preset;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Distance between the center of the receiver signal and the station.
const CARRIER_OFFSET: f64 = 300e3;
const SIMULATED_LEVEL: f64 = 65.0;

pub enum Samples {
    /// 8-bit I/Q samples of a receiver.
    Receiver(Vec<u8>),
    /// MPX samples in Hz.
    Mpx(Vec<f32>),
}

/// A receiver and its calibration.
pub struct TunerSource {
    tuner: Box<dyn Tuner>,
    pub profile: Profile,
    pub gain: f64,
    /// Exact frequency of the station relative to the center.
    pub carrier_offset: f64,
    lost_before: f64,
    /// Keeps a simulated receiver at the speed of a real one.
    pace: Option<Pace>,
}

pub enum Source {
    Tuner(TunerSource),
    SoundCard(Box<SoundCard>),
}

/// Waits until the time of the signal has passed.
struct Pace {
    start: Instant,
    seconds: f64,
}

impl Pace {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            seconds: 0.0,
        }
    }

    fn wait(&mut self, seconds: f64) {
        self.seconds += seconds;
        let ahead = self.seconds - self.start.elapsed().as_secs_f64();
        if ahead > 0.0 {
            sleep(Duration::from_secs_f64(ahead));
        } else if ahead < -1.0 {
            // The computer is too slow for the simulation. Do not try to catch up.
            *self = Self::new();
        }
    }
}

impl Source {
    pub fn open(settings: &Settings) -> Result<Self, Error> {
        match settings.source {
            SourceKind::SoundCard => {
                let card = SoundCard::open(
                    settings.sound_card.as_deref(),
                    settings.sound_card_rate,
                    settings.sound_card_full_scale_khz * 1e3,
                    settings.sound_card_channel,
                )?;
                Ok(Self::SoundCard(Box::new(card)))
            }
            SourceKind::Simulator => {
                let mpx = Preset::find("station").map(Preset::config);
                let frequency = settings.frequency_mhz * 1e6;
                let tuner =
                    SimulatedTuner::new(frequency, SIMULATED_LEVEL, mpx.unwrap_or_default());
                let mut source = TunerSource::new(Box::new(tuner), Profile::default(), settings)?;
                source.pace = Some(Pace::new());
                Ok(Self::Tuner(source))
            }
            SourceKind::RtlSdr => {
                let info = devices()
                    .into_iter()
                    .find(|info| {
                        let wanted = settings.device.as_ref();
                        wanted.is_none_or(|serial| *serial == info.serial)
                    })
                    .ok_or("There is no RTL-SDR dongle. Connect it, or select the simulator.")?;
                let name = settings.profile.as_ref().unwrap_or(&info.serial);
                let profile = Profile::load(name)?;
                let mut tuner = RtlSdr::open(&info, profile.ppm.unwrap_or(0.0))?;
                tuner.set_bias_tee(settings.bias_tee)?;
                let source = TunerSource::new(Box::new(tuner), profile, settings)?;
                Ok(Self::Tuner(source))
            }
        }
    }

    pub fn read(&mut self) -> Result<Samples, Error> {
        match self {
            Self::Tuner(source) => {
                let block = source.tuner.read()?;
                if let Some(pace) = &mut source.pace {
                    pace.wait(block.len() as f64 / 2.0 / INPUT_RATE);
                }
                Ok(Samples::Receiver(block))
            }
            Self::SoundCard(card) => Ok(Samples::Mpx(card.read()?)),
        }
    }
}

impl TunerSource {
    fn new(tuner: Box<dyn Tuner>, profile: Profile, settings: &Settings) -> Result<Self, Error> {
        let mut source = Self {
            tuner,
            profile,
            gain: 0.0,
            carrier_offset: CARRIER_OFFSET,
            lost_before: 0.0,
            pace: None,
        };
        source.tune(settings)?;
        Ok(source)
    }

    /// Sets the frequency and the gain.
    pub fn tune(&mut self, settings: &Settings) -> Result<(), Error> {
        let frequency = settings.frequency_mhz * 1e6;
        self.carrier_offset = frequency - self.tuner.set_center(frequency - CARRIER_OFFSET)?;
        let index = match settings.gain {
            None => select_gain(self.tuner.as_mut())?,
            Some(wanted) => {
                let gains = self.tuner.gains();
                let distance = |n: usize| (gains[n] - wanted).abs();
                let index = (0..gains.len())
                    .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
                    .ok_or("the receiver has no gain settings")?;
                self.tuner.set_gain(index)?;
                self.tuner.settle()?;
                index
            }
        };
        self.gain = self.tuner.gains()[index];
        self.lost_before = self.tuner.lost_seconds();
        if self.pace.is_some() {
            self.pace = Some(Pace::new());
        }
        Ok(())
    }

    pub fn gains(&self) -> &[f64] {
        self.tuner.gains()
    }

    /// Duration of the lost samples since the last call of [`Self::tune`].
    pub fn lost_seconds(&self) -> f64 {
        self.tuner.lost_seconds() - self.lost_before
    }

    pub fn front_end(&self, settings: &Settings) -> FrontEndConfig {
        FrontEndConfig {
            carrier_offset: self.carrier_offset,
            bandwidth: settings.bandwidth_khz * 1e3,
        }
    }
}

/// Duration of a block in seconds.
pub fn duration(samples: &Samples) -> f64 {
    match samples {
        Samples::Receiver(bytes) => bytes.len() as f64 / 2.0 / INPUT_RATE,
        Samples::Mpx(mpx) => mpx.len() as f64 / MPX_RATE,
    }
}
