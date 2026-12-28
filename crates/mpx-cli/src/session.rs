//! Settings of the measurements, and the main loop.

use crate::report::{InputStatus, write_text};
use crate::valid_bandwidth;
use clap::{Args, ValueEnum};
use mpx_dsp::frontend::{INPUT_RATE, MPX_RATE};
use mpx_dsp::{FrontEndConfig, Kernels};
use mpx_input::{AdcMeter, Error};
use mpx_meter::{
    Analyzer, AnalyzerConfig, Deemphasis, DeviationConfig, PeakResponse, RdsConfig, Report,
    ScaConfig,
};
use serde::Serialize;
use std::io::Write;

/// Settings that all sources use.
#[derive(Args)]
pub struct Options {
    /// Time constant of the de-emphasis in microseconds
    #[arg(long, value_enum, default_value = "50")]
    deemphasis: DeemphasisArgument,
    /// Attack time of the peak detector. Only `instant` shows the true peak, but the other
    /// values are less sensitive to noise
    #[arg(long, value_enum, default_value = "instant")]
    response: ResponseArgument,
    /// Measure the deviation only to 60 kHz, to decrease the noise
    #[arg(long)]
    limit_60khz: bool,
    /// Use the RDS crest factor of real encoders (1.51), not the theoretical one (1.444)
    #[arg(long)]
    practical_rds: bool,
    /// Also measure the RDS2 subcarriers
    #[arg(long)]
    rds2: bool,
    /// Frequency of an SCA subcarrier in kHz (more than one is possible)
    #[arg(long)]
    sca: Vec<f64>,
    /// Stop after this number of seconds of the signal
    #[arg(long)]
    pub seconds: Option<f64>,
    /// Show the results each time after this number of seconds of the signal
    #[arg(long)]
    pub interval: Option<f64>,
    /// Write the results as JSON, with one line for each report
    #[arg(long)]
    json: bool,
}

/// Settings of sources that supply receiver samples.
#[derive(Args)]
pub struct ReceiverOptions {
    /// Carrier frequency relative to the center of the receiver signal, in kHz
    #[arg(long, default_value_t = 300.0, allow_negative_numbers = true)]
    offset: f64,
    /// Width of the channel filter in kHz
    #[arg(long, default_value_t = FrontEndConfig::default().bandwidth / 1e3)]
    bandwidth: f64,
}

impl ReceiverOptions {
    pub fn front_end(&self) -> Result<FrontEndConfig, String> {
        // The carrier must be in the range of the receiver.
        if self.offset.abs() > 1000.0 {
            return Err("the offset must be from -1000 to 1000 kHz".to_owned());
        }
        Ok(FrontEndConfig {
            carrier_offset: self.offset * 1e3,
            bandwidth: valid_bandwidth(self.bandwidth * 1e3)?,
        })
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum DeemphasisArgument {
    #[value(name = "50")]
    Us50,
    #[value(name = "75")]
    Us75,
}

#[derive(Clone, Copy, ValueEnum)]
enum ResponseArgument {
    Instant,
    #[value(name = "125us")]
    Us125,
    #[value(name = "250us")]
    Us250,
    #[value(name = "500us")]
    Us500,
    #[value(name = "1ms")]
    Ms1,
}

impl Options {
    fn config(&self, front_end: FrontEndConfig) -> Result<AnalyzerConfig, String> {
        let sca = self.sca.iter().map(|frequency| {
            let sca = ScaConfig {
                frequency: frequency * 1e3,
                ..Default::default()
            };
            sca.is_valid()
                .then_some(sca)
                .ok_or_else(|| "an SCA frequency must be from 41 to 92 kHz".to_owned())
        });
        Ok(AnalyzerConfig {
            front_end,
            deviation: DeviationConfig {
                response: match self.response {
                    ResponseArgument::Instant => PeakResponse::Instant,
                    ResponseArgument::Us125 => PeakResponse::Us125,
                    ResponseArgument::Us250 => PeakResponse::Us250,
                    ResponseArgument::Us500 => PeakResponse::Us500,
                    ResponseArgument::Ms1 => PeakResponse::Ms1,
                },
                limit_to_60_khz: self.limit_60khz,
            },
            deemphasis: match self.deemphasis {
                DeemphasisArgument::Us50 => Deemphasis::Us50,
                DeemphasisArgument::Us75 => Deemphasis::Us75,
            },
            rds: RdsConfig {
                crest_factor: if self.practical_rds {
                    RdsConfig::PRACTICAL_CREST_FACTOR
                } else {
                    RdsConfig::THEORETICAL_CREST_FACTOR
                },
            },
            rds2: self.rds2,
            sca: sca.collect::<Result<_, _>>()?,
            clock_ppm: 0.0,
        })
    }
}

/// Measures the signal of one source and writes the reports.
pub struct Session<'a> {
    options: &'a Options,
    analyzer: Analyzer,
    adc: AdcMeter,
    /// Time of the signal in seconds.
    seconds: f64,
    last_report: f64,
}

#[derive(Serialize)]
struct Output<'a> {
    seconds: f64,
    input: &'a InputStatus,
    #[serde(flatten)]
    report: &'a Report,
}

