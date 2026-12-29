//! Simulated dongle with gain errors and noise, for tests and exercises without hardware.

use crate::Error;
use crate::tuner::{Tuner, corrected_frequency};
use mpx_dsp::frontend::INPUT_RATE;
use mpx_sim::{BaseStation, FmConfig, FmGenerator, MpxConfig, Network, Noise};

/// Nominal gains of the R820T tuner in dB.
pub const GAINS: [f64; 29] = [
    0.0, 0.9, 1.4, 2.7, 3.7, 7.7, 8.7, 12.5, 14.4, 15.7, 16.6, 19.7, 20.7, 22.9, 25.4, 28.0, 29.7,
    32.8, 33.8, 36.4, 37.2, 38.6, 40.2, 42.1, 43.4, 43.9, 44.5, 48.0, 49.6,
];
/// Input level that gives 0 dBFS with a gain of 0 dB, in dBµV.
pub const FULL_SCALE_DBUV: f64 = 92.0;
/// Nominal and real gains of an RTL-SDR Blog V3 in dB, relative to the lowest one.
///
/// The gains, the input level for the full range and the noise come from measurements of J. Ackermann
/// at 144.2 MHz (<https://blog.febo.com/?p=267>). The large step at the lowest gains comes from figures
/// 2.17 and 2.18 of "Evaluation of SDR Boards and Toolchains" (A. Csete, S. Christiansen, 2020).
const REAL_GAINS: [(f64, f64); 7] = [
    (0.0, 0.0),
    (3.7, 10.0),
    (12.5, 18.0),
    (22.9, 29.0),
    (32.8, 37.0),
    (42.1, 45.0),
    (49.6, 52.0),
];
/// Noise of the tuner in 250 kHz, in dBµV at the input.
const TUNER_NOISE_DBUV: f64 = -5.0;
/// Noise of the converter in 250 kHz.
const CONVERTER_NOISE_DBFS: f64 = -50.0;
const BLOCK_LEN: usize = 65_536;

/// A station in addition to the main signal.
struct Station {
    frequency: f64,
    input_dbuv: f64,
    mpx: MpxConfig,
}

/// A dongle that receives one signal, and optionally more stations.
pub struct SimulatedTuner {
    frequency: f64,
    input_dbuv: f64,
    mpx: MpxConfig,
    others: Vec<Station>,
    /// Base stations of mobile networks: frequency in Hz, level in dBµV, and network.
    base_stations: Vec<(f64, f64, Network)>,
    /// Carriers that the dongle makes itself: distance from the center in Hz, and level in dBFS.
    spurs: Vec<(f64, f64)>,
    /// Input level that gives 0 dBFS with a gain of 0 dB, in dBµV.
    full_scale: f64,
    center: f64,
    /// Real error of the simulated clock in parts per million.
    clock_error: f64,
    /// Error that the receiver corrects.
    ppm: f64,
    gain: usize,
    seed: u64,
    /// Next value of the counter in the test mode.
    counter: Option<u8>,
    /// One for each signal in the range of the receiver. Empty after a change of the settings.
    generators: Vec<FmGenerator>,
    mobile: Vec<BaseStation>,
}

impl SimulatedTuner {
    /// `frequency` is that of the signal in Hz, and `input_dbuv` is its level.
    pub fn new(frequency: f64, input_dbuv: f64, mpx: MpxConfig) -> Self {
        Self {
            frequency,
            input_dbuv,
            mpx,
            others: Vec::new(),
            base_stations: Vec::new(),
            spurs: Vec::new(),
            full_scale: FULL_SCALE_DBUV,
            center: frequency - 300e3,
            clock_error: 0.0,
            ppm: 0.0,
            gain: 0,
            seed: 0,
            counter: None,
            generators: Vec::new(),
            mobile: Vec::new(),
        }
    }

    /// Gives the clock an error in parts per million.
    pub fn with_clock_error(self, clock_error: f64) -> Self {
        Self {
            clock_error,
            ..self
        }
    }

    /// Adds a station.
    pub fn with_station(mut self, frequency: f64, input_dbuv: f64, mpx: MpxConfig) -> Self {
        self.others.push(Station {
            frequency,
            input_dbuv,
            mpx,
        });
        self
    }

    /// Adds a base station of a mobile network.
    pub fn with_base_station(mut self, frequency: f64, input_dbuv: f64, network: Network) -> Self {
        self.base_stations.push((frequency, input_dbuv, network));
        self
    }

    /// Adds a carrier that is always at the same distance from the center.
    pub fn with_spur(mut self, offset: f64, level_dbfs: f64) -> Self {
        self.spurs.push((offset, level_dbfs));
        self
    }

    /// Changes the sensitivity: the input level that gives 0 dBFS with a gain of 0 dB, in dBµV.
    pub fn with_full_scale(self, full_scale: f64) -> Self {
        Self { full_scale, ..self }
    }

    /// Changes the signal at the input.
    pub fn set_input(&mut self, frequency: f64, input_dbuv: f64) {
        (self.frequency, self.input_dbuv) = (frequency, input_dbuv);
        self.generators.clear();
    }

