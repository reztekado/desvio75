//! Measurement of a station during a fixed time, and comparison with the limits of a standard.

use crate::emission::{EmissionMeter, EmissionReport};
use crate::range::{Range, RangeMeter};
use crate::window::Window;
use crate::{FULL_DEVIATION, MaskReport, Report, SM1268_MAX_FRACTION};
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::spectrum::PowerSpectrum;
use serde::{Deserialize, Serialize};

/// The standard ITU-R SM.1268 needs this time.
pub const INSPECTION_SECONDS: f64 = 900.0;
/// Uncertainty of a deviation peak in ITU-R SM.1268.
const PEAK_UNCERTAINTY: f64 = 2e3;
/// Uncertainty of the level of the pilot and the other subcarriers.
const SUBCARRIER_UNCERTAINTY: f64 = 100.0;
/// Permitted measurement error of the MPX power in ITU-R SM.1268.
const POWER_UNCERTAINTY: f64 = 0.2;
/// Uncertainty of a level relative to the carrier in dB.
const EMISSION_UNCERTAINTY: f64 = 2.0;
/// C/N that ITU-R SM.1268 needs for the spectrum mask.
const MASK_NOISE_RATIO: f64 = 50.0;
/// Range of the subcarriers above RDS in Hz.
const UPPER_RANGE: (f64, f64) = (61e3, 99e3);
const UPPER_FFT: usize = 4096;
/// Below this C/N in dB, the noise adds more than the uncertainty to the peaks.
const MIN_NOISE_RATIO: f64 = 40.0;
/// Lower levels of a subcarrier are noise.
const LOWEST_SUBCARRIER: f64 = 750.0;
/// Peaks are frequent if there are more of them in one minute.
const FREQUENT_PEAKS: u64 = 15;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Standard {
    /// Brazil: Ato 8.104/2022.
    #[default]
    Anatel,
    /// Recommendations of the ITU-R, and IEC 62106 for RDS.
    Itu,
}

impl Standard {
    pub fn title(self) -> &'static str {
        match self {
            Self::Anatel => "ANATEL Ato 8.104/2022",
            Self::Itu => "ITU-R BS.450, BS.412, SM.1268 and IEC 62106",
        }
    }
}

/// Data of the measurement that the signal itself does not contain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conditions {
    pub standard: Standard,
    pub frequency_mhz: f64,
    /// Limit for the MPX power in dBr.
    pub power_limit_db: f64,
    /// Possible clock error of the receiver after its correction. `None` if there is no receiver.
    pub clock_uncertainty_ppm: Option<f64>,
    /// Settings that make the readings less accurate. Empty for the full accuracy.
    #[serde(default)]
    pub inaccurate_settings: Vec<String>,
}

/// Peaks and MPX power of one second.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub positive: f64,
    pub negative: f64,
    /// Mean value of the last 60 s in dBr, after the first 60 s.
    pub power: Option<f64>,
}

/// Measured values. Deviations and frequencies are in Hz.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Results {
    pub seconds: f64,
    /// Highest peak. One single interference pulse has no effect.
    pub peak: f64,
    /// Highest true peak, also of an interference pulse.
    pub highest_peak: f64,
    /// Largest number of 50 ms intervals in one minute with a peak above 75 kHz.
    pub peaks_per_minute: u64,
    /// The same above 77 kHz, thus with the measurement uncertainty.
    pub sure_peaks_per_minute: u64,
    /// The same above 73 kHz. If there are few of them, the station is surely below the limit.
    #[serde(default)]
    pub possible_peaks_per_minute: u64,
    /// Part of the samples above 77 kHz, from 0 to 1.
    pub fraction_above_limit: f64,
    /// Part of the samples above each multiple of 0.5 kHz, from 0 to 1.
    pub exceedance: Vec<f64>,
    /// Highest 60 s MPX power in dBr.
    pub power: Option<f64>,
    pub carrier_offset: Option<Range>,
    /// Part of the time with a pilot, from 0 to 1.
    pub stereo_part: f64,
    pub pilot_deviation: Option<Range>,
    pub pilot_frequency: Option<Range>,
    /// Remaining 38 kHz subcarrier in percent of 75 kHz.
    pub subcarrier_percent: Option<Range>,
    pub rds_deviation: Option<Range>,
    /// Distance of the RDS phase from the nearest one of 0 and 90 degrees.
    pub rds_phase: Option<Range>,
    /// Part of the time in which RDS was locked to the pilot, from 0 to 1.
    #[serde(default)]
    pub rds_locked_part: Option<f64>,
    /// Part of the RDS blocks with errors, from 0 to 1.
    pub rds_errors: Option<Range>,
    /// Sum of the deviations of all subcarriers without the pilot and the stereo signal.
    pub subcarriers: Option<Range>,
    /// The same for the subcarriers above 75 kHz.
    pub high_subcarriers: Option<Range>,
    /// Level of all signals from 61 to 99 kHz that are not in `subcarriers`.
    #[serde(default)]
    pub unknown_subcarriers: Option<Range>,
    pub carrier_to_noise: Option<Range>,
    pub am_noise: Option<Range>,
    /// Decision of ITU-R SM.1268 on the measurement location, true if it was always suitable.
    pub suitable: Option<bool>,
    pub clipped_percent: f64,
    pub lost_seconds: f64,
    pub emission: Option<EmissionReport>,
    /// Margin to the mask of ITU-R SM.1268 in dB, and its frequency offset.
    pub mask: Option<(f64, f64)>,
    pub points: Vec<Point>,
}

