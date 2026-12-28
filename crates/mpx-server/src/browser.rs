//! Opens the display as a window without the controls of the browser.

use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Opens the address in an application window of Chrome or a related browser. If there is none,
/// opens it in the standard browser. Gives an error if this is also not possible.
pub fn open_window(url: &str) -> io::Result<()> {
    for browser in browsers() {
        let result = start(Command::new(browser).arg(format!("--app={url}")));
        if result.is_ok() {
            return Ok(());
        }
    }
    if cfg!(windows) {
        start(Command::new("explorer").arg(url))
    } else {
        start(Command::new("xdg-open").arg(url))
    }
}

/// Starts a program without its text output.
fn start(command: &mut Command) -> io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Browsers with application windows, the best one first.
#[cfg(windows)]
fn browsers() -> Vec<PathBuf> {
    let directories = ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    [
        r"Google\Chrome\Application\chrome.exe",
        r"Chromium\Application\chrome.exe",
        r"Microsoft\Edge\Application\msedge.exe",
    ]
    .into_iter()
    .flat_map(|name| {
        directories
            .iter()
            .map(move |directory| directory.join(name))
    })
    .filter(|path| path.exists())
    .collect()
}

/// Browsers with application windows, the best one first.
#[cfg(not(windows))]
fn browsers() -> Vec<PathBuf> {
    [
        "google-chrome-stable",
        "google-chrome",
        "chromium-browser",
        "chromium",
        "microsoft-edge-stable",
        "brave-browser",
    ]
    .map(PathBuf::from)
    .into()
}
