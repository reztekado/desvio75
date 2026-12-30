//! Summary of the signal condition: problems with their probable causes, from fixed rules.

use crate::inspection::distance_from_axis;
use crate::{Report, SM1268_LIMIT};
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Problem,
    Warning,
}

/// Part of the system that causes the problem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Reception,
    Station,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    pub origin: Origin,
    pub severity: Severity,
    /// The measured problem.
    pub text: String,
    /// Probable cause, and what to do.
    pub cause: &'static str,
}

/// Data that the report does not have.
#[derive(Clone, Copy, Debug)]
pub struct Surroundings {
    pub converter_peak_dbfs: f64,
    pub clipped_percent: f64,
    pub power_limit_db: f64,
}

/// Finds all problems of the last second.
pub fn find_problems(report: &Report, around: &Surroundings) -> Vec<Finding> {
    use Origin::{Reception, Station};
    use Severity::{Problem, Warning};
    let mut findings = Vec::new();
    let mut add = |origin, severity, text: String, cause| {
        findings.push(Finding {
            origin,
            severity,
            text,
            cause,
        });
    };

    let mut has_reflections = false;
    if let Some(reflection) = &report.reflection {
        if around.clipped_percent > 0.0 {
            add(
                Reception,
                Problem,
                "The level is too high for the converter".to_owned(),
                "Decrease the gain in Settings, or use an attenuator.",
            );
        }
        if !reflection.carrier_present {
            add(
                Reception,
                Problem,
                "There is no FM carrier".to_owned(),
                "The transmitter is off, the frequency is wrong, or the antenna is not connected.",
            );
            // All other results are only noise.
            return findings;
        }
        if let Some(ratio) = report.carrier_to_noise.filter(|&ratio| ratio < 40.0) {
            let severity = if ratio < 20.0 { Problem } else { Warning };
            let cause = if around.converter_peak_dbfs < -20.0 {
                "The gain is too low. Select the automatic gain or a higher one in Settings."
            } else {
                "The signal is weak. Use a better antenna or a different place. The noise makes the \
                 peak deviation too high."
            };
            let text = format!("The carrier-to-noise ratio is only {ratio:.0} dB");
            add(Reception, severity, text, cause);
        }
        has_reflections = reflection.suitable == Some(false);
        if has_reflections {
            add(
                Reception,
                Warning,
                format!(
                    "There are reflections: AM depth {:.1}%",
                    reflection.am_depth
                ),
                "The signal comes on more than one way. Turn the antenna, use one with a better \
                 direction, or measure at a different place.",
            );
        } else if reflection.synchronous_am_db > -40.0 && reflection.suitable == Some(true) {
            let level = reflection.synchronous_am_db;
            add(
                Station,
                Warning,
                format!("The synchronous AM is high: {level:.0} dB"),
                "If this is the same at a different place, the output stage of the transmitter or \
                 the antenna is not tuned to the center of the channel.",
            );
        }
    }

    let peak = report.deviation.peak;
    let pilot = &report.pilot;
    // The normal pilot is 9%.
    let pilot_is_high = pilot.present && pilot.deviation > 7.6e3;
    let pilot_is_low = pilot.present && pilot.deviation < 5.9e3;
    let power = report.power.sixty_seconds;
    let power_is_high = power.is_some_and(|power| power > around.power_limit_db + 0.2);
    let khz = |hertz: f64| format!("{:.1} kHz", hertz / 1e3);
    if peak > SM1268_LIMIT {
        let cause = if pilot_is_high {
            "The pilot is also too high. The level of the full MPX signal into the transmitter is \
             too high: decrease the input level of the exciter."
        } else if power_is_high {
            "The pilot is normal, but the MPX power is high. The audio processor makes too much \
             level: decrease its output for the audio, or its density."
        } else {
            "The pilot and the MPX power are normal, thus only short peaks are too high. The limiter \
             does not control the peaks, or a filter or link after the processor makes overshoots."
        };
        let text = format!("The peak deviation is too high: {}", khz(peak));
        add(Station, Problem, text, cause);
    } else if peak < 45e3 {
        let cause = if pilot_is_low {
            "The pilot is also too low. The level of the full MPX signal into the transmitter is too \
             low: increase the input level of the exciter."
        } else {
            "The program is quiet, or the output level of the audio processor is too low."
        };
        let text = format!("The modulation is low: {}", khz(peak));
        add(Station, Warning, text, cause);
    }
    if let Some(power) = power.filter(|_| power_is_high && peak <= SM1268_LIMIT) {
        add(
            Station,
            Warning,
            format!("The MPX power is above your limit: {power:+.1} dBr"),
            "The audio is very dense. If the limit applies in your country, decrease the output or \
             the density of the audio processor.",
        );
    }

    let (left, right) = (
        report.stereo.left.rms_deemphasized_db,
        report.stereo.right.rms_deemphasized_db,
    );
    let is_silent = left.max(right) < -45.0;
    if is_silent {
        add(
            Station,
            Problem,
            "There is no audio".to_owned(),
            "The studio, the link to the transmitter or the audio processor has no signal.",
        );
    }

    if pilot.present {
        let is_normal_peak = (45e3..=SM1268_LIMIT).contains(&peak);
        if (pilot_is_high || pilot_is_low) && is_normal_peak {
            let text = format!("The pilot is not from 8% to 10%: {}", khz(pilot.deviation));
            add(
                Station,
                Problem,
                text,
                "The other levels are normal. Correct the pilot level of the stereo generator.",
            );
        }
        /// A signal without clipping has less than 0.1%, and the noise adds less than 1%.
        const HIGH_PILOT_AM: f64 = 3.0;
        let is_suitable = report.reflection.as_ref().map(|r| r.suitable) == Some(Some(true));
        let has_noise = report.carrier_to_noise.is_none_or(|ratio| ratio < 35.0);
        if pilot.am_percent > HIGH_PILOT_AM && is_suitable && !has_noise {
            add(
                Station,
                Warning,
                format!("The pilot has {:.1}% AM", pilot.am_percent),
                "A clipper for the full MPX signal (composite clipper) or the link to the transmitter \
                 changes the pilot. Decrease the clipping, or use a clipper that protects the pilot.",
            );
        }
        if (pilot.frequency - 19e3).abs() > 2.0 {
            add(
                Station,
                Problem,
                format!("The pilot frequency is wrong: {:.1} Hz", pilot.frequency),
                "The clock of the stereo generator is defective. Also check the clock error of your \
                 receiver in Calibration.",
            );
        }
        if report.stereo.subcarrier_db > -40.0 {
            add(
                Station,
                Warning,
                format!(
                    "The 38 kHz subcarrier is not suppressed: {:.0} dB",
                    report.stereo.subcarrier_db
                ),
                "The balance of the stereo generator is wrong.",
            );
        }
        let phase = report
            .stereo
            .subcarrier_phase
            .filter(|phase| phase.abs() > 5.0);
        if let Some(phase) = phase {
            let cause = if has_reflections {
                "Reflections can cause this. Correct the reception first."
            } else {
                "The phase of the stereo generator is wrong, or a filter or link changes the MPX \
                 signal. This decreases the stereo separation."
            };
            let text = format!("The phase of the 38 kHz signal is {phase:.0}\u{b0}");
            add(Station, Warning, text, cause);
        }
        if !is_silent {
            let difference = (left - right).abs();
            if difference > 20.0 {
                let missing = if left < right { "left" } else { "right" };
                add(
                    Station,
                    Problem,
                    format!("The {missing} channel has almost no audio"),
                    "A cable or an input of this channel is defective.",
                );
            } else if difference > 6.0 {
                add(
                    Station,
                    Warning,
                    format!("Left and right are different by {difference:.0} dB"),
                    "If this continues, the levels of the two channels are not equal.",
                );
            }
            match report.stereo.correlation {
                Some(correlation) if correlation < -0.3 => add(
                    Station,
                    Problem,
                    format!("Left and right are opposite: correlation {correlation:.2}"),
                    "The polarity of one channel is wrong, for example in a cable. Mono receivers \
                     then have almost no audio.",
                ),
                Some(correlation) if correlation > 0.9995 => add(
                    Station,
                    Warning,
                    "The audio is mono, but the station sends a pilot".to_owned(),
                    "This is normal for speech. With music, a part of the audio path is mono.",
                ),
                _ => {}
            }
        }
    }

    let rds = &report.rds;
    if rds.synchronized {
        if rds.deviation < 1e3 {
            let text = format!("The RDS level is low: {}", khz(rds.deviation));
            add(
                Station,
                Warning,
                text,
                "Receivers need 1 kHz or more, and usually 2 to 3 kHz. Increase the level of the \
                 RDS encoder.",
            );
        }
        if let Some(errors) = rds.block_error_rate.filter(|&errors| errors > 0.1) {
            let percent = 100.0 * errors;
            let (origin, cause) = if has_reflections {
                (Reception, "The reflections disturb the RDS signal.")
            } else if report.carrier_to_noise.is_some_and(|ratio| ratio < 30.0) {
                (Reception, "The signal is too weak.")
            } else {
                (
                    Station,
                    "The reception is good. The audio processor disturbs the RDS signal, usually \
                     with composite clipping, or the RDS level is too low.",
                )
            };
            let text = format!("{percent:.0}% of the RDS blocks have errors");
            add(origin, Warning, text, cause);
        }
        if rds.locked == Some(false) {
            add(
                Station,
                Warning,
                "The RDS subcarrier is not locked to the pilot".to_owned(),
                "The RDS encoder has no pilot signal at its input.",
            );
        } else if let Some(phase) = rds.phase.filter(|&p| distance_from_axis(p).abs() > 12.0) {
            add(
                Station,
                Warning,
                format!("The RDS phase is not 0\u{b0} or 90\u{b0}: {phase:.0}\u{b0}"),
                "Correct the phase in the RDS encoder. A filter or link can also change it.",
            );
        }
    }
    findings
}

