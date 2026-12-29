//! Inspection of a station, and the files with its results.

use crate::pdf;
use crate::settings::{Settings, SourceKind};
use jiff::ZonedDateTime;
use mpx_dsp::FrontEndConfig;
use mpx_input::Error;
use mpx_meter::{
    Assessment, Conditions, Deemphasis, DeviationConfig, Inspection, MaskReport, PeakResponse,
    Report, Results, Standard, Verdict, assess,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const DIRECTORY: &str = "desvio75-reports";
/// Possible clock error of a dongle in ppm, with and without a calibration. The data sheet of the
/// RTL-SDR Blog V3 has a temperature drift of 0.5 to 1 ppm, and an initial error of 0 to 2 ppm.
const CLOCK_ERROR: [f64; 2] = [1.0, 3.0];
/// A shorter inspection has no 60 s MPX power.
const MIN_SECONDS: f64 = 60.0;

/// Data from the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub standard: Standard,
    pub minutes: f64,
    pub station: String,
    pub place: String,
    pub operator: String,
    pub notes: String,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            standard: Standard::default(),
            minutes: 15.0,
            station: String::new(),
            place: String::new(),
            operator: String::new(),
            notes: String::new(),
        }
    }
}

impl Plan {
    pub fn check(&self) -> Result<(), Error> {
        const MAX_TEXT: usize = 500;
        if !(1.0..=60.0).contains(&self.minutes) {
            return Err("the time of the inspection must be from 1 to 60 minutes".into());
        }
        let texts = [&self.station, &self.place, &self.operator, &self.notes];
        if texts.iter().any(|text| text.chars().count() > MAX_TEXT) {
            return Err(format!("a text can have {MAX_TEXT} characters or less").into());
        }
        Ok(())
    }
}

/// Time of an active inspection in seconds.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Progress {
    seconds: f64,
    total: f64,
}

pub struct ActiveInspection {
    plan: Plan,
    started: ZonedDateTime,
    meter: Inspection,
}

impl ActiveInspection {
    /// `station` is its frequency relative to the center of the receiver.
    pub fn new(plan: Plan, station: f64) -> Self {
        Self {
            plan,
            started: ZonedDateTime::now(),
            meter: Inspection::new(station),
        }
    }

    pub fn meter(&mut self) -> &mut Inspection {
        &mut self.meter
    }

    pub fn progress(&self, report: &Report) -> Progress {
        Progress {
            seconds: report.statistics.seconds,
            total: self.plan.minutes * 60.0,
        }
    }

    pub fn is_complete(&self, report: &Report) -> bool {
        report.statistics.seconds >= self.plan.minutes * 60.0
    }

    /// Makes the document. `is_calibrated` is true if the clock error of the receiver is known.
    pub fn finish(
        self,
        report: &Report,
        mask: &MaskReport,
        settings: &Settings,
        is_calibrated: bool,
    ) -> Result<Document, Error> {
        if report.statistics.seconds < MIN_SECONDS {
            return Err("An inspection needs one minute or more.".into());
        }
        let conditions = Conditions {
            standard: self.plan.standard,
            frequency_mhz: settings.frequency_mhz,
            power_limit_db: settings.power_limit_db,
            clock_uncertainty_ppm: report
                .reflection
                .as_ref()
                .map(|_| CLOCK_ERROR[usize::from(!is_calibrated)]),
            inaccurate_settings: inaccurate_settings(settings, report.reflection.is_some()),
        };
        let results = self.meter.results(report, mask);
        Ok(Document {
            program: format!("Desvio75 {}", crate::version()),
            started: self.started.strftime("%Y-%m-%d %H:%M:%S %:z").to_string(),
            id: format!(
                "{}_{}MHz",
                self.started.strftime("%Y-%m-%d_%H%M%S"),
                settings.frequency_mhz
            ),
            assessment: assess(&results, &conditions),
            rds: rds_rows(report),
            settings: settings_rows(settings, is_calibrated),
            plan: self.plan,
            conditions,
            results,
        })
    }
}

/// Settings that decrease the peaks or disturb the measurement.
fn inaccurate_settings(settings: &Settings, has_receiver: bool) -> Vec<String> {
    let front_end = FrontEndConfig::default();
    let mut texts = Vec::new();
    if has_receiver {
        let (width, offset) = (settings.bandwidth_khz, settings.offset_khz);
        if width * 1e3 < front_end.bandwidth {
            texts.push(format!("channel filter of only {width} kHz"));
        }
        if offset.abs() < width / 2.0 + 25.0 {
            texts.push(format!("frequency offset of only {offset} kHz"));
        }
    } else {
        // The user typed the deviation for the full range of this source.
        texts.push("level of the MPX source not verified".to_owned());
    }
    if settings.deviation_bandwidth_khz * 1e3 < DeviationConfig::MAX_BANDWIDTH {
        let khz = settings.deviation_bandwidth_khz;
        texts.push(format!("deviation only up to {khz} kHz"));
    }
    if settings.peak_response != PeakResponse::Instant {
        texts.push("slow peak detector".to_owned());
    }
    texts
}