/// Collects the results. The statistics of the analyzer must start at the same time.
pub struct Inspection {
    emission: EmissionMeter,
    lost_at_start: Option<f64>,
    /// Peaks above 75, 77 and 73 kHz at the end of each second.
    overshoots: Window<[u64; 3]>,
    peaks_per_minute: [u64; 3],
    seconds: u32,
    stereo_seconds: u32,
    carrier_offset: RangeMeter,
    pilot_deviation: RangeMeter,
    pilot_frequency: RangeMeter,
    subcarrier_percent: RangeMeter,
    rds_deviation: RangeMeter,
    rds_phase: RangeMeter,
    /// 1 for each second with a lock, and 0 for the others.
    rds_locked: RangeMeter,
    rds_errors: RangeMeter,
    subcarriers: RangeMeter,
    high_subcarriers: RangeMeter,
    upper: PowerSpectrum,
    unknown_subcarriers: RangeMeter,
    carrier_to_noise: RangeMeter,
    am_noise: RangeMeter,
    suitable: Option<bool>,
    clipped_percent: f64,
    lost_seconds: f64,
    points: Vec<Point>,
}

impl Inspection {
    /// `station` is its frequency relative to the center of the receiver.
    pub fn new(station: f64) -> Self {
        let mut overshoots = Window::new(61);
        overshoots.push([0; 3]);
        Self {
            emission: EmissionMeter::new(station),
            lost_at_start: None,
            overshoots,
            peaks_per_minute: [0; 3],
            seconds: 0,
            stereo_seconds: 0,
            carrier_offset: RangeMeter::default(),
            pilot_deviation: RangeMeter::default(),
            pilot_frequency: RangeMeter::default(),
            subcarrier_percent: RangeMeter::default(),
            rds_deviation: RangeMeter::default(),
            rds_phase: RangeMeter::default(),
            rds_locked: RangeMeter::default(),
            rds_errors: RangeMeter::default(),
            subcarriers: RangeMeter::default(),
            high_subcarriers: RangeMeter::default(),
            upper: PowerSpectrum::new(UPPER_FFT),
            unknown_subcarriers: RangeMeter::default(),
            carrier_to_noise: RangeMeter::default(),
            am_noise: RangeMeter::default(),
            suitable: None,
            clipped_percent: 0.0,
            lost_seconds: 0.0,
            points: Vec::new(),
        }
    }

    /// Adds interleaved 8-bit receiver samples at 2.4 MS/s.
    pub fn add_samples(&mut self, bytes: &[u8]) {
        self.emission.add(bytes);
    }

    /// Adds a part of the MPX signal in Hz.
    pub fn add_mpx(&mut self, mpx: &[f32]) {
        for &x in mpx {
            self.upper.push(x, 0.0);
        }
    }

    /// Adds new results. This is necessary some times in each second. `lost_seconds` is the total
    /// time of the lost samples since the start of the receiver.
    pub fn update(&mut self, report: &Report, clipped_percent: f64, lost_seconds: f64) {
        self.clipped_percent = self.clipped_percent.max(clipped_percent);
        self.lost_seconds = lost_seconds - *self.lost_at_start.get_or_insert(lost_seconds);
        if report.statistics.seconds >= f64::from(self.seconds + 1) {
            self.add_second(report);
        }
    }

    fn add_second(&mut self, report: &Report) {
        self.emission.end_second();
        self.seconds += 1;

        let statistics = &report.statistics;
        let now = [
            statistics.overshoots,
            statistics.sure_overshoots,
            statistics.possible_overshoots,
        ];
        self.overshoots.push(now);
        let before = self.overshoots.iter().next().unwrap_or_default();
        for (highest, (now, before)) in self
            .peaks_per_minute
            .iter_mut()
            .zip(now.into_iter().zip(before))
        {
            *highest = (*highest).max(now - before);
        }

        self.carrier_offset.add(report.carrier_offset);
        if report.pilot.present {
            self.stereo_seconds += 1;
            self.pilot_deviation.add(report.pilot.deviation);
            self.pilot_frequency.add(report.pilot.frequency);
            let subcarrier = 100.0 * 10f64.powf(report.stereo.subcarrier_db / 20.0);
            self.subcarrier_percent.add(subcarrier);
        }
        let rds = &report.rds;
        if rds.deviation >= LOWEST_SUBCARRIER || rds.synchronized {
            self.rds_deviation.add(rds.deviation);
            self.rds_errors.add(rds.block_error_rate);
            self.rds_phase.add(rds.phase.map(distance_from_axis));
            let locked = rds.locked.map(|locked| f64::from(u8::from(locked)));
            self.rds_locked.add(locked);
        }
        let rds = std::iter::once(rds).chain(&report.rds2);
        let subcarriers = rds
            .map(|rds| (rds.frequency, rds.deviation))
            .chain(report.sca.iter().map(|sca| (sca.frequency, sca.injection)))
            .filter(|&(_, deviation)| deviation >= LOWEST_SUBCARRIER);
        let (mut all, mut high, mut upper) = (0.0, 0.0, 0.0);
        for (frequency, deviation) in subcarriers {
            all += deviation;
            if frequency > UPPER_RANGE.0 {
                upper += deviation;
            }
            if frequency > 75e3 {
                high += deviation;
            }
        }
        self.subcarriers.add(all);
        self.high_subcarriers.add(high);
        let level = self.upper_level();
        self.unknown_subcarriers
            .add(level.map(|level| (level - upper).max(0.0)));
        if let Some(now) = report.reflection.as_ref().and_then(|r| r.suitable) {
            self.suitable = Some(now && self.suitable.unwrap_or(true));
        }
        self.carrier_to_noise.add(report.carrier_to_noise);
        self.am_noise
            .add(report.reflection.as_ref().map(|r| r.am_noise_db));
        self.points.push(Point {
            positive: report.deviation.positive,
            negative: report.deviation.negative,
            power: report.power.maximum.and(report.power.sixty_seconds),
        });
    }