/// Shows only problems that are present during most of the last seconds.
#[derive(Clone, Debug, Default)]
pub struct ConditionMeter {
    /// Problems of each second. The cause is different for each rule.
    last: VecDeque<Vec<&'static str>>,
    findings: BTreeMap<&'static str, Finding>,
}

impl ConditionMeter {
    const SECONDS: usize = 10;

    /// Adds the results of one second, and gives the problems with the worst one first.
    pub fn update(&mut self, report: &Report, around: &Surroundings) -> Vec<Finding> {
        if self.last.len() == Self::SECONDS {
            self.last.pop_front();
        }
        let now = find_problems(report, around);
        self.last.push_back(now.iter().map(|f| f.cause).collect());
        self.findings.extend(now.into_iter().map(|f| (f.cause, f)));
        let last = &self.last;
        let count = |cause: &str| last.iter().filter(|s| s.contains(&cause)).count();
        let mut result: Vec<Finding> = self
            .findings
            .iter()
            .filter(|(cause, _)| 2 * count(cause) > Self::SECONDS)
            .map(|(_, finding)| finding.clone())
            .collect();
        self.findings.retain(|cause, _| count(cause) > 0);
        // A problem of the reception can cause the others, thus it is first.
        result
            .sort_by(|a, b| (a.origin, a.severity, &a.text).cmp(&(b.origin, b.severity, &b.text)));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Analyzer, AnalyzerConfig};
    use mpx_dsp::{Kernels, SimdLevel};
    use mpx_sim::{MpxGenerator, Preset};