impl<'a> Session<'a> {
    pub fn new(
        kernels: Kernels,
        options: &'a Options,
        front_end: FrontEndConfig,
        clock_ppm: f64,
    ) -> Result<Self, Error> {
        let config = AnalyzerConfig {
            clock_ppm,
            ..options.config(front_end)?
        };
        Ok(Self {
            options,
            analyzer: Analyzer::new(kernels, &config),
            adc: AdcMeter::default(),
            seconds: 0.0,
            last_report: 0.0,
        })
    }

    pub fn add_receiver_samples(&mut self, bytes: &[u8]) {
        self.adc.add(bytes);
        self.analyzer.process_u8(bytes);
        self.seconds += bytes.len() as f64 / 2.0 / INPUT_RATE;
    }

    pub fn add_mpx_samples(&mut self, mpx: &[f32]) {
        self.analyzer.process_mpx(mpx);
        self.seconds += mpx.len() as f64 / MPX_RATE;
    }

    /// True if the measurement time is complete.
    pub fn is_complete(&self) -> bool {
        self.options.seconds.is_some_and(|end| self.seconds >= end)
    }

    /// Writes a report if it is necessary. `status` adds the values of the source to the
    /// condition of the converter. It receives the level in dBFS.
    pub fn update(
        &mut self,
        is_end: bool,
        status: impl FnOnce(f64, &mut InputStatus),
    ) -> Result<(), Error> {
        let interval = self.options.interval;
        let is_time = interval.is_some_and(|i| self.seconds - self.last_report >= i);
        if !is_end && !is_time {
            return Ok(());
        }
        self.last_report = self.seconds;
        let report = self.analyzer.report();
        let mut input = InputStatus {
            converter_peak_dbfs: self.adc.peak_dbfs(),
            clipped_percent: self.adc.clipped_fraction() * 100.0,
            ..Default::default()
        };
        // Each report shows the condition of the converter since the report before it.
        self.adc = AdcMeter::default();
        let dbfs = report.reflection.as_ref().map(|r| r.level_dbfs);
        status(dbfs.unwrap_or(f64::NEG_INFINITY), &mut input);

        let mut out = std::io::stdout().lock();
        if self.options.json {
            let output = Output {
                seconds: self.seconds,
                input: &input,
                report: &report,
            };
            serde_json::to_writer(&mut out, &output)?;
            writeln!(out)?;
        } else {
            writeln!(out, "=== {:.1} s of signal ===", self.seconds)?;
            write_text(&mut out, &report, &input)?;
        }
        out.flush()?;
        Ok(())
    }
}
