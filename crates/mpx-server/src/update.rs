//! Replaces the program with a new version, and starts it.

use mpx_input::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

/// Command of the program that [`Program::check`] uses. A program without it is too old, and could
/// not be updated again.
pub const CHECK_COMMAND: &str = "check-update";
/// Start of the answer to this command, before the version. The program had the name `mpx` before, and
/// those versions must also accept the new ones. Thus this text and [`PREVIOUS`] do not change.
pub const CHECK_ANSWER: &str = "mpx ";
/// Tells a new version where the old one is.
const PREVIOUS: &str = "MPX_PREVIOUS";

/// The file of this program.
#[derive(Clone, Debug)]
pub struct Program {
    path: PathBuf,
}

/// Type of a program file.
#[derive(Debug, PartialEq, Eq)]
struct Platform {
    system: &'static str,
    bits: u8,
    /// Number of the processor type in the ELF or PE format.
    machine: u16,
}

impl Platform {
    fn read(path: &Path) -> Result<Self, Error> {
        let mut file = File::open(path)?;
        let mut start = [0; 64];
        let is_cut = |error: std::io::Error| -> Error {
            if error.kind() == ErrorKind::UnexpectedEof {
                "The file is not complete.".into()
            } else {
                error.into()
            }
        };
        file.read_exact(&mut start).map_err(is_cut)?;
        match start {
            // ELF with the lowest byte first.
            [0x7F, b'E', b'L', b'F', class, 1, ..] => Ok(Self {
                system: "Linux",
                bits: if class == 2 { 64 } else { 32 },
                machine: u16::from_le_bytes([start[18], start[19]]),
            }),
            [b'M', b'Z', ..] => {
                let [.., a, b, c, d] = start;
                file.seek(SeekFrom::Start(u32::from_le_bytes([a, b, c, d]).into()))?;
                let mut header = [0; 26];
                file.read_exact(&mut header).map_err(is_cut)?;
                if header[..4] != *b"PE\0\0" {
                    return Err("This is not a Windows program.".into());
                }
                Ok(Self {
                    system: "Windows",
                    bits: if header[24..] == [0x0B, 0x02] { 64 } else { 32 },
                    machine: u16::from_le_bytes([header[4], header[5]]),
                })
            }
            [0x1F, 0x8B, ..] | [b'P', b'K', ..] => Err(
                "This is an archive. Extract it, and select the program file in it: desvio75 or desvio75.exe."
                    .into(),
            ),
            _ => Err("This is not a program file.".into()),
        }
    }

    fn name(&self) -> String {
        let machine = match (self.system, self.machine) {
            ("Linux", 0x3E) | ("Windows", 0x8664) => "x86-64".to_owned(),
            ("Linux", 0x03) | ("Windows", 0x14C) => "x86".to_owned(),
            ("Linux", 0xB7) | ("Windows", 0xAA64) => "ARM64".to_owned(),
            (_, other) => format!("processor type {other:#x}"),
        };
        format!("{} {machine} ({} bits)", self.system, self.bits)
    }
}

impl Program {
    /// Call this before all updates, because the system knows the new name of a file that moved.
    pub fn current() -> Result<Self, Error> {
        Ok(Self {
            path: std::env::current_exe()?,
        })
    }

    /// Place for a new version. It is on the same drive, thus the replacement is one operation.
    pub fn candidate(&self) -> PathBuf {
        // Windows starts only files with the correct extension.
        self.sibling("new")
    }

    fn sibling(&self, mark: &str) -> PathBuf {
        let mut name = self.path.file_stem().unwrap_or_default().to_owned();
        name.push(format!("-{mark}"));
        let mut path = self.path.with_file_name(name);
        if let Some(extension) = self.path.extension() {
            path.set_extension(extension);
        }
        path
    }

    /// Finds out if this computer can use the new version with its settings. Gives its version.
    pub async fn check(&self, candidate: &Path, settings: &Path) -> Result<String, Error> {
        const LIMIT: Duration = Duration::from_secs(60);
        let (new, current) = (Platform::read(candidate)?, Platform::read(&self.path)?);
        if new != current {
            return Err(format!(
                "This file is for {}, but this computer needs {}.",
                new.name(),
                current.name()
            )
            .into());
        }
        fs::set_permissions(candidate, fs::metadata(&self.path)?.permissions())?;
        let mut command = tokio::process::Command::new(candidate);
        command
            .arg(CHECK_COMMAND)
            .arg("--settings")
            .arg(settings)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(LIMIT, command.output())
            .await
            .map_err(|_| "The new version does not answer.")?
            .map_err(|error| format!("The new version does not start: {error}"))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let version = text
            .lines()
            .find_map(|line| line.strip_prefix(CHECK_ANSWER));
        match version {
            Some(version) if output.status.success() => Ok(version.to_owned()),
            _ => {
                let errors = String::from_utf8_lossy(&output.stderr);
                let reason: Vec<&str> = errors.lines().take(3).collect();
                Err(format!(
                    "The new version does not operate on this computer. {}",
                    reason.join(" ")
                )
                .into())
            }
        }
    }