/// All data of a report. The JSON file has the same structure.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub program: String,
    /// Local date and time, and the difference from UTC.
    pub started: String,
    pub plan: Plan,
    pub conditions: Conditions,
    pub assessment: Assessment,
    pub rds: Vec<(String, String)>,
    pub settings: Vec<(String, String)>,
    pub results: Results,
}

impl Document {
    /// Name of the station from the user, or from RDS.
    pub fn station(&self) -> &str {
        if self.plan.station.is_empty() {
            let ps = self.rds.iter().find(|(name, _)| name == "PS");
            ps.map_or("", |(_, ps)| ps.trim())
        } else {
            &self.plan.station
        }
    }
}

fn rds_rows(report: &Report) -> Vec<(String, String)> {
    let data = &report.rds.data;
    let yes_no = |value: bool| if value { "Yes" } else { "No" }.to_owned();
    let frequencies: Vec<String> = data
        .alternative_frequencies
        .iter()
        .map(|&f| format!("{:.1}", f64::from(f) / 10.0))
        .collect();
    let rows = [
        ("PI", data.pi.map(|pi| format!("{pi:04X}"))),
        ("PS", data.ps.clone()),
        ("Radio text", data.radio_text.clone()),
        ("Program type", data.pty.map(|pty| pty.to_string())),
        ("Traffic program", data.traffic_program.map(yes_no)),
        (
            "Alternative frequencies (MHz)",
            (!frequencies.is_empty()).then(|| frequencies.join(", ")),
        ),
        ("Clock of the station", data.clock_time.clone()),
    ];
    let rows = rows.into_iter();
    rows.filter_map(|(name, value)| Some((name.to_owned(), value?)))
        .collect()
}

fn settings_rows(settings: &Settings, is_calibrated: bool) -> Vec<(String, String)> {
    let source = match settings.source {
        SourceKind::RtlSdr => "RTL-SDR dongle",
        SourceKind::Simulator => "Simulator (no real station)",
        SourceKind::SoundCard => "Sound card (MPX signal)",
        SourceKind::File => "File",
    };
    let clock = if is_calibrated {
        "Calibrated"
    } else {
        "Not calibrated"
    };
    let deemphasis = match settings.deemphasis {
        Deemphasis::Us50 => "50 \u{b5}s",
        Deemphasis::Us75 => "75 \u{b5}s",
    };
    let rows = [
        ("Signal source", source.to_owned()),
        ("Receiver clock", clock.to_owned()),
        (
            "Channel filter",
            format!("{:.0} kHz", settings.bandwidth_khz),
        ),
        (
            "Peak deviation includes",
            format!("0 to {:.0} kHz", settings.deviation_bandwidth_khz),
        ),
        ("Peak detector", format!("{:?}", settings.peak_response)),
        ("De-emphasis", deemphasis.to_owned()),
    ];
    rows.map(|(name, value)| (name.to_owned(), value)).into()
}

/// Reads the text of a JSON file.
fn read(path: &Path) -> Result<Document, Error> {
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

/// One line of the list of reports.
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    id: String,
    started: String,
    frequency_mhz: f64,
    station: String,
    standard: &'static str,
    verdict: Verdict,
}

impl Entry {
    fn new(document: &Document) -> Self {
        Self {
            id: document.id.clone(),
            started: document.started.clone(),
            frequency_mhz: document.conditions.frequency_mhz,
            station: document.station().to_owned(),
            standard: document.conditions.standard.title(),
            verdict: document.assessment.verdict,
        }
    }
}

/// The directory with the reports. It is near the settings file.
#[derive(Clone, Debug)]
pub struct ReportFiles {
    directory: PathBuf,
}

