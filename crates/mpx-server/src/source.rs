//! The open signal source.

use crate::settings::{Settings, SourceKind};
use mpx_dsp::frontend::{INPUT_RATE, MPX_RATE};
use mpx_input::mpx_file::MpxFile;
use mpx_input::sample_file::SampleFile;
use mpx_input::sound_card::SoundCard;
use mpx_input::{Error, Profile, RtlSdr, SimulatedTuner, Tuner, select_gain};
use mpx_rtlsdr::devices;
use mpx_sim::rds::Program;
use mpx_sim::{Network, Preset};
use std::collections::BTreeMap;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

const SIMULATED_LEVEL: f64 = 65.0;
/// Name of the calibration for the simulated receiver.
const SIMULATOR: &str = "simulator";

pub enum Samples {
    /// 8-bit I/Q samples of a receiver.
    Receiver(Vec<u8>),
    /// MPX samples in Hz.
    Mpx(Vec<f32>),
}

/// A receiver and its calibration.
pub struct TunerSource {
    pub tuner: Box<dyn Tuner>,
    /// Name of the profile.
    pub name: String,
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
    MpxFile(MpxFile, Pace),
    SampleFile {
        file: SampleFile,
        pace: Pace,
        /// Nominal frequency of the station relative to the center.
        carrier_offset: f64,
    },
}

/// Waits until the time of the signal has passed.
pub struct Pace {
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

/// The simulated station at the selected frequency, and some others for the scan of the band.
fn simulated_band(frequency: f64) -> SimulatedTuner {
    const OTHERS: [(f64, f64, u16, &str, f64); 6] = [
        (89.1e6, 52.0, 0xB101, "RADIO A", 300.0),
        (90.7e6, 38.0, 0xB102, "RADIO B", 500.0),
        (91.3e6, 61.0, 0xB103, "RADIO C", 700.0),
        (96.9e6, 44.0, 0xB104, "RADIO D", 900.0),
        (97.3e6, 57.0, 0xB105, "RADIO E", 1100.0),
        (101.7e6, 28.0, 0xB106, "RADIO F", 1300.0),
    ];
    let mpx = Preset::find("station").map(Preset::config);
    let mpx = mpx.unwrap_or_default();
    let tuner = SimulatedTuner::new(frequency, SIMULATED_LEVEL, mpx.clone());
    // The selected station replaces the ones near it.
    let is_free = |other: f64| (other - frequency).abs() > 350e3;
    let others = OTHERS.into_iter().filter(|station| is_free(station.0));
    const BASE_STATIONS: [(f64, f64, Network); 4] = [
        (763e6, 20.0, Network::Lte { cell: 0 }),
        (788e6, 15.0, Network::Lte { cell: 2 }),
        (882.6e6, 20.0, Network::Gsm),
        (951.2e6, 25.0, Network::Gsm),
    ];
    let tuner = BASE_STATIONS
        .into_iter()
        .fold(tuner, |tuner, (frequency, dbuv, network)| {
            tuner.with_base_station(frequency, dbuv, network)
        });
    others.fold(tuner, |tuner, (frequency, dbuv, pi, ps, tone)| {
        let mut mpx = mpx.clone();
        for tone_of_channel in mpx.left.iter_mut().chain(&mut mpx.right) {
            tone_of_channel.frequency = tone;
        }
        for rds in &mut mpx.rds {
            rds.program = Program {
                pi,
                ps,
                ..Default::default()
            };
        }
        tuner.with_station(frequency, dbuv, mpx)
    })
}

impl Source {
    /// `profiles` has the calibration of all receivers.
    pub fn open(settings: &Settings, profiles: &BTreeMap<String, Profile>) -> Result<Self, Error> {
        let profile = |name: &str| profiles.get(name).cloned().unwrap_or_default();
        let full_scale = settings.mpx_full_scale_khz * 1e3;
        match settings.source {
            SourceKind::SoundCard => {
                let card = SoundCard::open(
                    settings.sound_card.as_deref(),
                    settings.sound_card_rate,
                    full_scale,
                    settings.mpx_channel,
                )?;
                Ok(Self::SoundCard(Box::new(card)))
            }
            SourceKind::File => {
                let name = settings.file.as_ref();
                let path = Path::new(name.ok_or("Type the name of the file in the settings.")?);
                let is_wav = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
                Ok(if is_wav {
                    let file = MpxFile::open(path, full_scale, settings.mpx_channel)?;
                    Self::MpxFile(file, Pace::new())
                } else {
                    Self::SampleFile {
                        file: SampleFile::open(path)?,
                        pace: Pace::new(),
                        carrier_offset: settings.front_end().carrier_offset,
                    }
                })
            }
            SourceKind::Simulator => {
                let tuner = simulated_band(settings.frequency_mhz * 1e6);
                let mut source =
                    TunerSource::new(Box::new(tuner), SIMULATOR, profile(SIMULATOR), settings)?;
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
                let mut tuner = RtlSdr::open(&info)?;
                tuner.set_bias_tee(settings.bias_tee)?;
                let source = TunerSource::new(Box::new(tuner), name, profile(name), settings)?;
                Ok(Self::Tuner(source))
            }
        }
    }