    /// Peak deviation of a sine wave with the same power as all signals above RDS.
    fn upper_level(&mut self) -> Option<f64> {
        let power = self.upper.mean()?;
        self.upper.reset();
        let bin = |frequency: f64| (frequency / MPX_RATE * UPPER_FFT as f64) as usize;
        // The other half of the spectrum has the same power.
        let sum: f64 = power[bin(UPPER_RANGE.0)..bin(UPPER_RANGE.1)].iter().sum();
        Some((2.0 * 2.0 * sum).sqrt())
    }

    pub fn results(&self, report: &Report, mask: &MaskReport) -> Results {
        let statistics = &report.statistics;
        Results {
            seconds: statistics.seconds,
            peak: report.deviation.hold,
            highest_peak: statistics.maximum,
            peaks_per_minute: self.peaks_per_minute[0],
            sure_peaks_per_minute: self.peaks_per_minute[1],
            possible_peaks_per_minute: self.peaks_per_minute[2],
            fraction_above_limit: statistics.fraction_above_limit(),
            exceedance: statistics.exceedance(),
            power: report.power.maximum,
            carrier_offset: self.carrier_offset.range,
            stereo_part: f64::from(self.stereo_seconds) / f64::from(self.seconds.max(1)),
            pilot_deviation: self.pilot_deviation.range,
            pilot_frequency: self.pilot_frequency.range,
            subcarrier_percent: self.subcarrier_percent.range,
            rds_deviation: self.rds_deviation.range,
            rds_phase: self.rds_phase.range,
            rds_locked_part: self.rds_locked.range.map(|range| range.mean),
            rds_errors: self.rds_errors.range,
            subcarriers: self.subcarriers.range,
            high_subcarriers: self.high_subcarriers.range,
            unknown_subcarriers: self.unknown_subcarriers.range,
            carrier_to_noise: self.carrier_to_noise.range,
            am_noise: self.am_noise.range,
            suitable: self.suitable,
            clipped_percent: self.clipped_percent,
            lost_seconds: self.lost_seconds,
            emission: self.emission.report(),
            mask: mask.margin.map(|margin| (margin, mask.margin_offset)),
            points: self.points.clone(),
        }
    }
}

/// Distance of a phase from the nearest one of 0 and 90 degrees, from -45 to +45.
pub(crate) fn distance_from_axis(phase: f64) -> f64 {
    (phase + 45.0).rem_euclid(90.0) - 45.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pass,
    Fail,
    /// The measurement cannot prove that the value is on one side of the limit.
    NotSure,
    /// There is no result, thus the program does not know if the limit is kept.
    NotMeasured,
    /// The standard has no limit, or the station does not have this signal.
    Information,
}

/// Comparison of one value with its limit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub value: String,
    pub limit: String,
    pub status: Status,
    /// Part of the standard.
    pub source: String,
    /// How the program measures, and what the result means.
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    NotSure,
    /// The reception was not good enough, or the time was too short.
    NotValid,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Assessment {
    pub verdict: Verdict,
    /// Conditions for a correct measurement.
    pub reception: Vec<Check>,
    /// Limits for the station.
    pub station: Vec<Check>,
}

/// Permitted range of a value and the uncertainty of its measurement.
struct Limit {
    low: f64,
    high: f64,
    uncertainty: f64,
}

impl Limit {
    fn maximum(high: f64, uncertainty: f64) -> Self {
        Self {
            low: f64::NEG_INFINITY,
            high,
            uncertainty,
        }
    }

    fn status(&self, value: f64) -> Status {
        let excess = (value - self.high).max(self.low - value);
        // The real value must be inside the limits with each possible measurement error.
        if excess <= -self.uncertainty {
            Status::Pass
        } else if excess <= self.uncertainty {
            Status::NotSure
        } else {
            Status::Fail
        }
    }
}

/// Result for a signal that the station does not send.
fn no_signal() -> Option<(String, Status)> {
    Some(("None".to_owned(), Status::Information))
}

/// True if noise, reflections or errors of the receiver cannot make a peak too high.
fn peaks_are_sure(r: &Results, conditions: &Conditions) -> bool {
    let has_receiver = conditions.clock_uncertainty_ppm.is_some();
    let is_quiet = r
        .carrier_to_noise
        .is_some_and(|range| range.minimum >= MIN_NOISE_RATIO);
    !has_receiver
        || (is_quiet
            && r.suitable == Some(true)
            && r.clipped_percent == 0.0
            && r.lost_seconds == 0.0)
}