impl ReportFiles {
    pub fn new(settings: &Path) -> Self {
        Self {
            directory: settings.with_file_name(DIRECTORY),
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The name comes from the browser, thus it must not contain a different directory.
    fn path(&self, id: &str) -> Result<PathBuf, Error> {
        let is_permitted = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        if id.is_empty() || id.starts_with('.') || !id.chars().all(is_permitted) {
            return Err("this is not the name of a report".into());
        }
        Ok(self.directory.join(format!("{id}.json")))
    }

    /// All reports, with the newest one first. Files with errors are not in the list.
    pub fn list(&self) -> Vec<Entry> {
        let files = fs::read_dir(&self.directory).into_iter().flatten();
        let mut entries: Vec<Entry> = files
            .flatten()
            .filter_map(|file| {
                let document = read(&file.path()).ok()?;
                let name = file.file_name();
                // The name of a copied file can be different.
                (name.to_str()?.strip_suffix(".json")? == document.id)
                    .then(|| Entry::new(&document))
            })
            .collect();
        entries.sort_by(|a, b| b.id.cmp(&a.id));
        entries
    }

    pub fn save(&self, document: &Document) -> Result<(), Error> {
        let path = self.path(&document.id)?;
        let write = || {
            fs::create_dir_all(&self.directory)?;
            fs::write(&path, serde_json::to_string_pretty(document)?)
        };
        write().map_err(|error| format!("{}: {error}", path.display()).into())
    }

    pub fn delete(&self, id: &str) -> Result<(), Error> {
        Ok(fs::remove_file(self.path(id)?)?)
    }

    /// Content of a file for the browser: the type and the data. `None` if it does not exist.
    pub fn file(&self, name: &str) -> Option<(&'static str, Vec<u8>)> {
        let (id, kind) = name.rsplit_once('.')?;
        let path = self.path(id).ok()?;
        match kind {
            "json" => Some(("application/json", fs::read(path).ok()?)),
            "pdf" => Some(("application/pdf", pdf::render(&read(&path).ok()?))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::{Kernels, SimdLevel};
    use mpx_meter::{Analyzer, AnalyzerConfig, MaskDetector, MaskMeter, Status};
    use mpx_sim::{FmConfig, FmGenerator, Preset};

    #[test]
    fn a_name_cannot_select_a_different_directory() {
        let files = ReportFiles::new(Path::new("/data/settings.json"));
        assert!(files.path("2026-12-29_153000_104.5MHz").is_ok());
        for name in ["", "..", "../desvio75-settings", "a/b", "a\\b", "C:x", ".x"] {
            assert!(files.path(name).is_err(), "{name}");
        }
    }

    /// The simulated station during one minute, from the samples to the files.
    #[test]
    fn report_of_a_station() {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut generator = FmGenerator::new(&FmConfig {
            sample_rate: 2.4e6,
            carrier_offset: 300e3,
            level_dbfs: -3.0,
            noise: None,
            echo: None,
            am: None,
            mpx: Preset::find("station").unwrap().config(),
        });
        let config = AnalyzerConfig::default();
        let mut analyzer = Analyzer::new(kernels, &config);
        let mut mask = MaskMeter::new(MaskDetector::default());
        let mut bytes = vec![0; 480_000];
        let plan = Plan {
            minutes: 1.0,
            ..Default::default()
        };
        let mut inspection = ActiveInspection::new(plan, 300e3);
        let mut report = analyzer.report();
        while !inspection.is_complete(&report) {
            generator.fill_u8(&mut bytes);
            analyzer.process_u8_with(&bytes, |signals| {
                inspection.meter().add_mpx(signals.mpx);
            });
            mask.process(analyzer.wide());
            inspection.meter().add_samples(&bytes);
            report = analyzer.report();
            inspection.meter().update(&report, 0.0, 0.0);
        }
        let settings = Settings::default();
        let document = inspection
            .finish(&report, &mask.report(), &settings, true)
            .unwrap();
        let assessment = &document.assessment;
        // One minute is too short.
        assert_eq!(assessment.verdict, Verdict::NotSure, "{assessment:#?}");
        let results = assessment.station.iter();
        for check in results.filter(|check| check.name != "MPX power") {
            assert_eq!(check.status, Status::Pass, "{check:#?}");
        }
        assert_eq!(document.results.points.len(), 60);
        assert!(document.results.power.is_some());

        let directory =
            std::env::temp_dir().join(format!("desvio75-report-{}", std::process::id()));
        let files = ReportFiles::new(&directory.join("settings.json"));
        assert!(files.list().is_empty());
        files.save(&document).unwrap();
        let entries = files.list();
        assert_eq!(entries[0].station, "DESVIO75");
        let id = &entries[0].id;
        let (_, pdf) = files.file(&format!("{id}.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let (_, json) = files.file(&format!("{id}.json")).unwrap();
        let copy: Document = serde_json::from_slice(&json).unwrap();
        assert_eq!(copy.assessment, document.assessment);
        files.delete(id).unwrap();
        assert!(files.file(&format!("{id}.pdf")).is_none());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn plan_limits() {
        assert!(Plan::default().check().is_ok());
        for minutes in [0.0, 61.0, f64::NAN] {
            let plan = Plan {
                minutes,
                ..Default::default()
            };
            assert!(plan.check().is_err());
        }
    }
}
