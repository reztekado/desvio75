//! Log files: one CSV file for each day, and one with all alarms.

use jiff::ZonedDateTime;
use jiff::civil::Date;
use mpx_input::Error;
use mpx_meter::{IntervalReport, Range};
use serde::Serialize;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};

const DIRECTORY: &str = "desvio75-logs";
const ALARM_FILE: &str = "alarms.csv";
const ALARM_HEADER: &str = "time,state,alarm,frequency_mhz,station,text";

/// Results of one interval.
#[derive(Clone, Debug)]
pub struct Row {
    pub time: ZonedDateTime,
    pub frequency_mhz: f64,
    pub name: String,
    pub pi: Option<u16>,
    pub ps: Option<String>,
    pub gain: Option<f64>,
    pub dbuv: Option<f64>,
    pub report: IntervalReport,
}

/// Number with a fixed number of decimals. Empty without a value.
fn number(value: Option<f64>, decimals: usize) -> String {
    let value = value.filter(|value| value.is_finite());
    value.map_or(String::new(), |value| {
        let text = format!("{value:.decimals$}");
        // The value -0.0 has no sign.
        match text.strip_prefix('-') {
            Some(rest) if rest.chars().all(|c| "0.".contains(c)) => rest.to_owned(),
            _ => text,
        }
    })
}

/// A text for a CSV file. Spreadsheets execute a text that starts with some characters, and a
/// station can send any text.
pub fn quote(text: &str) -> String {
    let apostrophe = if text.starts_with(['=', '+', '-', '@']) {
        "'"
    } else {
        ""
    };
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("\"{apostrophe}{}\"", text.replace('"', "\"\""))
}