fn check(
    name: &str,
    result: Option<(String, Status)>,
    limit: impl Into<String>,
    source: &str,
    note: &str,
) -> Check {
    let (value, status) = result.unwrap_or(("-".to_owned(), Status::NotMeasured));
    Check {
        name: name.to_owned(),
        value,
        limit: limit.into(),
        status,
        source: source.to_owned(),
        note: note.to_owned(),
    }
}

/// Deviation in kHz and in percent.
fn deviation(hertz: f64) -> String {
    let percent = 100.0 * hertz / FULL_DEVIATION;
    format!("{:.2} kHz ({percent:.1}%)", hertz / 1e3)
}

fn time(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    format!("{}:{:02} minutes", seconds / 60, seconds % 60)
}

/// The value is good, or it only decreases the quality of the measurement.
fn pass_or(is_good: bool, other: Status) -> Status {
    if is_good { Status::Pass } else { other }
}

/// Compares all results with the limits.
pub fn assess(results: &Results, conditions: &Conditions) -> Assessment {
    let reception = reception_checks(results, conditions);
    let station = station_checks(results, conditions);
    let has = |checks: &[Check], status| checks.iter().any(|check| check.status == status);
    let verdict = if has(&reception, Status::Fail) {
        Verdict::NotValid
    } else if has(&station, Status::Fail) {
        Verdict::Fail
    } else if [Status::NotSure, Status::NotMeasured]
        .into_iter()
        .any(|status| has(&station, status) || has(&reception, status))
    {
        Verdict::NotSure
    } else {
        Verdict::Pass
    };
    Assessment {
        verdict,
        reception,
        station,
    }
}

fn reception_checks(r: &Results, conditions: &Conditions) -> Vec<Check> {
    const SM1268: &str = "ITU-R SM.1268";
    let is_complete = r.seconds >= INSPECTION_SECONDS - 1.0;
    let mut checks = vec![check(
        "Measurement time",
        Some((time(r.seconds), pass_or(is_complete, Status::NotSure))),
        "min. 15:00 minutes",
        SM1268,
        "A short measurement can miss the highest peaks.",
    )];
    let settings = &conditions.inaccurate_settings;
    let text = if settings.is_empty() {
        "Full accuracy".to_owned()
    } else {
        settings.join(", ")
    };
    checks.push(check(
        "Settings",
        Some((text, pass_or(settings.is_empty(), Status::NotSure))),
        "Full accuracy",
        "Program",
        "A narrow filter or a slow peak detector shows peaks that are too low.",
    ));
    if conditions.clock_uncertainty_ppm.is_none() {
        return checks;
    }
    let noise = r.carrier_to_noise.map(|range| {
        let status = match range.minimum {
            MIN_NOISE_RATIO.. => Status::Pass,
            20.0.. => Status::NotSure,
            _ => Status::Fail,
        };
        (format!("{:.1} dB (lowest)", range.minimum), status)
    });
    let suitable = r.suitable.map(|suitable| {
        let text = if suitable { "Suitable" } else { "Not suitable" };
        (text.to_owned(), pass_or(suitable, Status::NotSure))
    });
    checks.extend([
        check(
            "Carrier to noise",
            noise,
            "min. 40 dB",
            "Program",
            "Noise increases the peaks. Below 20 dB, the results are not valid.",
        ),
        check(
            "Reflections",
            suitable,
            "Suitable",
            SM1268,
            "Reflections change the peak deviation. Use a directional antenna or a different place.",
        ),
        check(
            "Lost samples",
            Some((
                format!("{:.2} s", r.lost_seconds),
                pass_or(r.lost_seconds == 0.0, Status::Fail),
            )),
            "none",
            "Program",
            "Each lost sample causes a wrong peak.",
        ),
        check(
            "Converter overload",
            Some((
                format!("{:.4}% of the samples", r.clipped_percent),
                match r.clipped_percent {
                    0.0 => Status::Pass,
                    ..0.01 => Status::NotSure,
                    _ => Status::Fail,
                },
            )),
            "none",
            "Program",
            "If the level is too high, decrease the gain.",
        ),
    ]);
    checks
}

