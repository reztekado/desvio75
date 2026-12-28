//! The calibration commands.

use crate::receiver::{DeviceOptions, valid_frequency};
use clap::{Args, Subcommand};
use mpx_dsp::{FrontEndConfig, Kernels};
use mpx_input::calibration::sweep_gains;
use mpx_input::profile::{FrequencyPoint, LevelCalibration};
use mpx_input::{
    DBUV_MINUS_DBM, Error, GainTableBuilder, Profile, ToneReading, Tuner, measure_tone, select_gain,
};
use mpx_meter::{Analyzer, AnalyzerConfig};
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Subcommand)]
pub enum CalibrateCommand {
    /// Calibrate the input level in dBµV with a signal generator, for example a tinySA
    Level(LevelArguments),
    /// Measure the clock error with a signal of a known frequency
    Frequency(FrequencyArguments),
    /// Store a known clock error
    Clock {
        /// Clock error in ppm. A negative value is a clock that is too slow
        #[arg(allow_negative_numbers = true)]
        ppm: f64,
        #[command(flatten)]
        device: DeviceOptions,
    },
    /// Show the stored calibration
    Show {
        /// Name of the profile. Usually, this is the serial number of the dongle
        profile: String,
    },
}

#[derive(Args)]
pub struct LevelArguments {
    /// Frequency in MHz for the measurement of all gains
    #[arg(long, default_value_t = 98.0)]
    frequency: f64,
    /// Frequencies in MHz for the frequency response
    #[arg(long, value_delimiter = ',', default_value = "88,93,98,103,108")]
    points: Vec<f64>,
    /// Loss of the attenuator and the cable between the generator and the dongle in dB
    #[arg(long)]
    loss: f64,
    /// Uncertainty of the generator level in dB
    #[arg(long, default_value_t = 2.0)]
    uncertainty: f64,
    /// First level of the generator in dBm
    #[arg(long, default_value_t = -50.0, allow_negative_numbers = true)]
    start: f64,
    /// Lowest level of the generator in dBm
    #[arg(long, default_value_t = -76.0, allow_negative_numbers = true)]
    lowest: f64,
    /// Highest level of the generator in dBm
    #[arg(long, default_value_t = -6.0, allow_negative_numbers = true)]
    highest: f64,
    #[command(flatten)]
    device: DeviceOptions,
}

#[derive(Args)]
pub struct FrequencyArguments {
    /// Frequency of the signal in MHz. The signal must be more accurate than the dongle
    frequency: f64,
    /// Measurement time
    #[arg(long, default_value_t = 20.0)]
    seconds: f64,
    #[command(flatten)]
    device: DeviceOptions,
}

pub fn run(command: &CalibrateCommand, kernels: Kernels) -> Result<(), Error> {
    match command {
        CalibrateCommand::Level(arguments) => calibrate_level(arguments, kernels),
        CalibrateCommand::Frequency(arguments) => calibrate_frequency(arguments, kernels),
        CalibrateCommand::Clock { ppm, device } => store_clock_error(*ppm, device),
        CalibrateCommand::Show { profile } => show(profile),
    }
}

/// Frequency of the generator tone relative to the center of the receiver signal.
fn carrier_offset() -> f64 {
    FrontEndConfig::default().carrier_offset
}

/// The person who operates the generator.
trait Operator {
    /// Shows a text and waits for a line.
    fn ask(&mut self, text: &str) -> Result<String, Error>;

    /// Asks for the generator level. An empty line accepts the proposal.
    fn ask_level(&mut self, proposal: f64) -> Result<f64, Error> {
        loop {
            let answer = self.ask(&format!(
                "\nSet the generator to {proposal:.0} dBm and press Enter, \
                 or type a different level: "
            ))?;
            if answer.is_empty() {
                return Ok(proposal);
            }
            match answer.replace(',', ".").parse() {
                Ok(level) => return Ok(level),
                Err(_) => println!("'{answer}' is not a level in dBm."),
            }
        }
    }
}

/// Uses the terminal.
struct Terminal;

impl Operator for Terminal {
    fn ask(&mut self, text: &str) -> Result<String, Error> {
        print!("{text}");
        std::io::stdout().flush()?;
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            return Err("the calibration was stopped. Nothing was saved".into());
        }
        Ok(line.trim().to_owned())
    }
}

