//! The file with all settings. It is in the directory of the program, thus the program and its
//! settings can be together on a USB flash drive. Only a program from a Linux package uses the
//! directory of the user.

use crate::display::View;
use crate::inspection::Plan;
use crate::monitoring::MonitoringStorage;
use crate::recorder::RecorderSettings;
use crate::remote::Remote;
use crate::settings::Settings;
use crate::uecp::UecpSettings;
use mpx_input::{Error, Profile};
use mpx_meter::IntervalReport;
use mpx_scan::KnownStation;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const FILE_NAME: &str = "desvio75-settings.json";
/// Name of the file when the program had the name `mpx`.
const EARLIER_NAME: &str = "mpx-settings.json";

/// All stored data.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Contents {
    pub settings: Settings,
    /// Calibration of each receiver. The name is usually the serial number.
    pub receivers: BTreeMap<String, Profile>,
    /// Selections for the curves of the web page.
    pub view: View,
    /// Data of the web page, for example the stored frequencies. Only the web page uses them.
    pub preferences: Map<String, Value>,
    pub remote: Remote,
    /// Data of the last inspection, for the next one.
    pub inspection: Plan,
    /// Known stations, to find changes with a scan of the band.
    pub reference: Option<Reference>,
    pub monitoring: MonitoringStorage,
    pub recorder: RecorderSettings,
    pub uecp: UecpSettings,
    /// Stored results, to compare antennas, receivers or settings.
    pub readings: Vec<StoredReading>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredReading {
    pub name: String,
    /// Local date and time.
    pub time: String,
    #[serde(flatten)]
    pub reading: Reading,
}

/// Results of some seconds, with the data of the receiver.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub frequency_mhz: f64,
    pub gain: Option<f64>,
    pub dbuv: Option<f64>,
    pub report: IntervalReport,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    pub date: String,
    pub stations: Vec<KnownStation>,
}

/// Reads the file at the start and writes it after each change.
///
/// A thread writes the file, because a slow USB drive must not stop the measurements.
pub struct Storage {
    pub contents: Contents,
    path: PathBuf,
    writer: Option<Writer>,
}

struct Writer {
    texts: Sender<String>,
    results: Receiver<Result<(), String>>,
    thread: JoinHandle<()>,
}

