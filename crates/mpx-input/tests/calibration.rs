//! Tests the calibration with a simulated receiver that has gain errors.

use mpx_dsp::{FrontEndConfig, Kernels, SimdLevel};
use mpx_input::profile::LevelCalibration;
use mpx_input::simulator::{FULL_SCALE_DBUV, GAINS};
use mpx_input::{
    Error, Generator, LevelCalibrator, LevelPlan, LevelStatus, SimulatedTuner, Tuner, clock_error,
    measure_tone, select_gain,
};
use mpx_meter::{Analyzer, AnalyzerConfig};
use mpx_sim::{MpxConfig, Preset};
use std::sync::{Arc, Mutex};

const CARRIER: f64 = 300e3;

/// The generator has a small frequency error.
fn dongle(input_dbuv: f64, mpx: MpxConfig) -> SimulatedTuner {
    let mut dongle = SimulatedTuner::new(98e6 + 317.0, input_dbuv, mpx);
    dongle.set_center(98e6 - CARRIER).unwrap();
    dongle
}

fn kernels() -> Kernels {
    Kernels::for_level(SimdLevel::highest()).unwrap()
}

/// A dongle that is connected to a generator with errors.
struct Bench {
    dongle: SimulatedTuner,
    /// Error of each new level in dB.
    level_errors: Vec<f64>,
    levels: Vec<f64>,
}

impl Bench {
    fn new(level_errors: &[f64]) -> Self {
        Self {
            dongle: dongle(0.0, MpxConfig::default()),
            level_errors: level_errors.to_vec(),
            levels: Vec::new(),
        }
    }
}

impl Tuner for Bench {
    fn set_center(&mut self, frequency: f64) -> Result<f64, Error> {
        self.dongle.set_center(frequency)
    }
    fn gains(&self) -> &[f64] {
        self.dongle.gains()
    }
    fn set_gain(&mut self, index: usize) -> Result<(), Error> {
        self.dongle.set_gain(index)
    }
    fn read(&mut self) -> Result<Vec<u8>, Error> {
        self.dongle.read()
    }
    fn settle(&mut self) -> Result<(), Error> {
        Ok(())
    }
    fn set_clock_error(&mut self, _: f64) {}

    fn simulate_generator(&mut self, frequency: f64, input_dbuv: f64) {
        if !self.levels.contains(&input_dbuv) {
            self.levels.push(input_dbuv);
        }
        let index = self.levels.iter().position(|&level| level == input_dbuv);
        let error = index.and_then(|n| self.level_errors.get(n)).unwrap_or(&0.0);
        self.dongle
            .simulate_generator(frequency + 317.0, input_dbuv + error);
    }
}

/// Accepts all proposals of the calibrator after the first levels, which can be wrong.
fn calibrate(plan: LevelPlan, first_levels: &[f64], bench: &mut Bench) -> LevelCalibration {
    let front_end = FrontEndConfig::default();
    let mut calibrator = LevelCalibrator::new(plan, front_end, &GAINS).unwrap();
    let mut first_levels = first_levels.iter();
    for _ in 0..30 {
        let proposal = calibrator.progress().level_dbm;
        let level = first_levels.next().copied().unwrap_or(proposal);
        calibrator.begin(level).unwrap();
        while calibrator.progress().is_measuring {
            calibrator.advance(bench, &kernels()).unwrap();
        }
        println!("{level} dBm: {:?}", calibrator.progress().message);
        if let Some(result) = calibrator.result("2026-12-28".to_owned()) {
            result.gains.iter().zip(&result.corrections).for_each(|g| {
                println!("{g:?}");
            });
            return result;
        }
    }
    panic!("the calibration does not end");
}

#[test]
fn full_calibration_finds_the_real_gains() {
    let mut bench = Bench::new(&[0.0, 0.4, -0.3, 0.2]);
    let calibration = calibrate(LevelPlan::default(), &[], &mut bench);
    assert_eq!(calibration.points.len(), 5);
    for (index, &gain) in GAINS.iter().enumerate() {
        for frequency in [88e6, 95e6, 108e6] {
            let dbfs = 62.0 - FULL_SCALE_DBUV
                + SimulatedTuner::real_gain(index)
                + SimulatedTuner::response(frequency);
            let level = calibration.input_level(dbfs, gain, frequency, 0.0).unwrap();
            assert!((level.dbuv - 62.0).abs() < 0.12, "{gain} dB: {level:?}");
            assert_eq!(level.status, LevelStatus::Calibrated);
        }
    }

    // The level of an FM station with this calibration. A tone was used for the calibration.
    let mpx = Preset::find("station").unwrap().config();
    for input in [45.0, 70.0, 90.0] {
        let mut dongle = dongle(input, mpx.clone());
        let index = select_gain(&mut dongle).unwrap();
        let mut power = 0.0;
        let mut count = 0;
        let block = dongle.read().unwrap();
        for pair in block.as_chunks::<2>().0 {
            let [i, q] = pair.map(|x| (f64::from(x) - 127.5) / 127.5);
            power += i * i + q * q;
            count += 1;
        }
        let dbfs = 10.0 * (power / f64::from(count)).log10();
        let level = calibration
            .input_level(dbfs, GAINS[index], 98e6, 0.0)
            .unwrap();
        assert_eq!(level.status, LevelStatus::Calibrated);
        assert!((level.dbuv - input).abs() < 0.2);
    }
}