fn show_reading(name: &str, reading: &ToneReading) {
    println!(
        "  {name:<12} {:7.2} dBFS, S/N {:5.1} dB, frequency {:+6.0} Hz{}",
        reading.dbfs,
        reading.snr,
        reading.offset,
        reading
            .problem()
            .map_or_else(String::new, |problem| format!("  not used: {problem}"))
    );
}

fn calibrate_level(arguments: &LevelArguments, kernels: Kernels) -> Result<(), Error> {
    let (mut tuner, mut profile, name) = arguments.device.open(None)?;
    let calibration = level_dialog(arguments, &kernels, tuner.as_mut(), &mut Terminal)?;
    profile.level = Some(calibration);
    let path = profile.save(&name)?;
    println!("\nThe calibration is saved in {}.", path.display());
    show_profile(&profile);
    Ok(())
}

fn level_dialog(
    arguments: &LevelArguments,
    kernels: &Kernels,
    tuner: &mut dyn Tuner,
    operator: &mut dyn Operator,
) -> Result<LevelCalibration, Error> {
    let frequency = valid_frequency(arguments.frequency)?;
    let mut points = arguments.points.clone();
    points.sort_by(f64::total_cmp);
    points.dedup();
    for &point in &points {
        valid_frequency(point)?;
    }
    if arguments.lowest >= arguments.highest {
        return Err("the lowest level must be below the highest level".into());
    }
    let gains = tuner.gains().to_vec();

    println!(
        "\nLevel calibration\n\n\
         1. Let the generator and the dongle become warm for 10 minutes.\n\
         2. Connect: generator -> attenuator (10 dB is best) -> cable -> dongle.\n\
         3. Loss of the attenuator and the cable: {} dB.\n\
         4. Set the generator to a sine wave without modulation.\n\n\
         For a tinySA Basic, use the low output (-76 to -6 dBm).",
        arguments.loss
    );

    let to_input = |dbm: f64| dbm + DBUV_MINUS_DBM - arguments.loss;
    let to_generator = |dbuv: f64| {
        let dbm = dbuv - DBUV_MINUS_DBM + arguments.loss;
        dbm.round().clamp(arguments.lowest, arguments.highest)
    };

    println!(
        "\n--- Part 1: all gain settings at {} MHz ---",
        arguments.frequency
    );
    println!("Set the generator to {} MHz.", arguments.frequency);
    tuner.set_center(frequency - carrier_offset())?;
    let mut builder = GainTableBuilder::new(&gains);
    let mut proposal = arguments.start;
    let mut used_levels = Vec::new();
    loop {
        let level = operator.ask_level(proposal)?;
        let readings = sweep_gains(tuner, kernels, carrier_offset(), |index, reading| {
            show_reading(&format!("{:.1} dB", gains[index]), reading);
        })?;
        match builder.add_sweep(to_input(level), &readings) {
            Ok(result) => {
                println!("New gain settings: {}.", result.new_gains);
                if let Some(error) = result.step_error {
                    println!(
                        "Step error of the generator: {error:+.2} dB. Linearity: {:.2} dB.",
                        result.spread
                    );
                }
                used_levels.push(level);
            }
            Err(error) => {
                println!("This sweep is not used: {error}.");
                println!("Check the connection, the frequency and the level.");
                continue;
            }
        }
        // A level that was used before cannot give new results.
        let next = builder
            .next_inputs()
            .into_iter()
            .map(to_generator)
            .find(|level| !used_levels.contains(level));
        match next {
            Some(next) => proposal = next,
            None => break,
        }
    }
    if builder.corrections().contains(&None) {
        println!("The generator cannot supply the level for some gain settings.");
        println!("The program will estimate them.");
    }

    println!("\n--- Part 2: frequency response ---");
    // The first sweep has the absolute level, thus the same level is used here.
    let level = operator.ask_level(used_levels[0])?;
    let input = to_input(level);
    let index = builder
        .gain_for(input)
        .ok_or("no gain setting is applicable to this level")?;
    tuner.set_gain(index)?;
    let gain_correction = builder.corrections()[index].unwrap_or_default();
    let mut results = Vec::new();
    for point in points {
        tuner.set_center(point * 1e6 - carrier_offset())?;
        loop {
            operator.ask(&format!(
                "Set the generator to {point} MHz and press Enter: "
            ))?;
            tuner.settle()?;
            let reading = measure_tone(tuner, kernels, carrier_offset())?;
            show_reading(&format!("{point} MHz"), &reading);
            if reading.problem().is_none() {
                results.push(FrequencyPoint {
                    frequency: point * 1e6,
                    correction: input - reading.dbfs - gain_correction,
                });
                break;
            }
        }
    }
    Ok(LevelCalibration {
        date: today(),
        generator_uncertainty: arguments.uncertainty,
        gains,
        corrections: builder.corrections().to_vec(),
        points: results,
    })
}