    /// The next samples. `None` at the end of a file.
    pub fn read(&mut self) -> Result<Option<Samples>, Error> {
        let samples = match self {
            Self::Tuner(source) => {
                let block = source.tuner.read()?;
                Some(Samples::Receiver(block))
            }
            Self::SoundCard(card) => Some(Samples::Mpx(card.read()?)),
            Self::MpxFile(file, _) => file.read()?.map(Samples::Mpx),
            Self::SampleFile { file, .. } => file.read()?.map(Samples::Receiver),
        };
        let pace = match self {
            Self::Tuner(source) => source.pace.as_mut(),
            Self::SoundCard(_) => None,
            Self::MpxFile(_, pace) | Self::SampleFile { pace, .. } => Some(pace),
        };
        if let Some((pace, samples)) = pace.zip(samples.as_ref()) {
            pace.wait(duration(samples));
        }
        Ok(samples)
    }

    /// Duration of the lost samples in seconds.
    pub fn lost_seconds(&self) -> f64 {
        match self {
            Self::Tuner(tuner) => tuner.lost_seconds(),
            Self::SoundCard(card) => card.lost_seconds(),
            Self::MpxFile(..) | Self::SampleFile { .. } => 0.0,
        }
    }

    /// Frequency of the station relative to the center of the receiver signal.
    pub fn carrier_offset(&self) -> f64 {
        match self {
            Self::Tuner(tuner) => tuner.carrier_offset,
            Self::SampleFile { carrier_offset, .. } => *carrier_offset,
            Self::SoundCard(_) | Self::MpxFile(..) => 0.0,
        }
    }
}

impl TunerSource {
    fn new(
        tuner: Box<dyn Tuner>,
        name: &str,
        profile: Profile,
        settings: &Settings,
    ) -> Result<Self, Error> {
        let mut source = Self {
            tuner,
            name: name.to_owned(),
            profile,
            gain: 0.0,
            carrier_offset: 0.0,
            lost_before: 0.0,
            pace: None,
        };
        source.tune(settings)?;
        Ok(source)
    }

    /// Sets the clock correction, the frequency and the gain.
    pub fn tune(&mut self, settings: &Settings) -> Result<(), Error> {
        self.tuner.set_clock_error(self.ppm());
        let frequency = settings.frequency_mhz * 1e6;
        let center = frequency - settings.front_end().carrier_offset;
        self.carrier_offset = frequency - self.tuner.set_center(center)?;
        let index = match settings.gain {
            None => select_gain(self.tuner.as_mut())?,
            Some(wanted) => {
                let index = self.nearest_gain(wanted)?;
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

    /// Index of the available gain that is nearest to a value in dB.
    pub fn nearest_gain(&self, wanted: f64) -> Result<usize, Error> {
        let gains = self.tuner.gains();
        let distance = |n: usize| (gains[n] - wanted).abs();
        (0..gains.len())
            .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
            .ok_or_else(|| "the receiver has no gain settings".into())
    }

    pub fn gains(&self) -> &[f64] {
        self.tuner.gains()
    }

    /// Duration of the lost samples since the last call of [`Self::tune`].
    pub fn lost_seconds(&self) -> f64 {
        self.tuner.lost_seconds() - self.lost_before
    }

    /// Clock error that the program corrects.
    pub fn ppm(&self) -> f64 {
        self.profile.ppm.unwrap_or(0.0)
    }
}

/// Duration of a block in seconds.
pub fn duration(samples: &Samples) -> f64 {
    match samples {
        Samples::Receiver(bytes) => bytes.len() as f64 / 2.0 / INPUT_RATE,
        Samples::Mpx(mpx) => mpx.len() as f64 / MPX_RATE,
    }
}