fn station_checks(r: &Results, conditions: &Conditions) -> Vec<Check> {
    let is_anatel = conditions.standard == Standard::Anatel;
    let by_standard = |anatel, itu| if is_anatel { anatel } else { itu };
    let is_stereo = r.stereo_part > 0.5;
    let has_secondary = r.subcarriers.is_some_and(|range| range.maximum > 0.0);
    let mean = |range: Option<Range>, limit: &Limit, text: &dyn Fn(f64) -> String| {
        range.map(|range| (text(range.mean), limit.status(range.mean)))
    };

    let carrier = conditions.clock_uncertainty_ppm.and_then(|ppm| {
        let limit = Limit {
            low: -2e3,
            high: 2e3,
            uncertainty: ppm * conditions.frequency_mhz,
        };
        mean(r.carrier_offset, &limit, &|hertz| {
            // The addition removes the sign of -0.
            let hertz = hertz.round() + 0.0;
            format!("{hertz:+.0} Hz (\u{b1} {:.0} Hz)", limit.uncertainty)
        })
    });
    let mut checks = vec![check(
        "Carrier frequency",
        carrier,
        "\u{b1} 2000 Hz",
        by_standard("Anexo I, 1.1.2", "ITU-R SM.1045"),
        "Mean value. The number in parentheses is the uncertainty of the receiver clock.",
    )];
    let is_sure = peaks_are_sure(r, conditions);
    // Noise and reflections increase the peaks, thus a high value is then no proof.
    let only_if_sure = |status| match status {
        Status::Fail if !is_sure => Status::NotSure,
        status => status,
    };
    checks.extend(
        peak_checks(r, is_anatel, is_stereo && has_secondary)
            .into_iter()
            .map(|check| Check {
                status: only_if_sure(check.status),
                ..check
            }),
    );

    let power = r.power.map(|power| {
        let limit = Limit::maximum(conditions.power_limit_db, POWER_UNCERTAINTY);
        let status = if is_anatel {
            Status::Information
        } else {
            only_if_sure(limit.status(power))
        };
        (format!("{power:+.1} dBr"), status)
    });
    let power_limit = if is_anatel {
        "no limit".to_owned()
    } else {
        format!("max. {:.1} dBr", conditions.power_limit_db)
    };
    checks.push(check(
        "MPX power",
        power,
        power_limit,
        by_standard("Not in the Ato", "ITU-R BS.412"),
        "Highest mean value of 60 s, with a window that moves in steps of 1 s.",
    ));

    let pilot_source = by_standard("Anexo I, 1.1.7 b)", "ITU-R BS.450");
    let pilot = Limit {
        low: 6000.0,
        high: 7500.0,
        uncertainty: SUBCARRIER_UNCERTAINTY,
    };
    let pilot_frequency = Limit {
        low: 18_998.0,
        high: 19_002.0,
        uncertainty: conditions.clock_uncertainty_ppm.unwrap_or(100.0) * 0.019,
    };
    let subcarrier = Limit::maximum(1.0, 0.1);
    let has_pilot = r.stereo_part > 0.0;
    let of_pilot = |result: Option<(String, Status)>| if has_pilot { result } else { no_signal() };
    checks.extend([
        check(
            "Pilot level",
            of_pilot(mean(r.pilot_deviation, &pilot, &deviation)),
            "8% to 10% (6.0 to 7.5 kHz)",
            pilot_source,
            "Mean value.",
        ),
        check(
            "Pilot frequency",
            of_pilot(mean(r.pilot_frequency, &pilot_frequency, &|hertz| {
                format!("{hertz:.2} Hz")
            })),
            "19000 Hz \u{b1} 2 Hz",
            pilot_source,
            "Mean value.",
        ),
        check(
            "Remaining 38 kHz subcarrier",
            of_pilot(mean(r.subcarrier_percent, &subcarrier, &|percent| {
                format!("{percent:.2}%")
            })),
            "max. 1%",
            by_standard("Anexo I, 1.1.7 e)", "ITU-R BS.450"),
            "Mean value.",
        ),
    ]);

    checks.extend(rds_checks(r, is_anatel, is_stereo));
    if is_anatel {
        let highest = if is_stereo { 0.2 } else { 0.3 } * FULL_DEVIATION;
        // The program can measure only the subcarriers that it knows.
        let unknown = r.unknown_subcarriers.map(|range| range.mean);
        let sum = |range: Option<Range>, highest| {
            let limit = Limit::maximum(highest, SUBCARRIER_UNCERTAINTY);
            let (text, status) = mean(range, &limit, &deviation)?;
            Some(match unknown? {
                hertz if hertz >= LOWEST_SUBCARRIER && status == Status::Pass => (
                    format!("{text}, and {:.1} kHz not identified", hertz / 1e3),
                    Status::NotSure,
                ),
                _ => (text, status),
            })
        };
        checks.extend([
            check(
                "All secondary subcarriers",
                sum(r.subcarriers, highest),
                format!("max. {:.0}%", 100.0 * highest / FULL_DEVIATION),
                "Anexo I, 1.1.8 c)",
                "Sum of RDS, RDS2 and SCA. If there are signals above 61 kHz that are not \
                 identified, switch on RDS2 or type the SCA frequency in Settings.",
            ),
            check(
                "Subcarriers above 75 kHz",
                sum(r.high_subcarriers, 0.1 * FULL_DEVIATION),
                "max. 10%",
                "Anexo I, 1.1.8 d)",
                "RDS2 at 76 kHz and SCA.",
            ),
        ]);
    }

    if conditions.clock_uncertainty_ppm.is_some() {
        checks.push(if is_anatel {
            emission_check(r)
        } else {
            mask_check(r)
        });
        if is_anatel {
            let noise = r.am_noise.map(|range| {
                let status = pass_or(range.mean <= -50.0 - 1.0, Status::NotSure);
                (format!("{:.1} dB", range.mean), status)
            });
            checks.push(check(
                "AM noise",
                noise,
                "max. -50 dB",
                "Anexo I, 1.1.5 b)",
                "The limit is for the output of the transmitter. Reflections and receiver noise \
                 increase the value, thus a high value is no proof.",
            ));
        }
    }
    checks
}

/// Meaning of the two values of the highest peak.
const PEAK_NOTE: &str = "The first value ignores the highest 50 ms interval of each second, because \
                         a disturbance can cause it. Single peaks include all intervals.";