fn calibrate_frequency(arguments: &FrequencyArguments, kernels: Kernels) -> Result<(), Error> {
    const MIN_SECONDS: f64 = 5.0;
    let frequency = valid_frequency(arguments.frequency)?;
    let (mut tuner, mut profile, name) = arguments.device.open(Some(0.0))?;
    let center = tuner.set_center(frequency - carrier_offset())?;
    select_gain(tuner.as_mut())?;
    let config = AnalyzerConfig {
        front_end: FrontEndConfig {
            carrier_offset: frequency - center,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut analyzer = Analyzer::new(kernels, &config);
    let mut offsets = Vec::new();
    let mut samples = 0;
    while (samples as f64) < arguments.seconds.max(MIN_SECONDS) * mpx_dsp::frontend::INPUT_RATE {
        let block = tuner.read()?;
        samples += block.len() / 2;
        analyzer.process_u8(&block);
        offsets.extend(analyzer.report().carrier_offset);
    }
    let report = analyzer.report();
    if !report.reflection.is_some_and(|r| r.carrier_present) || offsets.is_empty() {
        return Err("there is no carrier at this frequency".into());
    }
    let offset = offsets.iter().sum::<f64>() / offsets.len() as f64;
    // With a clock that is too fast, the tuner frequency is too high and the signal appears at a
    // frequency that is too low.
    let ppm = -offset / frequency * 1e6;
    println!("Measured offset: {offset:+.1} Hz. Clock error: {ppm:+.2} ppm.");
    println!(
        "The dongle RTL-SDR Blog V3 has a specified error of 1 ppm. Save this value only if the \
         frequency of the signal is more accurate."
    );
    if Terminal.ask("Save it? (y/n) ")?.eq_ignore_ascii_case("y") {
        profile.ppm = Some((ppm * 100.0).round() / 100.0);
        println!("Saved in {}.", profile.save(&name)?.display());
    }
    Ok(())
}

fn store_clock_error(ppm: f64, device: &DeviceOptions) -> Result<(), Error> {
    /// Dongles without a temperature-compensated clock can have errors of this size.
    const MAX_PPM: f64 = 200.0;
    if ppm.is_nan() || ppm.abs() > MAX_PPM {
        return Err(format!("the clock error must be from -{MAX_PPM} to {MAX_PPM} ppm").into());
    }
    let name = device.profile_name()?;
    let mut profile = Profile::load(&name)?;
    profile.ppm = Some(ppm);
    let path = profile.save(&name)?;
    println!("Clock error {ppm} ppm saved in {}.", path.display());
    Ok(())
}

fn show(name: &str) -> Result<(), Error> {
    println!("{}", Profile::path(name)?.display());
    show_profile(&Profile::load(name)?);
    Ok(())
}

fn show_profile(profile: &Profile) {
    match profile.ppm {
        Some(ppm) => println!("Clock correction: {ppm} ppm"),
        None => println!("Clock correction: none"),
    }
    let Some(level) = &profile.level else {
        println!("Level: not calibrated");
        return;
    };
    println!(
        "Level: calibrated on {}, generator uncertainty {} dB",
        level.date, level.generator_uncertainty
    );
    println!("\n  Gain dB   Input level for 0 dBFS   Real gain change");
    let first = level.corrections.iter().flatten().next().copied();
    for (gain, correction) in level.gains.iter().zip(&level.corrections) {
        match correction.zip(first) {
            Some((correction, first)) => {
                println!(
                    "  {gain:7.1}   {correction:17.2} dBµV   {:13.2} dB",
                    first - correction
                );
            }
            None => println!("  {gain:7.1}   not measured"),
        }
    }
    println!("\n  Frequency MHz   Correction");
    for point in &level.points {
        println!(
            "  {:13.1}   {:+7.2} dB",
            point.frequency / 1e6,
            point.correction
        );
    }
}

/// Date in UTC.
fn today() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let (year, month, day) = mpx_meter::rds::date_of_unix_day((seconds / 86_400) as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use mpx_dsp::SimdLevel;
    use mpx_input::LevelStatus;
    use mpx_input::simulator::{FULL_SCALE_DBUV, GAINS, SimulatedTuner};
    use mpx_sim::MpxConfig;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        level: LevelArguments,
    }

    /// Dongle that is connected to the generator of the simulated operator.
    struct SharedTuner(Rc<RefCell<SimulatedTuner>>);

    impl Tuner for SharedTuner {
        fn set_center(&mut self, frequency: f64) -> Result<f64, Error> {
            self.0.borrow_mut().set_center(frequency)
        }
        fn gains(&self) -> &[f64] {
            &GAINS
        }
        fn set_gain(&mut self, index: usize) -> Result<(), Error> {
            self.0.borrow_mut().set_gain(index)
        }
        fn read(&mut self) -> Result<Vec<u8>, Error> {
            self.0.borrow_mut().read()
        }
        fn settle(&mut self) -> Result<(), Error> {
            Ok(())
        }
    }

    /// Reads the instructions and sets the generator.
    struct SimulatedOperator {
        tuner: Rc<RefCell<SimulatedTuner>>,
        frequency: f64,
        dbm: f64,
        loss: f64,
        questions: usize,
    }

    impl Operator for SimulatedOperator {
        fn ask(&mut self, text: &str) -> Result<String, Error> {
            self.questions += 1;
            assert!(self.questions < 30, "the dialog does not end");
            let value: f64 = text
                .split("to ")
                .nth(1)
                .and_then(|rest| rest.split(' ').next()?.parse().ok())
                .expect("an instruction with a value");
            let mut answer = String::new();
            if text.contains("MHz") {
                self.frequency = value * 1e6;
            } else if self.questions == 1 {
                // The first answers are a text with an error and a level that is too low.
                answer = "abc".to_owned();
            } else if self.questions == 2 {
                self.dbm = -120.0;
                answer = "-120".to_owned();
            } else {
                self.dbm = value;
            }
            let input = self.dbm + DBUV_MINUS_DBM - self.loss;
            self.tuner.borrow_mut().set_input(self.frequency, input);
            Ok(answer)
        }
    }

    fn calibrate(options: &[&str]) -> LevelCalibration {
        let all = ["test", "--loss", "10.5"].iter().chain(options);
        let arguments = Cli::parse_from(all).level;
        let tuner = SimulatedTuner::new(98e6, 0.0, MpxConfig::default());
        let tuner = Rc::new(RefCell::new(tuner));
        let mut operator = SimulatedOperator {
            tuner: Rc::clone(&tuner),
            frequency: 98e6,
            dbm: 0.0,
            loss: 10.5,
            questions: 0,
        };
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        level_dialog(&arguments, &kernels, &mut SharedTuner(tuner), &mut operator).unwrap()
    }

    #[test]
    fn full_dialog_calibrates_all_gains_and_frequencies() {
        let calibration = calibrate(&[]);
        for (index, &gain) in GAINS.iter().enumerate() {
            for frequency in [88e6, 95e6, 108e6] {
                let dbfs = 62.0 - FULL_SCALE_DBUV
                    + SimulatedTuner::real_gain(index)
                    + SimulatedTuner::response(frequency);
                let level = calibration.input_level(dbfs, gain, frequency, 0.0).unwrap();
                assert!((level.dbuv - 62.0).abs() < 0.05, "{gain} dB: {level:?}");
                assert_eq!(level.status, LevelStatus::Calibrated);
            }
        }
    }

    #[test]
    fn dialog_ends_if_the_generator_has_a_small_range() {
        let calibration = calibrate(&["--highest", "-40", "--points", "98"]);
        // The level is not sufficient for the lowest gains, but the high gains are measured.
        assert_eq!(calibration.corrections[0], None);
        assert!(calibration.corrections[GAINS.len() - 1].is_some());
        let level = calibration.input_level(-10.0, 0.0, 98e6, 0.0).unwrap();
        assert_eq!(level.status, LevelStatus::Estimated);
        assert!((level.dbuv - (FULL_SCALE_DBUV - 10.0)).abs() < 3.5);
    }
}
