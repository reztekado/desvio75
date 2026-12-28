//! The command `mpx analyze`.

use crate::{Format, valid_bandwidth};
use clap::{Args, ValueEnum};
use mpx_dsp::frontend::INPUT_RATE;
use mpx_dsp::{FrontEndConfig, Kernels};
use mpx_meter::{
    Analyzer, AnalyzerConfig, Deemphasis, DeviationConfig, FULL_DEVIATION, LevelReport,
    PeakResponse, RdsConfig, RdsReport, RdsStatus, Report, ScaConfig,
};
use std::error::Error;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};

#[derive(Args)]
pub struct Arguments {
    /// File with receiver samples, or - for the standard input
    input: String,
    #[arg(long, value_enum, default_value = "cu8")]
    format: Format,
    /// Carrier frequency relative to the center, in kHz
    #[arg(long, default_value_t = 300.0, allow_negative_numbers = true)]
    offset: f64,
    /// Width of the channel filter in kHz
    #[arg(long, default_value_t = FrontEndConfig::default().bandwidth / 1e3)]
    bandwidth: f64,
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
    seconds: Option<f64>,
    /// Show the results each time after this number of seconds of the signal
    #[arg(long)]
    interval: Option<f64>,
    /// Write the results as JSON, with one line for each report
    #[arg(long)]
    json: bool,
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

impl Arguments {
    fn config(&self) -> Result<AnalyzerConfig, String> {
        // The carrier must be in the range of the first filter.
        if self.offset.abs() > 1000.0 {
            return Err("the offset must be from -1000 to 1000 kHz".to_owned());
        }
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
            front_end: FrontEndConfig {
                carrier_offset: self.offset * 1e3,
                bandwidth: valid_bandwidth(self.bandwidth * 1e3)?,
            },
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
        })
    }
}

pub fn run(arguments: &Arguments, kernels: Kernels) -> Result<(), Box<dyn Error>> {
    const BLOCK: usize = 65_536;
    let bytes_of = |seconds: f64| (2.0 * seconds * INPUT_RATE) as u64;
    let mut input: Box<dyn Read> = if arguments.input == "-" {
        Box::new(std::io::stdin().lock())
    } else {
        let file = File::open(&arguments.input);
        Box::new(file.map_err(|error| format!("{}: {error}", arguments.input))?)
    };
    if let Some(seconds) = arguments.seconds {
        input = Box::new(input.take(bytes_of(seconds)));
    }

    let mut analyzer = Analyzer::new(kernels, &arguments.config()?);
    let interval = arguments.interval.map(bytes_of);
    let mut bytes = vec![0; BLOCK];
    let mut total = 0;
    let mut last_report = 0;
    loop {
        let count = read_block(&mut input, &mut bytes)?;
        let block = &mut bytes[..count];
        if let Format::Cs8 = arguments.format {
            block.iter_mut().for_each(|byte| *byte ^= 0x80);
        }
        analyzer.process_u8(block);
        total += count as u64;
        let is_end = count < BLOCK;
        if is_end || interval.is_some_and(|interval| total - last_report >= interval) {
            last_report = total;
            let seconds = total as f64 / 2.0 / INPUT_RATE;
            write_report(&analyzer.report(), seconds, arguments.json)?;
        }
        if is_end {
            return Ok(());
        }
    }
}