fn peak_checks(r: &Results, is_anatel: bool, permits_110: bool) -> Vec<Check> {
    let text = if r.highest_peak > r.peak {
        let single = r.highest_peak / 1e3;
        format!("{}, single peaks to {single:.2} kHz", deviation(r.peak))
    } else {
        deviation(r.peak)
    };
    let peaks = |status| (text.clone(), status);
    // A single pulse is not proof against the station, but it also prevents a sure result.
    let highest_is_sure = |limit: &Limit| match limit.status(r.peak) {
        Status::Pass => match limit.status(r.highest_peak) {
            Status::Pass => Status::Pass,
            _ => Status::NotSure,
        },
        status => status,
    };
    if !is_anatel {
        let percent = 100.0 * r.fraction_above_limit;
        let is_good = r.fraction_above_limit <= SM1268_MAX_FRACTION;
        let limit = Limit::maximum(FULL_DEVIATION, PEAK_UNCERTAINTY);
        // The standard permits a very small part of higher peaks.
        let highest = match highest_is_sure(&limit) {
            Status::Fail if is_good => Status::NotSure,
            status => status,
        };
        return vec![
            check(
                "Highest peak deviation",
                Some(peaks(highest)),
                "max. 75 kHz (100%)",
                "ITU-R BS.450",
                &format!("{PEAK_NOTE} The uncertainty is 2 kHz."),
            ),
            check(
                "Samples above 77 kHz",
                Some((format!("{percent:.6}%"), pass_or(is_good, Status::Fail))),
                "max. 0.0001%",
                "ITU-R SM.1268",
                "77 kHz is the limit of 75 kHz with the measurement uncertainty.",
            ),
        ];
    }
    let frequent = if r.possible_peaks_per_minute <= FREQUENT_PEAKS {
        Status::Pass
    } else if r.sure_peaks_per_minute <= FREQUENT_PEAKS || permits_110 {
        Status::NotSure
    } else {
        Status::Fail
    };
    let (highest, limit) = if permits_110 {
        let limit = Limit::maximum(1.1 * FULL_DEVIATION, PEAK_UNCERTAINTY);
        (highest_is_sure(&limit), "max. 110% (82.5 kHz)")
    } else {
        (Status::Information, "no limit for single peaks")
    };
    vec![
        check(
            "Highest peak deviation",
            Some(peaks(highest)),
            limit,
            "Anexo I, 1.1.8 e)",
            &format!(
                "{PEAK_NOTE} The limit is for stereo with a secondary channel, for example RDS. The \
                 uncertainty is 2 kHz."
            ),
        ),
        check(
            "Peaks above 100%",
            Some((
                format!(
                    "{} per minute ({} above 73, {} above 77 kHz)",
                    r.peaks_per_minute, r.possible_peaks_per_minute, r.sure_peaks_per_minute
                ),
                frequent,
            )),
            "max. 15 per minute",
            "Anexo I, 2.2",
            "Largest number of 50 ms intervals in one minute with a single peak above 75 kHz. With stereo \
             and a secondary channel, item 1.1.8 e) permits peaks to 110%. In this case, a larger \
             number is not a sure violation.",
        ),
    ]
}

fn rds_checks(r: &Results, is_anatel: bool, is_stereo: bool) -> Vec<Check> {
    let source = |anatel| if is_anatel { anatel } else { "IEC 62106" };
    let level = Limit {
        low: 1e3,
        high: 7.5e3,
        uncertainty: SUBCARRIER_UNCERTAINTY,
    };
    let has_rds = r.rds_deviation.is_some();
    let of_rds = |result: Option<(String, Status)>| if has_rds { result } else { no_signal() };
    let result = of_rds(
        r.rds_deviation
            .map(|range| (deviation(range.mean), level.status(range.mean))),
    );
    let mut checks = vec![check(
        "RDS level",
        result,
        "1.0 to 7.5 kHz",
        "IEC 62106",
        "Mean value.",
    )];
    if is_stereo {
        let locked = r.rds_locked_part.map(|part| match part {
            1.0 => ("Locked".to_owned(), Status::Pass),
            0.0 => ("Not locked".to_owned(), Status::Fail),
            _ => (
                format!("Locked for {:.1}% of the time", 100.0 * part),
                Status::NotSure,
            ),
        });
        let limit = Limit {
            low: -10.0,
            high: 10.0,
            uncertainty: 1.0,
        };
        let phase = r.rds_phase.map(|range| {
            let status = limit.status(range.mean);
            (format!("{:+.1}\u{b0}", range.mean), status)
        });
        checks.extend([
            check(
                "RDS subcarrier and pilot",
                of_rds(locked),
                "Locked",
                source("Anexo III, 4.1"),
                "The subcarrier must be the third harmonic of the pilot.",
            ),
            check(
                "RDS phase",
                of_rds(phase),
                "\u{b1} 10\u{b0}",
                source("Anexo III, 4.2"),
                "Mean distance from the nearest one of 0\u{b0} and 90\u{b0}.",
            ),
        ]);
    }
    checks
}

