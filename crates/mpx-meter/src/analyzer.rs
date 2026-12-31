//! All measurements together.

use crate::BLOCK_TIME;
use crate::carrier::CarrierMeter;
use crate::deviation::{DeviationConfig, DeviationMeter, DeviationReport, DeviationStatistics};
use crate::loudness::{LoudnessMeter, LoudnessReport};
use crate::pilot::{PhaseModel, PilotMeter, PilotReport};
use crate::power::{PowerMeter, PowerReport};
use crate::punch::{PunchMeter, PunchReport};
use crate::rds::{RdsConfig, RdsReceiver, RdsReport};
use crate::reflection::{ReflectionMeter, ReflectionReport};
use crate::sca::{ScaConfig, ScaMeter, ScaReport};
use crate::speech::{SpeechMeter, SpeechNetworks, SpeechReport};
use crate::stereo::{Deemphasis, StereoMeter, StereoReport};
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::{FrontEnd, FrontEndConfig, Kernels};
use serde::Serialize;

const BLOCK_LEN: usize = (MPX_RATE * BLOCK_TIME) as usize;
/// Blocks at the start that are not used, because the filters start.
const SETTLING_BLOCKS: usize = 2;
/// Bandwidth for the ratio of the carrier to the noise.
const NOISE_BANDWIDTH: f64 = 200e3;
const RDS_FREQUENCY: f64 = 57e3;
const RDS2_FREQUENCIES: [f64; 3] = [66.5e3, 71.25e3, 76e3];

#[derive(Clone, Debug, Default)]
pub struct AnalyzerConfig {
    pub front_end: FrontEndConfig,
    pub deviation: DeviationConfig,
    pub deemphasis: Deemphasis,
    pub rds: RdsConfig,
    /// Also receives the three additional subcarriers of RDS2.
    pub rds2: bool,
    pub sca: Vec<ScaConfig>,
    /// `None` for no measurement of speech.
    pub speech: Option<SpeechNetworks>,
    /// Error of the receiver clock in parts per million. A positive value is a clock that is too
    /// fast. It corrects the measured pilot frequency.
    pub clock_ppm: f64,
}

/// Signals of one block of 50 ms, for displays.
#[derive(Clone, Copy, Debug)]
pub struct BlockSignals<'a> {
    /// Time of the first MPX sample since the start of the analyzer, in seconds.
    pub time: f64,
    pub(crate) pilot: Option<PhaseModel>,
    /// MPX signal in Hz, without the carrier offset, at [`MPX_RATE`].
    pub mpx: &'a [f32],
    /// L, R, (L+R)/2 and (L-R)/2 in Hz without de-emphasis.
    pub channels: [&'a [f32]; 4],
    /// The 38 kHz signal in Hz with a phase error of 90°.
    pub quadrature: &'a [f32],
    /// L and R in Hz with de-emphasis.
    pub audio: [&'a [f32]; 2],
    pub audio_rate: f64,
    /// Demodulated RDS signal in Hz.
    pub rds: &'a [f32],
    pub rds_rate: f64,
}

/// Results of all measurements. Deviations and frequencies are in Hz.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    /// Frequency of the carrier relative to the tuned frequency. The peaks and the power are
    /// also available only after this value.
    pub carrier_offset: Option<f64>,
    /// Estimated ratio of the carrier to the noise in 200 kHz, in dB. `None` if the source is an
    /// MPX signal.
    pub carrier_to_noise: Option<f64>,
    pub deviation: DeviationReport,
    pub statistics: DeviationStatistics,
    pub power: PowerReport,
    pub pilot: PilotReport,
    pub stereo: StereoReport,
    pub loudness: LoudnessReport,
    /// `None` until there are sufficient results.
    pub punch: Option<PunchReport>,
    /// `None` without speech, or if this measurement is off.
    pub speech: Option<SpeechReport>,
    pub rds: RdsReport,
    pub rds2: Vec<RdsReport>,
    pub sca: Vec<ScaReport>,
    /// `None` if the source is an MPX signal and not a receiver.
    pub reflection: Option<ReflectionReport>,
}