    const AROUND: Surroundings = Surroundings {
        converter_peak_dbfs: -5.0,
        clipped_percent: 0.0,
        power_limit_db: 3.5,
    };

    fn report() -> Report {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut analyzer = Analyzer::new(kernels, &AnalyzerConfig::default());
        let mut generator = MpxGenerator::new(&Preset::find("station").unwrap().config(), 300e3);
        let mpx: Vec<f32> = (0..900_000)
            .map(|_| generator.next_value() as f32)
            .collect();
        analyzer.process_mpx(&mpx);
        let mut report = analyzer.report();
        // The test signal has a low deviation.
        report.deviation.peak = 74e3;
        report
    }

    #[test]
    fn causes_are_different() {
        let good = report();
        assert_eq!(find_problems(&good, &AROUND), []);
        type Change = fn(&mut Report);
        let cases: [(Change, &str, &str); 7] = [
            (
                |r| {
                    r.deviation.peak = 90e3;
                    r.pilot.deviation = 8.3e3;
                },
                "too high: 90.0 kHz",
                "input level of the exciter",
            ),
            (
                |r| {
                    r.deviation.peak = 90e3;
                    r.power.sixty_seconds = Some(8.0);
                },
                "too high: 90.0 kHz",
                "audio processor",
            ),
            (|r| r.deviation.peak = 90e3, "too high: 90.0 kHz", "limiter"),
            (
                |r| r.pilot.deviation = 5e3,
                "pilot is not from",
                "pilot level of the stereo generator",
            ),
            (
                |r| r.stereo.correlation = Some(-0.9),
                "opposite",
                "polarity",
            ),
            (
                |r| r.stereo.left.rms_deemphasized_db = -60.0,
                "left channel",
                "cable",
            ),
            (
                |r| r.rds.block_error_rate = Some(0.4),
                "40% of the RDS",
                "composite clipping",
            ),
        ];
        for (change, text, cause) in cases {
            let mut bad = good.clone();
            change(&mut bad);
            let findings = find_problems(&bad, &AROUND);
            assert_eq!(findings.len(), 1, "{findings:#?}");
            assert!(findings[0].text.contains(text), "{findings:#?}");
            assert!(findings[0].cause.contains(cause), "{findings:#?}");
        }
    }

    #[test]
    fn short_problems_are_not_shown() {
        let good = report();
        let mut bad = good.clone();
        bad.deviation.peak = 90e3;
        let mut meter = ConditionMeter::default();
        let mut run = |report: &Report, seconds| {
            (0..seconds).fold(0, |_, _| meter.update(report, &AROUND).len())
        };
        assert_eq!(run(&good, 10), 0);
        assert_eq!(run(&bad, 5), 0);
        assert_eq!(run(&bad, 1), 1);
        assert_eq!(run(&good, 10), 0);
    }
}