    /// The real gain is not the nominal gain.
    pub fn real_gain(index: usize) -> f64 {
        let gain = GAINS[index];
        let part = REAL_GAINS
            .windows(2)
            .find(|w| gain <= w[1].0)
            .map_or(gain, |w| {
                w[0].1 + (gain - w[0].0) / (w[1].0 - w[0].0) * (w[1].1 - w[0].1)
            });
        // The steps between the measured gains are not regular.
        part + 0.5 * (index as f64 * 1.7).sin()
    }

    /// Change of the gain with the frequency in dB.
    pub fn response(frequency: f64) -> f64 {
        0.04 * (frequency - 98e6) / 1e6
    }

    /// Level of the main signal.
    pub fn level_dbfs(&self) -> f64 {
        self.level_of(self.frequency, self.input_dbuv)
    }

    fn level_of(&self, frequency: f64, input_dbuv: f64) -> f64 {
        input_dbuv - self.full_scale + Self::real_gain(self.gain) + Self::response(frequency)
    }

    fn start_generators(&mut self) {
        /// The filter of a real receiver removes the signals at a larger distance.
        const RANGE: f64 = 1.1e6;
        /// A carrier with this level is not visible. It only supplies the noise.
        const NO_SIGNAL: f64 = -120.0;
        self.seed += 1;
        let power = |db: f64| 10f64.powf(db / 10.0);
        let tuner_noise = self.level_of(self.center, TUNER_NOISE_DBUV);
        let noise = 10.0 * (power(tuner_noise) + power(CONVERTER_NOISE_DBFS)).log10();
        let main = (self.frequency, self.input_dbuv, &self.mpx);
        let others = self.others.iter();
        let mut signals: Vec<(f64, f64, MpxConfig)> = std::iter::once(main)
            .chain(others.map(|s| (s.frequency, s.input_dbuv, &s.mpx)))
            .filter(|(frequency, ..)| (frequency - self.center).abs() < RANGE)
            .map(|(f, dbuv, mpx)| (f - self.center, self.level_of(f, dbuv), mpx.clone()))
            .collect();
        let spurs = self.spurs.iter();
        signals.extend(spurs.map(|&(offset, level)| (offset, level, MpxConfig::default())));
        if signals.is_empty() {
            signals.push((0.0, NO_SIGNAL, MpxConfig::default()));
        }
        let generator = |(n, (carrier_offset, level_dbfs, mpx))| {
            FmGenerator::new(&FmConfig {
                sample_rate: INPUT_RATE,
                carrier_offset,
                level_dbfs,
                // The first signal has the noise of the receiver.
                noise: (n == 0).then_some(Noise {
                    cnr: level_dbfs - noise,
                    bandwidth: 250e3,
                    seed: self.seed,
                }),
                echo: None,
                am: None,
                mpx,
            })
        };
        self.generators = signals.into_iter().enumerate().map(generator).collect();
        // These signals need a very exact simulation, thus the sample rate also has the clock error.
        let rate = INPUT_RATE * (1.0 + self.clock_error * 1e-6);
        let stations = self.base_stations.iter();
        self.mobile = stations
            .filter(|(frequency, ..)| (frequency - self.center).abs() < RANGE)
            .map(|&(frequency, dbuv, network)| {
                let level = self.level_of(frequency, dbuv);
                let seed = self.seed ^ frequency as u64;
                BaseStation::new(network, frequency - self.center, level, rate, seed)
            })
            .collect();
    }
}

impl Tuner for SimulatedTuner {
    fn set_center(&mut self, frequency: f64) -> Result<f64, Error> {
        // A real tuner also has steps.
        const STEP: f64 = 27.0;
        let setting = (corrected_frequency(frequency, self.ppm) / STEP).floor() * STEP;
        self.center = setting * (1.0 + self.clock_error * 1e-6);
        self.generators.clear();
        Ok(setting * (1.0 + self.ppm * 1e-6))
    }

    fn gains(&self) -> &[f64] {
        &GAINS
    }

    fn set_gain(&mut self, index: usize) -> Result<(), Error> {
        self.gain = index;
        self.generators.clear();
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
        if self.generators.is_empty() {
            self.start_generators();
        }
        let mut block = vec![0; BLOCK_LEN];
        if let ([generator], []) = (self.generators.as_mut_slice(), self.mobile.as_slice()) {
            generator.fill_u8(&mut block);
            return Ok(block);
        }
        for pair in block.as_chunks_mut::<2>().0 {
            let samples = self.generators.iter_mut().map(FmGenerator::next_sample);
            let mobile = self.mobile.iter_mut().map(BaseStation::next_sample);
            let sum = samples
                .chain(mobile)
                .fold([0.0; 2], |[i, q], [x, y]| [i + x, q + y]);
            // The conversion to u8 also limits the value, as a converter does.
            *pair = sum.map(|x| (x * 127.5 + 127.5).round() as u8);
        }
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