/// Receives samples and makes reports.
#[derive(Clone, Debug)]
pub struct Analyzer {
    kernels: Kernels,
    front_end: FrontEnd,
    /// MPX samples that are not processed yet.
    mpx: Vec<f32>,
    /// MPX block without the carrier offset.
    centered: Vec<f32>,
    /// Number of processed blocks.
    blocks: u64,
    settling: usize,
    /// True if the carrier offset was known in the last block.
    was_valid: bool,
    carrier: CarrierMeter,
    has_receiver: bool,
    clock_ppm: f64,
    deviation: DeviationMeter,
    power: PowerMeter,
    pilot: PilotMeter,
    stereo: StereoMeter,
    loudness: LoudnessMeter,
    punch: PunchMeter,
    speech: Option<SpeechMeter>,
    rds: RdsReceiver,
    rds2: Vec<RdsReceiver>,
    sca: Vec<ScaMeter>,
    reflection: ReflectionMeter,
}

impl Analyzer {
    pub fn new(kernels: Kernels, config: &AnalyzerConfig) -> Self {
        let stereo = StereoMeter::new(kernels, config.deemphasis);
        let rds = |frequency| RdsReceiver::new(kernels, frequency, config.rds);
        Self {
            kernels,
            front_end: FrontEnd::new(kernels, config.front_end),
            mpx: Vec::new(),
            centered: Vec::new(),
            blocks: 0,
            settling: SETTLING_BLOCKS,
            was_valid: false,
            carrier: CarrierMeter::new(BLOCK_LEN),
            has_receiver: false,
            clock_ppm: config.clock_ppm,
            deviation: DeviationMeter::new(kernels, config.deviation),
            power: PowerMeter::new(),
            pilot: PilotMeter::new(kernels),
            loudness: LoudnessMeter::new(kernels, stereo.audio_rate()),
            punch: PunchMeter::new(stereo.audio_rate()),
            speech: config
                .speech
                .as_ref()
                .and_then(|networks| SpeechMeter::new(networks, stereo.audio_rate())),
            stereo,
            rds: rds(RDS_FREQUENCY),
            rds2: if config.rds2 {
                RDS2_FREQUENCIES.into_iter().map(rds).collect()
            } else {
                Vec::new()
            },
            sca: config
                .sca
                .iter()
                .map(|&sca| ScaMeter::new(kernels, sca))
                .collect(),
            reflection: ReflectionMeter::new(kernels, config.front_end),
        }
    }

    /// Processes interleaved 8-bit receiver samples at 2.4 MS/s.
    pub fn process_u8(&mut self, input: &[u8]) {
        self.process_u8_with(input, |_| {});
    }

    /// The same as [`Self::process_u8`]. Gives the signals of each block to `observe`.
    pub fn process_u8_with(&mut self, input: &[u8], observe: impl FnMut(BlockSignals)) {
        self.front_end.process_u8(input, &mut self.mpx);
        self.process_receiver(observe);
    }

    /// Processes receiver samples from -1 to +1 at 2.4 MS/s.
    pub fn process_iq(&mut self, input: [&[f32]; 2]) {
        self.front_end.process_iq(input, &mut self.mpx);
        self.process_receiver(|_| {});
    }

    /// Processes an MPX signal in Hz of deviation at [`MPX_RATE`].
    pub fn process_mpx(&mut self, input: &[f32]) {
        self.process_mpx_with(input, |_| {});
    }

    /// The same as [`Self::process_mpx`]. Gives the signals of each block to `observe`.
    pub fn process_mpx_with(&mut self, input: &[f32], observe: impl FnMut(BlockSignals)) {
        self.mpx.extend_from_slice(input);
        self.process_blocks(observe);
    }

    /// I and Q of the last receiver samples at 1.2 MS/s, with the carrier at 0 Hz.
    pub fn wide(&self) -> [&[f32]; 2] {
        self.front_end.wide()
    }

