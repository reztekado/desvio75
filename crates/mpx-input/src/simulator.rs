//! Simulated dongle with gain errors and noise, for tests and exercises without hardware.

use crate::Error;
use crate::tuner::{Tuner, corrected_frequency};
use mpx_dsp::frontend::INPUT_RATE;
use mpx_sim::{FmConfig, FmGenerator, MpxConfig, Noise};

/// Nominal gains of the R820T tuner in dB.
pub const GAINS: [f64; 29] = [
    0.0, 0.9, 1.4, 2.7, 3.7, 7.7, 8.7, 12.5, 14.4, 15.7, 16.6, 19.7, 20.7, 22.9, 25.4, 28.0, 29.7,
    32.8, 33.8, 36.4, 37.2, 38.6, 40.2, 42.1, 43.4, 43.9, 44.5, 48.0, 49.6,
];
/// Input level that gives 0 dBFS with a gain of 0 dB, in dBµV.
pub const FULL_SCALE_DBUV: f64 = 97.3;
/// Noise of the tuner in 250 kHz, in dBµV at the input.
const TUNER_NOISE_DBUV: f64 = 3.0;
/// Noise of the converter in 250 kHz.
const CONVERTER_NOISE_DBFS: f64 = -55.0;
const BLOCK_LEN: usize = 65_536;

/// A dongle that receives one signal.
pub struct SimulatedTuner {
    frequency: f64,
    input_dbuv: f64,
    mpx: MpxConfig,
    center: f64,
    /// Real error of the simulated clock in parts per million.
    clock_error: f64,
    /// Error that the receiver corrects.
    ppm: f64,
    gain: usize,
    seed: u64,
    /// Next value of the counter in the test mode.
    counter: Option<u8>,
    /// `None` after a change of the settings.
    generator: Option<FmGenerator>,
}

impl SimulatedTuner {
    /// `frequency` is that of the signal in Hz, and `input_dbuv` is its level.
    pub fn new(frequency: f64, input_dbuv: f64, mpx: MpxConfig) -> Self {
        Self {
            frequency,
            input_dbuv,
            mpx,
            center: frequency - 300e3,
            clock_error: 0.0,
            ppm: 0.0,
            gain: 0,
            seed: 0,
            counter: None,
            generator: None,
        }
    }

    /// Gives the clock an error in parts per million.
    pub fn with_clock_error(self, clock_error: f64) -> Self {
        Self {
            clock_error,
            ..self
        }
    }

    /// Changes the signal at the input.
    pub fn set_input(&mut self, frequency: f64, input_dbuv: f64) {
        (self.frequency, self.input_dbuv) = (frequency, input_dbuv);
        self.generator = None;
    }

    /// The real gain is not the nominal gain.
    pub fn real_gain(index: usize) -> f64 {
        GAINS[index] + 1.5 * (index as f64 * 1.7).sin()
    }

    /// Change of the gain with the frequency in dB.
    pub fn response(frequency: f64) -> f64 {
        0.04 * (frequency - 98e6) / 1e6
    }

    pub fn level_dbfs(&self) -> f64 {
        self.input_dbuv - FULL_SCALE_DBUV
            + Self::real_gain(self.gain)
            + Self::response(self.frequency)
    }

    fn start_generator(&mut self) -> FmGenerator {
        self.seed += 1;
        let power = |db: f64| 10f64.powf(db / 10.0);
        let level = self.level_dbfs();
        let tuner_noise = level - self.input_dbuv + TUNER_NOISE_DBUV;
        let noise = 10.0 * (power(tuner_noise) + power(CONVERTER_NOISE_DBFS)).log10();
        FmGenerator::new(&FmConfig {
            sample_rate: INPUT_RATE,
            carrier_offset: self.frequency - self.center,
            level_dbfs: level,
            noise: Some(Noise {
                cnr: level - noise,
                bandwidth: 250e3,
                seed: self.seed,
            }),
            echo: None,
            am: None,
            mpx: self.mpx.clone(),
        })
    }
}

impl Tuner for SimulatedTuner {
    fn set_center(&mut self, frequency: f64) -> Result<f64, Error> {
        // A real tuner also has steps.
        const STEP: f64 = 27.0;
        let setting = (corrected_frequency(frequency, self.ppm) / STEP).floor() * STEP;
        self.center = setting * (1.0 + self.clock_error * 1e-6);
        self.generator = None;
        Ok(setting * (1.0 + self.ppm * 1e-6))
    }

    fn gains(&self) -> &[f64] {
        &GAINS
    }

    fn set_gain(&mut self, index: usize) -> Result<(), Error> {
        self.gain = index;
        self.generator = None;
        Ok(())
    }

    fn set_test_mode(&mut self, on: bool) -> Result<(), Error> {
        self.counter = on.then_some(0);
        Ok(())
    }

    fn read(&mut self) -> Result<Vec<u8>, Error> {
        if let Some(counter) = &mut self.counter {
            let next = || {
                let value = *counter;
                *counter = value.wrapping_add(1);
                value
            };
            return Ok(std::iter::repeat_with(next).take(BLOCK_LEN).collect());
        }
        let mut generator = match self.generator.take() {
            Some(generator) => generator,
            None => self.start_generator(),
        };
        let mut block = vec![0; BLOCK_LEN];
        generator.fill_u8(&mut block);
        self.generator = Some(generator);
        Ok(block)
    }

    fn settle(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn set_clock_error(&mut self, ppm: f64) {
        self.ppm = ppm;
    }

    fn simulate_generator(&mut self, frequency: f64, input_dbuv: f64) {
        self.mpx = MpxConfig::default();
        self.set_input(frequency, input_dbuv);
    }
}