/// Fills the buffer. Gives a lower number of bytes only at the end of the input.
fn read_block(input: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut count = 0;
    while count < buffer.len() {
        match input.read(&mut buffer[count..]) {
            Ok(0) => break,
            Ok(n) => count += n,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(count)
}

fn write_report(report: &Report, seconds: f64, json: bool) -> Result<(), Box<dyn Error>> {
    let mut out = std::io::stdout().lock();
    if json {
        serde_json::to_writer(&mut out, report)?;
        writeln!(out)?;
    } else {
        writeln!(out, "=== {seconds:.1} s of signal ===")?;
        write_text(&mut out, report)?;
    }
    out.flush()?;
    Ok(())
}

/// Deviation in kHz and in percent of 75 kHz.
fn deviation(value: f64) -> String {
    format!(
        "{:6.2} kHz ({:5.1}%)",
        value / 1e3,
        value / FULL_DEVIATION * 100.0
    )
}

fn optional(value: Option<f64>, decimals: usize, unit: &str) -> String {
    value.map_or_else(|| "-".to_owned(), |v| format!("{v:.decimals$}{unit}"))
}

fn write_text(out: &mut impl Write, report: &Report) -> std::io::Result<()> {
    let reflection = report.reflection.as_ref();
    if reflection.is_some_and(|r| !r.carrier_present) {
        writeln!(
            out,
            "WARNING: there is no FM carrier. The results have no meaning."
        )?;
    }
    let Some(offset) = report.carrier_offset else {
        return writeln!(out, "The signal is too short. Use 2 seconds or more.");
    };

    let d = &report.deviation;
    writeln!(out, "Carrier offset     {offset:+.1} Hz")?;
    writeln!(out, "Deviation, 1 s     {}", deviation(d.peak))?;
    writeln!(
        out,
        "  average, minimum {}, {}",
        deviation(d.average),
        deviation(d.minimum)
    )?;
    writeln!(out, "  highest          {}", deviation(d.hold))?;
    writeln!(
        out,
        "  true peaks       +{}, -{}",
        deviation(d.positive).trim_start(),
        deviation(d.negative).trim_start()
    )?;
    let s = &report.statistics;
    writeln!(
        out,
        "  above 77 kHz     {:.6}% of samples in {:.0} s ({})",
        s.fraction_above_limit() * 100.0,
        s.seconds,
        match (s.is_within_limit(), s.seconds >= 900.0) {
            (false, _) => "above the limit of 0.0001%",
            (true, true) => "within the limit of 0.0001%",
            (true, false) => "a valid result needs 15 minutes",
        }
    )?;
    let p = &report.power;
    writeln!(
        out,
        "MPX power          {} (last {} s), {} (1 s), maximum {}",
        optional(p.sixty_seconds, 2, " dBr"),
        p.window_seconds,
        optional(p.one_second, 2, " dBr"),
        optional(p.maximum, 2, " dBr"),
    )?;

    let pilot = &report.pilot;
    if pilot.present {
        writeln!(
            out,
            "Pilot              {}, {:.3} Hz, AM {:.2}%",
            deviation(pilot.deviation),
            pilot.frequency,
            pilot.am_percent
        )?;
    } else {
        writeln!(out, "Pilot              none")?;
    }

    let stereo = &report.stereo;
    let mut level = |name: &str, level: &LevelReport| {
        writeln!(
            out,
            "{name:<18} {}, RMS {:.1} dB, with de-emphasis {:.1} dB",
            deviation(level.peak),
            level.rms_db,
            level.rms_deemphasized_db
        )
    };
    level("Left", &stereo.left)?;
    level("Right", &stereo.right)?;
    level("(L+R)/2", &stereo.sum)?;
    level("(L-R)/2", &stereo.difference)?;
    writeln!(
        out,
        "Stereo             L/R difference {:.1} dB, sum/difference {:.1} dB, correlation {}",
        stereo.separation_db,
        stereo.crosstalk_db,
        optional(stereo.correlation, 2, "")
    )?;
    writeln!(
        out,
        "38 kHz             phase {}, remaining carrier {:.1} dB",
        optional(stereo.subcarrier_phase, 2, "°"),
        stereo.subcarrier_db
    )?;

    for rds in std::iter::once(&report.rds).chain(&report.rds2) {
        write_rds(out, rds)?;
    }
    for sca in &report.sca {
        writeln!(
            out,
            "SCA {:.2} kHz       {}, offset {:+.0} Hz, modulation {:.2} kHz",
            sca.frequency / 1e3,
            deviation(sca.injection),
            sca.offset,
            sca.modulation / 1e3
        )?;
    }

    if let Some(r) = reflection {
        writeln!(
            out,
            "Input level        {:.1} dBFS (not calibrated)",
            r.level_dbfs
        )?;
        writeln!(
            out,
            "AM                 noise {:.1} dB, synchronous {:.1} dB",
            r.am_noise_db, r.synchronous_am_db
        )?;
        writeln!(
            out,
            "Reflections        AM depth {:.1}%, response {}, gradient {}: {}",
            r.am_depth,
            optional(r.channel_response, 1, "%"),
            optional(r.gradient, 3, " %/kHz"),
            match r.suitable {
                Some(true) => "location is suitable",
                Some(false) => "location is NOT suitable",
                None => "a result needs 10 s",
            }
        )?;
    }
    Ok(())
}

fn write_rds(out: &mut impl Write, rds: &RdsReport) -> std::io::Result<()> {
    let name = format!("RDS {:.2} kHz", rds.frequency / 1e3);
    let quality = match rds.status {
        RdsStatus::None => return writeln!(out, "{name:<18} none"),
        RdsStatus::Weak => " (weak, not accurate)",
        RdsStatus::Normal => "",
    };
    let lock = match rds.locked {
        Some(true) => "locked to the pilot",
        Some(false) => "NOT locked to the pilot",
        None => "lock not known",
    };
    writeln!(
        out,
        "{name:<18} {}{quality}, S/N {}, phase {}, {lock}",
        deviation(rds.deviation),
        optional(rds.snr_db, 1, " dB"),
        optional(rds.phase, 1, "°"),
    )?;
    if !rds.synchronized {
        return writeln!(out, "  no synchronization");
    }
    let percent = |rate: Option<f64>| optional(rate.map(|r| r * 100.0), 1, "%");
    writeln!(
        out,
        "  block errors     {}, not corrected {}",
        percent(rds.block_error_rate),
        percent(rds.lost_block_rate)
    )?;
    let data = &rds.data;
    let text = |value: &Option<String>| value.clone().unwrap_or_else(|| "-".to_owned());
    let flag = |value: Option<bool>| value.map_or("-", |v| if v { "yes" } else { "no" });
    writeln!(
        out,
        "  PI {}, PS \"{}\", PTY {}, TP {}, TA {}",
        data.pi
            .map_or_else(|| "-".to_owned(), |pi| format!("{pi:04X}")),
        text(&data.ps),
        data.pty
            .map_or_else(|| "-".to_owned(), |pty| pty.to_string()),
        flag(data.traffic_program),
        flag(data.traffic_announcement)
    )?;
    writeln!(out, "  RadioText        {}", text(&data.radio_text))?;
    for item in &data.radio_text_plus {
        writeln!(out, "  RT+ type {:<7} {}", item.content_type, item.text)?;
    }
    if !data.alternative_frequencies.is_empty() {
        let list: Vec<String> = data
            .alternative_frequencies
            .iter()
            .map(|&f| format!("{:.1}", f64::from(f) / 10.0))
            .collect();
        writeln!(out, "  AF               {} MHz", list.join(", "))?;
    }
    if let Some(time) = &data.clock_time {
        writeln!(out, "  Clock            {time}")?;
    }
    let groups: Vec<String> = data
        .group_counts
        .iter()
        .map(|(name, count)| format!("{name}: {count}"))
        .collect();
    writeln!(out, "  Groups           {}", groups.join(", "))
}