    /// Starts the maximum values, the statistics and the 60 s MPX power again.
    pub fn reset_statistics(&mut self) {
        self.deviation.reset();
        self.power.reset();
        self.loudness.reset();
        self.punch.reset();
        if let Some(speech) = &mut self.speech {
            speech.reset();
        }
    }

    fn process_receiver(&mut self, observe: impl FnMut(BlockSignals)) {
        self.has_receiver = true;
        self.reflection
            .process(self.front_end.wide(), self.carrier.offset().unwrap_or(0.0));
        self.process_blocks(observe);
    }

    fn process_blocks(&mut self, mut observe: impl FnMut(BlockSignals)) {
        let mpx = std::mem::take(&mut self.mpx);
        let (blocks, rest) = mpx.as_chunks::<BLOCK_LEN>();
        for block in blocks {
            self.process_block(block);
            let (rds, rds_rate) = self.rds.data_signal();
            observe(BlockSignals {
                time: self.blocks as f64 * BLOCK_TIME,
                pilot: self.pilot.model(),
                mpx: &self.centered,
                channels: self.stereo.channels(),
                quadrature: self.stereo.quadrature(),
                audio: self.stereo.audio(),
                audio_rate: self.stereo.audio_rate(),
                rds,
                rds_rate,
            });
            self.blocks += 1;
        }
        self.mpx = rest.to_vec();
    }

    fn process_block(&mut self, block: &[f32]) {
        if self.settling > 0 {
            self.settling -= 1;
        } else {
            self.carrier.process(block);
        }
        // The peaks and the power are correct only when the carrier offset is known.
        let is_valid = self.carrier.offset().is_some();
        let offset = self.carrier.offset().unwrap_or(0.0) as f32;
        self.centered.clear();
        self.centered.extend(block.iter().map(|x| x - offset));

        self.deviation.process(&self.centered, is_valid);
        self.pilot.process(&self.centered);
        let pilot = self.pilot.model();
        self.stereo.process(&self.centered, pilot);
        // The meter holds a peak for a long time, thus the step at the first correction of the
        // carrier offset must not be a part of it.
        if is_valid && self.was_valid {
            self.loudness.process(self.stereo.audio());
            self.punch.process(self.stereo.audio());
            if let Some(speech) = &mut self.speech {
                speech.process(self.stereo.audio(), self.loudness.last_power());
            }
        }
        self.was_valid = is_valid;
        for rds in std::iter::once(&mut self.rds).chain(&mut self.rds2) {
            rds.process(&self.centered, pilot);
        }
        for sca in &mut self.sca {
            sca.process(&self.centered);
        }
        if is_valid {
            let stats = self.kernels.stats(&self.centered);
            self.power.add_block(stats.sum_squares / BLOCK_LEN as f64);
        }
    }

    pub fn report(&self) -> Report {
        // With a clock that is too fast, all frequencies appear too low.
        let mut pilot = self.pilot.report();
        let loudness = self.loudness.report();
        pilot.frequency *= 1.0 + self.clock_ppm * 1e-6;
        Report {
            carrier_offset: self.carrier.offset(),
            carrier_to_noise: self
                .rds
                .carrier_to_noise_density()
                .filter(|_| self.has_receiver)
                .map(|density| density - 10.0 * NOISE_BANDWIDTH.log10()),
            deviation: self.deviation.report(),
            statistics: self.deviation.statistics().clone(),
            power: self.power.report(),
            pilot,
            stereo: self.stereo.report(),
            loudness,
            punch: self.punch.report(loudness.long_term),
            speech: self.speech.as_ref().and_then(SpeechMeter::report),
            rds: self.rds.report(),
            rds2: self.rds2.iter().map(RdsReceiver::report).collect(),
            sca: self.sca.iter().map(ScaMeter::report).collect(),
            reflection: self.has_receiver.then(|| self.reflection.report()),
        }
    }
}