    /// Puts a different file in the place of the program. Gives the location of the old one.
    pub fn replace(&self, candidate: &Path) -> Result<PathBuf, Error> {
        let old = self.free_name(candidate);
        fs::rename(&self.path, &old)?;
        if let Err(error) = fs::rename(candidate, &self.path) {
            fs::rename(&old, &self.path)?;
            return Err(error.into());
        }
        Ok(old)
    }

    /// Windows cannot remove an old version that still waits for the end of this one. After an update
    /// that failed, `candidate` is the old version, thus it must stay.
    fn free_name(&self, candidate: &Path) -> PathBuf {
        let names = (0u32..).map(|n| match n {
            0 => self.sibling("old"),
            n => self.sibling(&format!("old-{n}")),
        });
        names
            .into_iter()
            .filter(|path| path != candidate)
            .find(|path| match fs::remove_file(path) {
                Ok(()) => true,
                Err(error) => error.kind() == ErrorKind::NotFound,
            })
            .unwrap_or_else(|| self.sibling("old"))
    }

    /// Location of the old version if this one started after an update.
    pub fn previous() -> Option<PathBuf> {
        std::env::var_os(PREVIOUS).map(PathBuf::from)
    }

    /// Starts the file of the program with the same arguments. On Linux, the new program has the
    /// same process number. On Windows, this program waits, because the terminal and the system
    /// know only this one.
    pub fn start(&self, previous: Option<&Path>) -> Result<ExitCode, Error> {
        let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
        let mut command = Command::new(&self.path);
        command.args(arguments);
        match previous {
            Some(path) => command.env(PREVIOUS, path),
            None => command.env_remove(PREVIOUS),
        };
        #[cfg(unix)]
        return Err(std::os::unix::process::CommandExt::exec(&mut command).into());
        #[cfg(not(unix))]
        {
            let status = command.status()?;
            Ok(status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .map_or(ExitCode::FAILURE, ExitCode::from))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("mpx-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn program_type_is_found() {
        let path = directory("platform").join("file");
        let read = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            Platform::read(&path).map(|p| p.name())
        };
        let mut elf = [0; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[18] = 0xB7;
        assert_eq!(read(&elf).unwrap(), "Linux ARM64 (64 bits)");
        assert!(read(&elf[..40]).is_err());

        let mut pe = [0; 128];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        pe[88..90].copy_from_slice(&[0x0B, 0x02]);
        assert_eq!(read(&pe).unwrap(), "Windows x86-64 (64 bits)");

        let archive = read(&[0x1F, 0x8B].repeat(32)).unwrap_err();
        assert!(archive.to_string().contains("Extract"));
        assert!(read(&[b'#'; 100]).is_err());
        let own = Program::current().unwrap();
        assert_eq!(Platform::read(&own.path).unwrap().bits, 64);
    }

    #[test]
    fn old_version_can_come_back() {
        let directory = directory("replace");
        let program = Program {
            path: directory.join("desvio75.exe"),
        };
        let read = || fs::read_to_string(&program.path).unwrap();
        fs::write(&program.path, "1").unwrap();
        for version in ["2", "3"] {
            fs::write(program.candidate(), version).unwrap();
            let old = program.replace(&program.candidate()).unwrap();
            assert_eq!(read(), version);
            assert_eq!(old, directory.join("desvio75-old.exe"));
        }
        let old = directory.join("desvio75-old.exe");
        assert_eq!(fs::read_to_string(&old).unwrap(), "2");
        // The new version does not start, thus the old one comes back.
        let failed = program.replace(&old).unwrap();
        assert_eq!(read(), "2");
        assert_eq!(fs::read_to_string(failed).unwrap(), "3");
        assert!(!old.exists());
        // Without a new file, the program stays.
        assert!(program.replace(&directory.join("missing")).is_err());
        assert_eq!(read(), "2");
    }
}
