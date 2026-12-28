//! Results as text.

use mpx_input::{InputLevel, LevelStatus};
use mpx_meter::{FULL_DEVIATION, LevelReport, RdsReport, RdsStatus, Report};
use serde::Serialize;
use std::io::Write;

/// Condition of the signal source.
#[derive(Clone, Debug, Default, Serialize)]
pub struct InputStatus {
    /// `None` if the receiver is not calibrated.
    pub level: Option<InputLevel>,
    /// Gain of the receiver in dB.
    pub gain: Option<f64>,
    pub converter_peak_dbfs: f64,
    pub clipped_percent: f64,
    pub lost_seconds: f64,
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

pub fn write_text(
    out: &mut impl Write,
    report: &Report,
    input: &InputStatus,
) -> std::io::Result<()> {
    if input.lost_seconds > 0.0 {
        writeln!(
            out,
            "WARNING: {:.2} s of the signal were lost. The results are not reliable.",
            input.lost_seconds
        )?;
    }
    if input.clipped_percent > 0.0 {
        writeln!(
            out,
            "WARNING: the signal is too high for the converter ({:.4}% of the samples). Use a lower gain.",
            input.clipped_percent
        )?;
    }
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
        write_level(out, r.level_dbfs, input)?;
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

fn write_level(out: &mut impl Write, dbfs: f64, input: &InputStatus) -> std::io::Result<()> {
    /// Lowest level in ITU-R SM.1268-5, section 2.3.
    const MIN_DBM: f64 = -47.0;
    write!(out, "Input level        ")?;
    match &input.level {
        Some(level) => {
            write!(out, "{:.1} dBµV ({:.1} dBm), ", level.dbuv, level.dbm)?;
            match (level.status, level.uncertainty) {
                (LevelStatus::Calibrated, Some(uncertainty)) => {
                    write!(out, "calibrated ±{uncertainty:.1} dB")?;
                }
                _ => write!(out, "estimated: outside the calibrated range")?,
            }
            if level.dbm < MIN_DBM {
                write!(out, ", below the minimum of 60 dBµV for SM.1268")?;
            }
            writeln!(out)?;
            write!(out, "  reading          {dbfs:.1} dBFS")?;
        }
        None => write!(out, "{dbfs:.1} dBFS (not calibrated)")?,
    }
    if let Some(gain) = input.gain {
        write!(out, ", gain {gain:.1} dB")?;
    }
    writeln!(
        out,
        ", converter peak {:.1} dBFS",
        input.converter_peak_dbfs
    )
}