fn emission_check(r: &Results) -> Check {
    let result = r.emission.as_ref().map(|emission| {
        let mut text = format!(
            "{:+.1} dB margin at {:+.0} kHz",
            emission.margin,
            emission.margin_offset / 1e3
        );
        // A range without a measurement cannot pass.
        if let Some((low, high)) = emission.range().filter(|_| !emission.is_complete()) {
            text += &format!(", only {:.0} to {:+.0} kHz", low / 1e3, high / 1e3);
        }
        let is_good = emission.margin >= EMISSION_UNCERTAINTY && emission.is_complete();
        (text, pass_or(is_good, Status::NotSure))
    });
    let is_partial = r.emission.as_ref().is_some_and(|e| !e.is_complete());
    let note = if is_partial {
        "The receiver range ends before 600 kHz on one side. Select a frequency offset from -450 to \
         450 kHz in Settings for a full measurement."
    } else {
        "Relative to the carrier without modulation, with a bandwidth of 1 kHz. The uncertainty is \
         2 dB. An antenna also receives the stations on the adjacent channels, thus a level above \
         the limit is no proof."
    };
    check(
        "Unwanted emissions to \u{b1} 600 kHz",
        result,
        "-25 dB from 120 kHz, -35 dB from 240 kHz",
        "Anexo I, 1.1.6",
        note,
    )
}