impl Storage {
    /// The settings file in the directory of the program, or in the directory of the user if a
    /// Linux package installed the program.
    pub fn default_path() -> Result<PathBuf, Error> {
        let program = std::env::current_exe()?;
        if !is_from_package(&program) {
            return Ok(program.with_file_name(FILE_NAME));
        }
        let directory = data_directory().ok_or("The variable HOME is missing. Use --settings")?;
        fs::create_dir_all(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        Ok(directory.join(FILE_NAME))
    }

    /// Finds errors in a file without a change. A file that does not exist is not an error.
    pub fn check(path: &Path) -> Result<(), Error> {
        match fs::read_to_string(path) {
            Ok(text) => parse(&text)?.remote.check(),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Reads the file. If it does not exist, uses the settings of earlier versions of this program:
    /// a file with a different name, or files in the directory of the user.
    pub fn open(path: PathBuf) -> Result<Self, Error> {
        let earlier = path.with_file_name(EARLIER_NAME);
        let is_usual = path.file_name().is_some_and(|name| name == FILE_NAME);
        let source = if is_usual && !path.exists() && earlier.exists() {
            &earlier
        } else {
            &path
        };
        let contents = match fs::read_to_string(source) {
            Ok(text) => parse(&text).map_err(|error| {
                format!(
                    "{}: {error}. Correct the file, or give it a different name to start with \
                     the default settings",
                    source.display()
                )
            })?,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                old_directory().map_or_else(Contents::default, |old| read_old_files(&old))
            }
            Err(error) => return Err(format!("{}: {error}", source.display()).into()),
        };
        let writer = Writer::start(path.clone())?;
        let storage = Self {
            contents,
            path,
            writer: Some(writer),
        };
        // This shows immediately if the program cannot write into the directory.
        storage.save()?;
        Ok(storage)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes the file after a short time. [`Self::result`] gives the result.
    pub fn save(&self) -> Result<(), Error> {
        let text = serde_json::to_string_pretty(&self.contents)?;
        if let Some(writer) = &self.writer {
            // Without the thread, there was an error before.
            let _ = writer.texts.send(text);
        }
        Ok(())
    }

    /// Waits until the last change is in the file.
    pub fn close(mut self) -> Result<(), Error> {
        let Some(Writer {
            texts,
            thread,
            results,
        }) = self.writer.take()
        else {
            return Ok(());
        };
        drop(texts);
        let _ = thread.join();
        Ok(results.try_iter().last().unwrap_or(Ok(()))?)
    }

    /// Result of the last write operation. `None` if there is no new result.
    pub fn result(&self) -> Option<Result<(), String>> {
        self.writer.as_ref()?.results.try_iter().last()
    }
}

impl Drop for Storage {
    /// Waits until the last change is in the file.
    fn drop(&mut self) {
        if let Some(Writer { texts, thread, .. }) = self.writer.take() {
            drop(texts);
            let _ = thread.join();
        }
    }
}

impl Writer {
    fn start(path: PathBuf) -> Result<Self, Error> {
        let (texts, new_texts) = channel::<String>();
        let (result_sender, results) = channel();
        let thread = thread::Builder::new()
            .name("settings".to_owned())
            .spawn(move || {
                while let Ok(first) = new_texts.recv() {
                    let text = last_text(first, &new_texts);
                    let result =
                        write(&path, &text).map_err(|error| format!("{}: {error}", path.display()));
                    let _ = result_sender.send(result);
                }
            })?;
        Ok(Self {
            texts,
            results,
            thread,
        })
    }
}

/// Waits until there is no new change for a short time, to write only the last one.
fn last_text(first: String, new_texts: &Receiver<String>) -> String {
    const QUIET_TIME: Duration = Duration::from_millis(400);
    let mut text = first;
    loop {
        match new_texts.recv_timeout(QUIET_TIME) {
            Ok(new) => text = new,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return text,
        }
    }
}

/// Replaces the file only when the new one is complete.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("new");
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    // The file has the key of the remote access.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    // An old file can have different permissions.
    let _ = fs::remove_file(&temporary);
    let mut file = options.open(&temporary)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

fn parse(text: &str) -> Result<Contents, Error> {
    let contents: Contents = serde_json::from_str(text)?;
    contents.settings.check()?;
    contents.view.check()?;
    contents.inspection.check()?;
    contents.monitoring.settings.check()?;
    contents.recorder.check()?;
    contents.uecp.check()?;
    for (name, profile) in &contents.receivers {
        profile
            .check()
            .map_err(|error| format!("receiver '{name}': {error}"))?;
    }
    Ok(contents)
}

/// Users cannot write into the directories of the packages. `/usr/local` is not one of them.
fn is_from_package(program: &Path) -> bool {
    cfg!(unix) && program.starts_with("/usr") && !program.starts_with("/usr/local")
}

/// A variable of the system that has a value.
fn variable(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

/// Directory of the user for the data of an installed program.
fn data_directory() -> Option<PathBuf> {
    let base = variable("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| variable("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    Some(base?.join("desvio75"))
}

/// Directory where earlier versions stored the settings.
fn old_directory() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        variable("APPDATA").map(PathBuf::from)
    } else {
        variable("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| variable("HOME").map(|home| PathBuf::from(home).join(".config")))
    };
    Some(base?.join("mpx"))
}

/// Copies the settings of earlier versions. Files with errors are ignored.
fn read_old_files(directory: &Path) -> Contents {
    fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
        serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
    }
    let receivers = fs::read_dir(directory.join("receivers"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|entry| {
            let name = entry.path().file_stem()?.to_str()?.to_owned();
            let profile = read(&entry.path()).filter(|p: &Profile| p.check().is_ok())?;
            Some((name, profile))
        })
        .collect();
    Contents {
        settings: read(&directory.join("display.json"))
            .filter(|settings: &Settings| settings.check().is_ok())
            .unwrap_or_default(),
        receivers,
        ..Contents::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty directory that is removed at the end of the test.
    struct Directory(PathBuf);

    impl Directory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("mpx-storage-{name}-{}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn last_change_is_in_the_file() {
        let directory = Directory::new("change");
        let path = directory.0.join(FILE_NAME);
        let mut storage = Storage::open(path.clone()).unwrap();
        for ppm in [-1.0, -2.0] {
            let profile = Profile {
                ppm: Some(ppm),
                level: None,
            };
            storage
                .contents
                .receivers
                .insert("00000001".to_owned(), profile);
            storage.save().unwrap();
        }
        storage.contents.view.scope_ms = 20.0;
        storage.save().unwrap();
        let expected = storage.contents.clone();
        drop(storage);
        let files = fs::read_dir(&directory.0).unwrap().count();
        assert_eq!(files, 1, "there must be only one file");
        assert_eq!(Storage::open(path).unwrap().contents, expected);
        assert_eq!(expected.receivers["00000001"].ppm, Some(-2.0));
    }

    #[test]
    fn settings_with_the_earlier_name_continue() {
        let directory = Directory::new("earlier");
        let [earlier, path] = [EARLIER_NAME, FILE_NAME].map(|name| directory.0.join(name));
        let frequency = |path: &Path| {
            let storage = Storage::open(path.to_owned()).unwrap();
            storage.contents.settings.frequency_mhz
        };
        fs::write(&earlier, r#"{"settings": {"frequency_mhz": 94.5}}"#).unwrap();
        assert_eq!(frequency(&path), 94.5);
        // From now on, only the new file is important. A file with a name from the user has no
        // relation to the earlier one.
        fs::write(&earlier, r#"{"settings": {"frequency_mhz": 90.1}}"#).unwrap();
        assert_eq!(frequency(&path), 94.5);
        assert_ne!(frequency(&directory.0.join("other.json")), 90.1);
    }

    #[test]
    fn a_file_with_errors_is_not_replaced() {
        let directory = Directory::new("error");
        let path = directory.0.join(FILE_NAME);
        for text in [
            "{",
            r#"{"settings": {"frequency_mhz": 5}}"#,
            r#"{"receivers": {"a": {"ppm": 900}}}"#,
            r#"{"view": {"scope_ms": 0}}"#,
        ] {
            fs::write(&path, text).unwrap();
            assert!(Storage::open(path.clone()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_an_installed_program_uses_the_directory_of_the_user() {
        let is_installed = |path: &str| is_from_package(Path::new(path));
        assert!(is_installed("/usr/bin/desvio75"));
        assert!(!is_installed("/usr/local/bin/desvio75"));
        assert!(!is_installed("/home/user/desvio75/desvio75"));
    }

    #[test]
    fn a_missing_directory_gives_an_error() {
        let directory = Directory::new("missing");
        let storage = Storage::open(directory.0.join("no").join(FILE_NAME)).unwrap();
        let results = &storage.writer.as_ref().unwrap().results;
        let result = results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(result.unwrap_err().contains(FILE_NAME));
    }

    #[test]
    fn settings_of_earlier_versions_are_used() {
        let directory = Directory::new("old");
        let receivers = directory.0.join("receivers");
        fs::create_dir_all(&receivers).unwrap();
        fs::write(
            directory.0.join("display.json"),
            r#"{"frequency_mhz": 104.5}"#,
        )
        .unwrap();
        fs::write(receivers.join("00000001.json"), r#"{"ppm": -2}"#).unwrap();
        fs::write(receivers.join("wrong.json"), "{").unwrap();
        let contents = read_old_files(&directory.0);
        assert_eq!(contents.settings.frequency_mhz, 104.5);
        assert_eq!(contents.receivers.len(), 1);
        assert_eq!(contents.receivers["00000001"].ppm, Some(-2.0));
    }
}