/// Stores the values that the program sets.
struct Recorder(Arc<Mutex<Vec<(f64, f64)>>>);

impl Generator for Recorder {
    fn set(&mut self, frequency_mhz: f64, level_dbm: f64) -> Result<(), Error> {
        self.0.lock().unwrap().push((frequency_mhz, level_dbm));
        Ok(())
    }
}

fn automatic(bench: &mut Bench) -> (Result<LevelCalibration, Error>, Vec<(f64, f64)>) {
    let settings = Arc::default();
    let front_end = FrontEndConfig::default();
    let mut calibrator = LevelCalibrator::new(LevelPlan::default(), front_end, &GAINS)
        .unwrap()
        .with_generator(Box::new(Recorder(Arc::clone(&settings))));
    let mut result = Ok(());
    while calibrator.is_active() && result.is_ok() {
        result = calibrator.advance(bench, &kernels());
    }
    let result = result.map(|()| calibrator.result(String::new()).unwrap());
    let settings = settings.lock().unwrap().clone();
    (result, settings)
}

#[test]
fn program_controls_the_generator() {
    let (result, settings) = automatic(&mut Bench::new(&[]));
    println!("{settings:?}");
    assert!(result.unwrap().corrections.iter().all(Option::is_some));
    let part_2 = &settings[settings.len() - 5..];
    assert_eq!(
        part_2.iter().map(|s| s.0).collect::<Vec<_>>(),
        LevelPlan::default().points_mhz
    );
    assert!(settings.iter().all(|s| (-76.0..=-6.0).contains(&s.1)));
}

/// For example without the cable between the generator and the dongle.
#[test]
fn automatic_calibration_stops_without_a_signal() {
    let (result, settings) = automatic(&mut Bench::new(&[-200.0]));
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Check the connection")
    );
    assert_eq!(settings.len(), 3);
}

#[test]
fn calibration_continues_after_a_wrong_level() {
    // The first level is too low, thus the calibrator must ask again.
    let calibration = calibrate(LevelPlan::default(), &[-120.0, -50.0], &mut Bench::new(&[]));
    assert!(calibration.corrections.iter().all(Option::is_some));
}

#[test]
fn calibration_ends_if_the_generator_has_a_small_range() {
    let plan = LevelPlan {
        highest_dbm: -40.0,
        points_mhz: vec![98.0],
        ..Default::default()
    };
    let calibration = calibrate(plan, &[], &mut Bench::new(&[]));
    // The level is not sufficient for the lowest gains, but the high gains are measured.
    assert_eq!(calibration.corrections[0], None);
    assert!(calibration.corrections[GAINS.len() - 1].is_some());
    let level = calibration.input_level(-10.0, 0.0, 98e6, 0.0).unwrap();
    assert_eq!(level.status, LevelStatus::Estimated);
    // The program knows only the nominal gain, which has a large error for a small gain.
    assert!((level.dbuv - (FULL_SCALE_DBUV - 10.0)).abs() < 7.0);
}

/// The measurements see the signal after the correction of the filter in the receiver chip.
#[test]
fn calibration_includes_the_filter_correction() {
    let result = |correct_rtl_filter| {
        let front_end = FrontEndConfig {
            correct_rtl_filter,
            carrier_offset: 750e3,
            ..Default::default()
        };
        let plan = LevelPlan {
            points_mhz: vec![98.0],
            ..Default::default()
        };
        let mut calibrator = LevelCalibrator::new(plan, front_end, &GAINS[..1]).unwrap();
        for _ in 0..2 {
            calibrator.begin(-10.0).unwrap();
            calibrator
                .advance(&mut Bench::new(&[]), &kernels())
                .unwrap();
        }
        (calibrator.result(String::new()).unwrap(), front_end)
    };
    let (without, _) = result(false);
    let (with, front_end) = result(true);
    let change = without.corrections[0].unwrap() - with.corrections[0].unwrap();
    assert!((change - front_end.corrected_loss_db()).abs() < 1e-3);
    assert!(change > 0.3, "{change}");
}

#[test]
fn wrong_plans_are_rejected() {
    let wrong: [fn(&mut LevelPlan); 5] = [
        |p| p.frequency_mhz = 5.0,
        |p| p.points_mhz.clear(),
        |p| p.loss_db = f64::NAN,
        |p| p.lowest_dbm = 0.0,
        |p| p.start_dbm = -100.0,
    ];
    for change in wrong {
        let mut plan = LevelPlan::default();
        change(&mut plan);
        assert!(LevelCalibrator::new(plan, FrontEndConfig::default(), &GAINS).is_err());
    }
}

