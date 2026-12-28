//! All measurements together.

use crate::BLOCK_TIME;
use crate::carrier::CarrierMeter;
use crate::deviation::{DeviationConfig, DeviationMeter, DeviationReport, DeviationStatistics};
use crate::pilot::{PilotMeter, PilotReport};
use crate::power::{PowerMeter, PowerReport};
use crate::rds::{RdsConfig, RdsReceiver, RdsReport};
use crate::reflection::{ReflectionMeter, ReflectionReport};
use crate::sca::{ScaConfig, ScaMeter, ScaReport};
use crate::stereo::{Deemphasis, StereoMeter, StereoReport};
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::{FrontEnd, FrontEndConfig, Kernels};
use serde::Serialize;

const BLOCK_LEN: usize = (MPX_RATE * BLOCK_TIME) as usize;
/// Blocks at the start that are not used, because the filters start.
const SETTLING_BLOCKS: usize = 2;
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
    /// Error of the receiver clock in parts per million. A positive value is a clock that is too
    /// fast. It corrects the measured pilot frequency.
    pub clock_ppm: f64,
}

/// Results of all measurements. Deviations and frequencies are in Hz.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    /// Frequency of the carrier relative to the tuned frequency. The peaks and the power are
    /// also available only after this value.
    pub carrier_offset: Option<f64>,
    pub deviation: DeviationReport,
    pub statistics: DeviationStatistics,
    pub power: PowerReport,
    pub pilot: PilotReport,
    pub stereo: StereoReport,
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
    settling: usize,
    carrier: CarrierMeter,
    has_receiver: bool,
    clock_ppm: f64,
    deviation: DeviationMeter,
    power: PowerMeter,
    pilot: PilotMeter,
    stereo: StereoMeter,
    rds: RdsReceiver,
    rds2: Vec<RdsReceiver>,
    sca: Vec<ScaMeter>,
    reflection: ReflectionMeter,
}

impl Analyzer {
    pub fn new(kernels: Kernels, config: &AnalyzerConfig) -> Self {
        let rds = |frequency| RdsReceiver::new(kernels, frequency, config.rds);
        Self {
            kernels,
            front_end: FrontEnd::new(kernels, config.front_end),
            mpx: Vec::new(),
            centered: Vec::new(),
            settling: SETTLING_BLOCKS,
            carrier: CarrierMeter::new(BLOCK_LEN),
            has_receiver: false,
            clock_ppm: config.clock_ppm,
            deviation: DeviationMeter::new(kernels, config.deviation),
            power: PowerMeter::new(),
            pilot: PilotMeter::new(kernels),
            stereo: StereoMeter::new(kernels, config.deemphasis),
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
        self.front_end.process_u8(input, &mut self.mpx);
        self.process_receiver();
    }

    /// Processes receiver samples from -1 to +1 at 2.4 MS/s.
    pub fn process_iq(&mut self, input: [&[f32]; 2]) {
        self.front_end.process_iq(input, &mut self.mpx);
        self.process_receiver();
    }

    /// Processes an MPX signal in Hz of deviation at [`MPX_RATE`].
    pub fn process_mpx(&mut self, input: &[f32]) {
        self.mpx.extend_from_slice(input);
        self.process_blocks();
    }

    /// Starts the maximum values, the statistics and the 60 s MPX power again.
    pub fn reset_statistics(&mut self) {
        self.deviation.reset();
        self.power.reset();
    }

    fn process_receiver(&mut self) {
        self.has_receiver = true;
        self.reflection
            .process(self.front_end.wide(), self.carrier.offset().unwrap_or(0.0));
        self.process_blocks();
    }

    fn process_blocks(&mut self) {
        let mpx = std::mem::take(&mut self.mpx);
        let (blocks, rest) = mpx.as_chunks::<BLOCK_LEN>();
        for block in blocks {
            self.process_block(block);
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
        pilot.frequency *= 1.0 + self.clock_ppm * 1e-6;
        Report {
            carrier_offset: self.carrier.offset(),
            deviation: self.deviation.report(),
            statistics: self.deviation.statistics().clone(),
            power: self.power.report(),
            pilot,
            stereo: self.stereo.report(),
            rds: self.rds.report(),
            rds2: self.rds2.iter().map(RdsReceiver::report).collect(),
            sca: self.sca.iter().map(ScaMeter::report).collect(),
            reflection: self.has_receiver.then(|| self.reflection.report()),
        }
    }

    /// L and R of the last block with de-emphasis, and their sample rate.
    pub fn audio(&self) -> ([&[f32]; 2], f64) {
        self.stereo.audio()
    }
}