fn mask_check(r: &Results) -> Check {
    let result = r.mask.map(|(margin, offset)| {
        let text = format!("{margin:+.1} dB margin at {:+.0} kHz", offset / 1e3);
        let is_quiet = r
            .carrier_to_noise
            .is_some_and(|range| range.minimum >= MASK_NOISE_RATIO);
        let is_good = margin >= EMISSION_UNCERTAINTY && is_quiet;
        (text, pass_or(is_good, Status::NotSure))
    });
    check(
        "Spectrum mask",
        result,
        "min. 0 dB margin",
        "ITU-R SM.1268",
        "The standard needs a C/N of 50 dB, which an 8-bit receiver cannot supply. An antenna also \
         receives other stations, thus a level above the mask is no proof.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONDITIONS: Conditions = Conditions {
        standard: Standard::Anatel,
        frequency_mhz: 100.0,
        power_limit_db: 0.0,
        clock_uncertainty_ppm: Some(1.0),
        inaccurate_settings: Vec::new(),
    };

    fn constant(value: f64) -> Option<Range> {
        Some(Range {
            minimum: value,
            mean: value,
            maximum: value,
        })
    }

    fn good() -> Results {
        Results {
            seconds: 900.0,
            peak: 72.5e3,
            highest_peak: 72.8e3,
            peaks_per_minute: 0,
            sure_peaks_per_minute: 0,
            fraction_above_limit: 0.0,
            exceedance: Vec::new(),
            power: Some(-1.0),
            carrier_offset: constant(-50.0),
            stereo_part: 1.0,
            pilot_deviation: constant(6750.0),
            pilot_frequency: constant(19_000.1),
            subcarrier_percent: constant(0.05),
            rds_deviation: constant(3000.0),
            rds_phase: constant(4.0),
            rds_locked_part: Some(1.0),
            unknown_subcarriers: constant(100.0),
            possible_peaks_per_minute: 0,
            rds_errors: constant(0.0),
            subcarriers: constant(3000.0),
            high_subcarriers: constant(0.0),
            carrier_to_noise: constant(51.0),
            am_noise: constant(-55.0),
            suitable: Some(true),
            clipped_percent: 0.0,
            lost_seconds: 0.0,
            emission: Some(EmissionReport {
                margin: 10.0,
                start: -600e3,
                step: 2e3,
                levels: vec![Some(-60.0); 601],
                ..Default::default()
            }),
            mask: Some((5.0, 100e3)),
            points: Vec::new(),
        }
    }

    #[test]
    fn verdicts() {
        type Change = fn(&mut Results);
        // The results for ANATEL and for the ITU.
        let cases: [(Change, Verdict, Verdict); 23] = [
            (|_| {}, Verdict::Pass, Verdict::Pass),
            (
                |r| r.pilot_deviation = constant(5000.0),
                Verdict::Fail,
                Verdict::Fail,
            ),
            // Only ANATEL has limits to 600 kHz, and a part of this range has no results.
            (
                |r| r.emission.as_mut().unwrap().levels[530..].fill(None),
                Verdict::NotSure,
                Verdict::Pass,
            ),
            // Each of these values is good, but the uncertainty goes beyond the limit.
            (|r| r.peak = 74e3, Verdict::Pass, Verdict::NotSure),
            (|r| r.peak = 81e3, Verdict::NotSure, Verdict::NotSure),
            (
                |r| r.highest_peak = 82e3,
                Verdict::NotSure,
                Verdict::NotSure,
            ),
            (
                |r| r.pilot_deviation = constant(7450.0),
                Verdict::NotSure,
                Verdict::NotSure,
            ),
            (
                |r| r.carrier_offset = constant(1950.0),
                Verdict::NotSure,
                Verdict::NotSure,
            ),
            (|r| r.power = Some(-0.1), Verdict::Pass, Verdict::NotSure),
            (
                |r| r.emission.as_mut().unwrap().margin = 1.0,
                Verdict::NotSure,
                Verdict::Pass,
            ),
            // The standard needs a better C/N for its mask.
            (
                |r| r.carrier_to_noise = constant(45.0),
                Verdict::Pass,
                Verdict::NotSure,
            ),
            // There are signals that the program does not know.
            (
                |r| r.unknown_subcarriers = constant(2000.0),
                Verdict::NotSure,
                Verdict::Pass,
            ),
            // A missing result is not a good result.
            (|r| r.suitable = None, Verdict::NotSure, Verdict::NotSure),
            (|r| r.emission = None, Verdict::NotSure, Verdict::Pass),
            (
                |r| r.rds_locked_part = Some(0.9),
                Verdict::NotSure,
                Verdict::NotSure,
            ),
            // With noise, a high peak is no proof against the station.
            (
                |r| {
                    r.peak = 90e3;
                    r.fraction_above_limit = 1e-3;
                    r.carrier_to_noise = constant(30.0);
                },
                Verdict::NotSure,
                Verdict::NotSure,
            ),
            // Between 75 and 77 kHz, the measurement is not sure. ANATEL permits 110% with RDS.
            (|r| r.peak = 76e3, Verdict::Pass, Verdict::NotSure),
            (
                |r| {
                    r.peak = 90e3;
                    r.fraction_above_limit = 1e-3;
                },
                Verdict::Fail,
                Verdict::Fail,
            ),
            (|r| r.power = Some(3.0), Verdict::Pass, Verdict::Fail),
            (
                |r| r.carrier_offset = constant(2030.0),
                Verdict::NotSure,
                Verdict::NotSure,
            ),
            (|r| r.seconds = 60.0, Verdict::NotSure, Verdict::NotSure),
            (
                |r| {
                    r.pilot_deviation = constant(5000.0);
                    r.lost_seconds = 0.1;
                },
                Verdict::NotValid,
                Verdict::NotValid,
            ),
            // A mono station without RDS.
            (
                |r| {
                    r.stereo_part = 0.0;
                    (r.pilot_deviation, r.pilot_frequency) = (None, None);
                    (r.subcarrier_percent, r.rds_deviation) = (None, None);
                    r.subcarriers = constant(0.0);
                },
                Verdict::Pass,
                Verdict::Pass,
            ),
        ];
        for (n, (change, anatel, itu)) in cases.into_iter().enumerate() {
            let mut results = good();
            change(&mut results);
            for (standard, expected) in [(Standard::Anatel, anatel), (Standard::Itu, itu)] {
                let conditions = Conditions {
                    standard,
                    ..CONDITIONS
                };
                let assessment = assess(&results, &conditions);
                assert_eq!(assessment.verdict, expected, "case {n}: {assessment:#?}");
            }
        }
    }

    #[test]
    fn highest_peak_has_two_values() {
        let value = |highest_peak| {
            let results = Results {
                peak: 74_760.0,
                highest_peak,
                ..good()
            };
            let checks = assess(&results, &CONDITIONS).station;
            let mut checks = checks.into_iter();
            checks
                .find(|c| c.name == "Highest peak deviation")
                .unwrap()
                .value
        };
        assert_eq!(value(74_760.0), "74.76 kHz (99.7%)");
        assert_eq!(
            value(75_300.0),
            "74.76 kHz (99.7%), single peaks to 75.30 kHz"
        );
    }

    #[test]
    fn frequent_peaks() {
        let status = |above_73, above_75, above_77, subcarriers| {
            let results = Results {
                peaks_per_minute: above_75,
                sure_peaks_per_minute: above_77,
                possible_peaks_per_minute: above_73,
                subcarriers: constant(subcarriers),
                ..good()
            };
            let checks = assess(&results, &CONDITIONS).station;
            let check = checks.iter().find(|c| c.name == "Peaks above 100%");
            check.unwrap().status
        };
        assert_eq!(status(15, 15, 15, 0.0), Status::Pass);
        // The real peaks can be higher or lower by 2 kHz.
        assert_eq!(status(16, 15, 15, 0.0), Status::NotSure);
        assert_eq!(status(16, 16, 15, 0.0), Status::NotSure);
        assert_eq!(status(16, 16, 16, 0.0), Status::Fail);
        // The two items of the Ato do not agree.
        assert_eq!(status(16, 16, 16, 3000.0), Status::NotSure);
    }

    #[test]
    fn inaccurate_settings_are_not_sure() {
        let conditions = Conditions {
            inaccurate_settings: vec!["Channel filter 200 kHz".to_owned()],
            ..CONDITIONS
        };
        let assessment = assess(&good(), &conditions);
        assert_eq!(assessment.verdict, Verdict::NotSure);
        // Without a receiver, there are no results for the carrier.
        let conditions = Conditions {
            clock_uncertainty_ppm: None,
            ..CONDITIONS
        };
        let results = Results {
            carrier_offset: None,
            ..good()
        };
        assert_eq!(assess(&results, &conditions).verdict, Verdict::NotSure);
    }

    /// A signal at 92 kHz that is not in the settings.
    #[test]
    fn unknown_subcarriers_are_found() {
        let mut inspection = Inspection::new(300e3);
        let tone = |n: i32| {
            let time = f64::from(n) / MPX_RATE;
            let wave = |f: f64| (std::f64::consts::TAU * f * time).sin();
            (60e3 * wave(1e3) + 3e3 * wave(57e3) + 2e3 * wave(92e3)) as f32
        };
        let mpx: Vec<f32> = (0..300_000).map(tone).collect();
        inspection.add_mpx(&mpx);
        let level = inspection.upper_level().unwrap();
        assert!((level - 2e3).abs() < 20.0, "{level}");
        assert_eq!(inspection.upper_level(), None);
    }

    #[test]
    fn phase_distance() {
        for (phase, distance) in [(3.0, 3.0), (88.0, -2.0), (-88.0, 2.0), (-20.0, -20.0)] {
            assert!((distance_from_axis(phase) - distance).abs() < 1e-9);
        }
    }
}
