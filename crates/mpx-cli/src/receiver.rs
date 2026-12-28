//! The commands that use an RTL-SDR dongle.

use crate::session::{Options, ReceiverOptions, Session};
use clap::Args;
use mpx_dsp::Kernels;
use mpx_input::{Error, Profile, RtlSdr, SimulatedTuner, Tuner, select_gain};
use mpx_rtlsdr::{DeviceInfo, devices};
use mpx_sim::Preset;

/// Name of the simulated dongle.
const SIMULATOR: &str = "sim";
const SIMULATED_FREQUENCY: f64 = 100e6;
const SIMULATED_LEVEL: f64 = 65.0;

/// Selection of a dongle and its calibration.
#[derive(Args)]
pub struct DeviceOptions {
    /// Number or serial number of the dongle, or sim for a simulated one [default: the first one]
    #[arg(long)]
    device: Option<String>,
    /// Name of the calibration profile [default: the serial number]. This is necessary if you
    /// use more than one dongle with the same serial number
    #[arg(long)]
    profile: Option<String>,
    /// Supply 4.5 V to an antenna amplifier through the antenna connector
    #[arg(long)]
    bias_tee: bool,
}

impl DeviceOptions {
    fn find(&self) -> Result<DeviceInfo, Error> {
        let mut found = devices();
        let position = match &self.device {
            None if found.is_empty() => {
                return Err(
                    "there is no RTL-SDR dongle. Connect it, and see the README for the \
                            driver (Windows) or the udev rule (Linux)"
                        .into(),
                );
            }
            None => 0,
            Some(name) => found
                .iter()
                .position(|info| info.serial == *name)
                .or_else(|| {
                    let index: u32 = name.parse().ok()?;
                    found.iter().position(|info| info.index == index)
                })
                .ok_or_else(|| format!("there is no dongle '{name}'"))?,
        };
        Ok(found.swap_remove(position))
    }

    /// True for the simulated dongle.
    pub fn is_simulator(&self) -> bool {
        self.device.as_deref() == Some(SIMULATOR)
    }

    /// Name of the calibration profile for the selected dongle.
    pub fn profile_name(&self) -> Result<String, Error> {
        match (&self.profile, self.device.as_deref()) {
            (Some(name), _) => Ok(name.clone()),
            (None, Some(SIMULATOR)) => Ok(SIMULATOR.to_owned()),
            (None, _) => Ok(self.find()?.serial),
        }
    }

    /// Opens the dongle. Gives its profile and the name of the profile. The clock error `ppm`
    /// replaces the value of the profile.
    pub fn open(&self, ppm: Option<f64>) -> Result<(Box<dyn Tuner>, Profile, String), Error> {
        let name = self.profile_name()?;
        if self.is_simulator() {
            let mpx = Preset::find("station")
                .map(Preset::config)
                .unwrap_or_default();
            let tuner = SimulatedTuner::new(SIMULATED_FREQUENCY, SIMULATED_LEVEL, mpx);
            eprintln!(
                "Simulated dongle, with a station at {} MHz and {SIMULATED_LEVEL} dBµV",
                SIMULATED_FREQUENCY / 1e6
            );
            return Ok((Box::new(tuner), Profile::load(&name)?, name));
        }
        let info = self.find()?;
        let profile = Profile::load(&name)?;
        let ppm = ppm.or(profile.ppm).unwrap_or(0.0);
        let mut tuner = RtlSdr::open(&info, ppm)?;
        // The driver keeps the voltage on after the program ends, thus it is always set.
        tuner.set_bias_tee(self.bias_tee)?;
        eprintln!(
            "{} {} (serial number {}), profile '{name}', clock correction {ppm} ppm",
            info.manufacturer, info.product, info.serial
        );
        Ok((Box::new(tuner), profile, name))
    }
}

#[derive(Args)]
pub struct MeasureArguments {
    /// Frequency of the station in MHz
    frequency: f64,
    /// Gain in dB, or auto for the best value
    #[arg(long, default_value = "auto")]
    gain: String,
    /// Loss of cables and attenuators before the dongle in dB
    #[arg(long, default_value_t = 0.0)]
    loss: f64,
    /// Error of the dongle clock in ppm [default: from the profile]
    #[arg(long, allow_negative_numbers = true)]
    ppm: Option<f64>,
    #[command(flatten)]
    device: DeviceOptions,
    #[command(flatten)]
    receiver: ReceiverOptions,
    #[command(flatten)]
    options: Options,
}

pub fn show_devices() {
    let found = devices();
    if found.is_empty() {
        println!("There is no RTL-SDR dongle.");
    }
    for info in found {
        println!(
            "{}: {} {}, serial number {} ({})",
            info.index, info.manufacturer, info.product, info.serial, info.name
        );
    }
}

/// Checks a frequency in MHz and gives it in Hz.
pub fn valid_frequency(mhz: f64) -> Result<f64, Error> {
    if (24.0..=1700.0).contains(&mhz) {
        Ok(mhz * 1e6)
    } else {
        Err("the frequency must be from 24 to 1700 MHz".into())
    }
}

/// Sets the gain and gives its index.
fn set_gain(tuner: &mut dyn Tuner, gain: &str) -> Result<usize, Error> {
    if gain == "auto" {
        return select_gain(tuner);
    }
    let wanted: f64 = gain
        .parse()
        .map_err(|_| format!("'{gain}' is not a gain in dB"))?;
    let index = (0..tuner.gains().len())
        .min_by(|&a, &b| {
            let distance = |n: usize| (tuner.gains()[n] - wanted).abs();
            distance(a).total_cmp(&distance(b))
        })
        .ok_or("the receiver has no gain settings")?;
    tuner.set_gain(index)?;
    tuner.settle()?;
    Ok(index)
}

pub fn measure(arguments: &MeasureArguments, kernels: Kernels) -> Result<(), Error> {
    let frequency = valid_frequency(arguments.frequency)?;
    let mut front_end = arguments.receiver.front_end()?;
    let (mut tuner, profile, _) = arguments.device.open(arguments.ppm)?;
    let ppm = arguments.ppm.or(profile.ppm).unwrap_or(0.0);
    // The signal processing corrects the difference to the real frequency of the tuner.
    let center = tuner.set_center(frequency - front_end.carrier_offset)?;
    front_end.carrier_offset = frequency - center;
    front_end.correct_rtl_filter = !arguments.device.is_simulator();
    let mut session = Session::new(kernels, &arguments.options, front_end, ppm)?;
    let index = set_gain(tuner.as_mut(), &arguments.gain)?;
    let gain = tuner.gains()[index];
    eprintln!(
        "{} MHz, dongle tuned to {:.3} MHz, gain {gain:.1} dB",
        arguments.frequency,
        center / 1e6
    );

    let lost_before = tuner.lost_seconds();
    loop {
        session.add_receiver_samples(&tuner.read()?);
        let is_end = session.is_complete();
        let lost_seconds = tuner.lost_seconds() - lost_before;
        session.update(is_end, |dbfs, input| {
            input.gain = Some(gain);
            input.lost_seconds = lost_seconds;
            input.level = profile
                .level
                .as_ref()
                .and_then(|level| level.input_level(dbfs, gain, frequency, arguments.loss));
        })?;
        if is_end {
            return Ok(());
        }
    }
}
