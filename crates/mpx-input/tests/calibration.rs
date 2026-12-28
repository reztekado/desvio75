//! Tests the calibration with a simulated receiver that has gain errors.

use mpx_dsp::{Kernels, SimdLevel};
use mpx_input::calibration::sweep_gains;
use mpx_input::profile::{FrequencyPoint, LevelCalibration};
use mpx_input::simulator::{FULL_SCALE_DBUV, GAINS};
use mpx_input::{GainTableBuilder, LevelStatus, SimulatedTuner, Tuner, measure_tone, select_gain};
use mpx_sim::{MpxConfig, Preset};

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

#[test]
fn full_calibration_finds_the_real_gains() {
    let mut builder = GainTableBuilder::new(&GAINS);
    let mut nominal_input = 60.0;
    let mut sweeps = 0;
    loop {
        // The steps of the generator have an error, but the first level is exact.
        let step_error = [0.0, 0.4, -0.3, 0.2, 0.0, 0.0][sweeps];
        let mut dongle = dongle(nominal_input + step_error, MpxConfig::default());
        let readings = sweep_gains(&mut dongle, &kernels(), CARRIER, |_, _| {}).unwrap();
        let result = builder.add_sweep(nominal_input, &readings).unwrap();
        println!("{nominal_input} dBµV: {result:?}");
        if let Some(error) = result.step_error {
            assert!((error - step_error).abs() < 0.1, "{error}");
            assert!(result.spread < 0.15);
        }
        sweeps += 1;
        match builder.next_inputs().first() {
            Some(next) => nominal_input = next.round(),
            None => break,
        }
        assert!(sweeps < 6);
    }
    for (index, correction) in builder.corrections().iter().enumerate() {
        let expected = FULL_SCALE_DBUV - SimulatedTuner::real_gain(index);
        let error = correction.unwrap() - expected;
        println!("gain {}: error {error:+.3} dB", GAINS[index]);
        assert!(error.abs() < 0.12, "gain {}: {error}", GAINS[index]);
    }

    // The level of an FM station with this calibration. A tone was used for the calibration.
    let calibration = LevelCalibration {
        date: String::new(),
        generator_uncertainty: 1.0,
        gains: GAINS.to_vec(),
        corrections: builder.corrections().to_vec(),
        points: vec![FrequencyPoint {
            frequency: 98e6,
            correction: 0.0,
        }],
    };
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
        println!(
            "{input} dBµV: {:.2} dBµV with gain {}",
            level.dbuv, GAINS[index]
        );
        assert_eq!(level.status, LevelStatus::Calibrated);
        assert!((level.dbuv - input).abs() < 0.2);
    }
}

#[test]
fn tone_measurement_is_accurate() {
    let mut dongle = dongle(70.0, MpxConfig::default());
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