#[test]
fn clock_error_is_found_from_the_offset() {
    let frequency = 100e6;
    // The second round uses the result of the first one.
    let mut ppm = 0.0;
    for _ in 0..2 {
        let mut dongle =
            SimulatedTuner::new(frequency, 65.0, MpxConfig::default()).with_clock_error(-2.14);
        dongle.set_clock_error(ppm);
        dongle.set_gain(14).unwrap();
        let center = dongle.set_center(frequency - CARRIER).unwrap();
        let front_end = FrontEndConfig {
            carrier_offset: frequency - center,
            ..Default::default()
        };
        let config = AnalyzerConfig {
            front_end,
            ..Default::default()
        };
        let mut analyzer = Analyzer::new(kernels(), &config);
        for _ in 0..150 {
            analyzer.process_u8(&dongle.read().unwrap());
        }
        let offset = analyzer.report().carrier_offset.unwrap();
        ppm = clock_error(ppm, offset, frequency);
        println!("offset {offset:.2} Hz, clock error {ppm:.4} ppm");
        assert!((ppm + 2.14).abs() < 0.01, "{ppm}");
    }
}

#[test]
fn tone_measurement_is_accurate() {
    let mut dongle = dongle(60.0, MpxConfig::default());
    dongle.set_gain(10).unwrap();
    let reading = measure_tone(&mut dongle, &kernels(), CARRIER).unwrap();
    assert!(
        (reading.dbfs - dongle.level_dbfs()).abs() < 0.02,
        "{reading:?}"
    );
    assert!((reading.offset - 317.0).abs() < 80.0);
    assert_eq!(reading.problem(), None);
}

#[test]
fn unsuitable_levels_are_rejected() {
    for (input, gain, text) in [
        (100.0, 20, "too high"),
        (60.0, 0, "too low"),
        (-20.0, 28, "no clear tone"),
    ] {
        let mut dongle = dongle(input, MpxConfig::default());
        dongle.set_gain(gain).unwrap();
        let reading = measure_tone(&mut dongle, &kernels(), CARRIER).unwrap();
        let problem = reading.problem().unwrap_or("no problem");
        assert!(problem.contains(text), "{input}: {problem}, {reading:?}");
    }
}

#[test]
fn automatic_gain_uses_the_converter_well() {
    for input in [20.0, 50.0, 80.0, 100.0, 115.0] {
        let mut dongle = dongle(input, Preset::find("station").unwrap().config());
        let index = select_gain(&mut dongle).unwrap();
        let level = dongle.level_dbfs();
        println!("{input} dBµV: gain {}, {level:.1} dBFS", GAINS[index]);
        match input as i32 {
            20 => assert_eq!(index, GAINS.len() - 1),
            // This level is too high for all gains.
            100 | 115 => assert_eq!(index, 0),
            _ => assert!((-10.0..-2.0).contains(&level)),
        }
    }
}

/// The attenuator of 30 dB also gives a full calibration, with the levels of a tinySA.
#[test]
fn large_attenuator_is_possible() {
    let plan = LevelPlan {
        loss_db: 30.0,
        ..Default::default()
    };
    let calibration = calibrate(plan, &[], &mut Bench::new(&[]));
    assert!(calibration.corrections.iter().all(Option::is_some));
}

/// A dongle can need only -38.5 dBm for the full range with the lowest gain, as a measurement of
/// S. Simon shows (simonsdialogs.com, September 2014). This is 29 dB less than in the simulation.
/// Not all gains are then possible with the levels of a tinySA, but the calibration must end.
#[test]
fn sensitive_dongle_can_be_calibrated() {
    const FULL_SCALE: f64 = 107.0 - 38.5;
    for loss_db in [0.0, 10.0, 20.0, 30.0] {
        let mut bench = Bench::new(&[]);
        bench.dongle = dongle(0.0, MpxConfig::default()).with_full_scale(FULL_SCALE);
        let plan = LevelPlan {
            loss_db,
            ..Default::default()
        };
        let calibration = calibrate(plan, &[], &mut bench);
        let measured = calibration.corrections.iter().flatten().count();
        println!("{loss_db} dB: {measured} gains");
        assert!(measured >= 16, "{loss_db} dB: {measured}");
        for (index, &gain) in GAINS.iter().enumerate() {
            let dbfs = 30.0 - FULL_SCALE + SimulatedTuner::real_gain(index);
            let level = calibration.input_level(dbfs, gain, 98e6, 0.0).unwrap();
            let limit = match level.status {
                LevelStatus::Calibrated => 0.12,
                LevelStatus::Estimated => 3.1,
            };
            assert!((level.dbuv - 30.0).abs() < limit, "{gain} dB: {level:?}");
        }
    }
}