fn time_text(time: &ZonedDateTime) -> String {
    time.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

impl Row {
    /// Name and text of each column.
    fn columns(&self) -> [(&'static str, String); 24] {
        let r = &self.report;
        let mean = |range: Option<Range>| range.map(|r| r.mean);
        let khz = |value: Option<f64>| number(value.map(|hertz| hertz / 1e3), 2);
        [
            ("time", time_text(&self.time)),
            ("frequency_mhz", self.frequency_mhz.to_string()),
            ("station", quote(&self.name)),
            (
                "pi",
                self.pi.map_or(String::new(), |pi| format!("{pi:04X}")),
            ),
            ("ps", quote(self.ps.as_deref().unwrap_or("").trim())),
            ("seconds", number(Some(r.seconds), 1)),
            ("level_dbfs", number(mean(r.level_dbfs), 1)),
            ("gain_db", number(self.gain, 1)),
            ("level_dbuv", number(self.dbuv, 1)),
            (
                "carrier_to_noise_min_db",
                number(r.carrier_to_noise.map(|r| r.minimum), 1),
            ),
            ("carrier_offset_hz", number(mean(r.carrier_offset), 0)),
            ("peak_max_khz", khz(r.peak.map(|r| r.maximum))),
            ("peak_mean_khz", khz(mean(r.peak))),
            ("overshoots_75_khz", r.overshoots.to_string()),
            (
                "percent_above_77_khz",
                number(Some(r.percent_above_limit), 6),
            ),
            ("mpx_power_60s_max_dbr", number(r.highest_power, 2)),
            ("mpx_power_mean_dbr", number(r.mean_power, 2)),
            ("pilot_khz", khz(mean(r.pilot))),
            ("pilot_hz", number(mean(r.pilot_frequency), 2)),
            ("rds_khz", khz(mean(r.rds))),
            (
                "rds_errors_percent",
                number(mean(r.rds_errors).map(|part| 100.0 * part), 1),
            ),
            ("left_db", number(mean(r.left), 1)),
            ("right_db", number(mean(r.right), 1)),
            ("loudness_lufs", number(mean(r.loudness), 1)),
        ]
    }

    pub fn line(&self) -> String {
        self.columns().map(|(_, text)| text).join(",")
    }

    fn header(&self) -> String {
        self.columns().map(|(name, _)| name).join(",")
    }
}

/// One line for a file.
struct Line {
    file: String,
    header: String,
    text: String,
    /// Older files are deleted.
    first_day: Option<Date>,
}

/// Name and size of a file for the display.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LogFile {
    name: String,
    size: u64,
}

/// The directory with the log files. It is near the settings file.
#[derive(Clone, Debug)]
pub struct LogDirectory(PathBuf);

impl LogDirectory {
    pub fn new(settings: &Path) -> Self {
        Self(settings.with_file_name(DIRECTORY))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    fn day_of(name: &str) -> Option<Date> {
        let date = name.strip_suffix(".csv")?;
        // The parser also accepts other formats.
        date.parse().ok().filter(|d: &Date| d.to_string() == date)
    }

    /// Path of a log file. Other files are not possible, because the name can come from the browser.
    fn file(&self, name: &str) -> Option<PathBuf> {
        let is_log = name == ALARM_FILE || Self::day_of(name).is_some();
        is_log.then(|| self.0.join(name))
    }

    /// The program must not open other files, because a pipe or a device can stop it.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.file(name)?).ok()
    }

    /// All files, with the newest one first.
    fn list(&self) -> Vec<LogFile> {
        let files = fs::read_dir(&self.0).into_iter().flatten().flatten();
        let mut files: Vec<LogFile> = files
            .filter_map(|file| {
                let name = file.file_name().into_string().ok()?;
                self.file(&name)?;
                let size = file.metadata().ok()?.len();
                Some(LogFile { name, size })
            })
            .collect();
        // The file of the alarms is first.
        files.sort_by(|a, b| b.name.cmp(&a.name));
        files
    }

    fn write(&self, line: &Line) -> Result<(), Error> {
        fs::create_dir_all(&self.0)?;
        let path = self.0.join(&line.file);
        let is_new = !path.exists();
        let mut file = File::options().append(true).create(true).open(&path)?;
        let text = if is_new {
            // The mark tells spreadsheets that the text is UTF-8.
            format!("\u{feff}{}\r\n{}\r\n", line.header, line.text)
        } else {
            format!("{}\r\n", line.text)
        };
        file.write_all(text.as_bytes())?;
        if is_new && let Some(first_day) = line.first_day {
            self.delete_before(first_day);
        }
        Ok(())
    }

    fn delete_before(&self, first_day: Date) {
        for LogFile { name, .. } in self.list() {
            if Self::day_of(&name).is_some_and(|day| day < first_day) {
                let _ = fs::remove_file(self.0.join(name));
            }
        }
    }
}

/// Writes the files in a thread, because a slow drive must not stop the measurements.
pub struct LogWriter {
    lines: Option<Sender<Line>>,
    /// The list of the files after a change, or the error.
    results: Receiver<Result<Vec<LogFile>, String>>,
    thread: Option<JoinHandle<()>>,
    /// Files at the last result.
    pub files: Vec<LogFile>,
    pub error: Option<String>,
}

impl LogWriter {
    pub fn new(directory: LogDirectory) -> Result<Self, Error> {
        let files = directory.list();
        let (lines, new_lines) = channel::<Line>();
        let (sender, results) = channel();
        let thread = thread::Builder::new()
            .name("log".to_owned())
            .spawn(move || {
                for line in new_lines {
                    let result = directory.write(&line);
                    let path = || directory.path().join(&line.file).display().to_string();
                    let _ = sender.send(match result {
                        Ok(()) => Ok(directory.list()),
                        Err(error) => Err(format!("{}: {error}", path())),
                    });
                }
            })?;
        Ok(Self {
            lines: Some(lines),
            results,
            thread: Some(thread),
            files,
            error: None,
        })
    }

    fn write(&self, line: Line) {
        if let Some(lines) = &self.lines {
            let _ = lines.send(line);
        }
    }

    pub fn add(&self, row: &Row, keep_days: u32) {
        let day = row.time.date();
        let first_day = day.checked_sub(jiff::Span::new().days(i64::from(keep_days)));
        self.write(Line {
            file: format!("{day}.csv"),
            header: row.header(),
            text: row.line(),
            first_day: first_day.ok(),
        });
    }

    pub fn add_alarm(&self, event: &mpx_alarm::Event) {
        let state = if event.is_start { "start" } else { "end" };
        let kind = serde_json::to_string(&event.kind).unwrap_or_default();
        let station = &event.station;
        self.write(Line {
            file: ALARM_FILE.to_owned(),
            header: ALARM_HEADER.to_owned(),
            text: format!(
                "{},{state},{},{},{},{}",
                time_text(&event.time),
                kind.trim_matches('"'),
                station.frequency_mhz,
                quote(&station.name),
                quote(&event.text)
            ),
            first_day: None,
        });
    }

    /// Uses the results of the thread. Gives true if the list of the files or the error is new.
    pub fn update(&mut self) -> bool {
        let Some(result) = self.results.try_iter().last() else {
            return false;
        };
        let names = |files: &[LogFile]| -> Vec<String> {
            files.iter().map(|file| file.name.clone()).collect()
        };
        let before = (names(&self.files), self.error.clone());
        match result {
            Ok(files) => (self.files, self.error) = (files, None),
            Err(error) => self.error = Some(error),
        }
        before != (names(&self.files), self.error.clone())
    }
}

impl Drop for LogWriter {
    /// Waits until all lines are in the files.
    fn drop(&mut self) {
        drop(self.lines.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(day: &str) -> Row {
        Row {
            time: format!("{day}T12:30:00-03:00[-03:00]").parse().unwrap(),
            frequency_mhz: 104.5,
            name: "=1+1, \"A\"".to_owned(),
            pi: Some(0xB045),
            ps: None,
            gain: None,
            dbuv: Some(-0.04),
            report: IntervalReport {
                seconds: 60.0,
                ..Default::default()
            },
        }
    }

    #[test]
    fn each_day_has_a_file_and_old_ones_are_deleted() {
        let directory = std::env::temp_dir().join(format!("desvio75-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let logs = LogDirectory::new(&directory.join("settings.json"));
        let writer = LogWriter::new(logs.clone()).unwrap();
        for day in ["2026-12-01", "2026-12-28", "2026-12-29", "2026-12-29"] {
            writer.add(&row(day), 10);
        }
        drop(writer);
        let names: Vec<String> = logs.list().into_iter().map(|file| file.name).collect();
        assert_eq!(names, ["2026-12-29.csv", "2026-12-28.csv"]);
        let text = String::from_utf8(logs.read("2026-12-29.csv").unwrap()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("\u{feff}time,frequency_mhz,station,pi,"));
        let start = "2026-12-29T12:30:00-03:00,104.5,\"'=1+1, \"\"A\"\"\",B045,\"\",60.0,,,0.0,";
        assert!(lines[1].starts_with(start), "{}", lines[1]);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn only_log_files_can_be_read() {
        let logs = LogDirectory::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("x").as_path());
        for name in [
            "../Cargo.toml",
            "/dev/zero",
            "2026-12-29",
            "2026-12-29.csv/..",
            "x.csv",
            "",
        ] {
            assert!(logs.file(name).is_none(), "{name}");
        }
        assert!(LogDirectory::day_of("2026-12-29.csv").is_some());
        assert!(LogDirectory::day_of("2026-12-29T10:00.csv").is_none());
    }
}
