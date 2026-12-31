//! Graphical display of Desvio75.
//!
//! A thread receives and measures the signal ([`engine`]). A small web server on this computer
//! sends the results to the display, which operates in a browser.

mod audio;
mod cpu;
mod display;
mod engine;
mod flac;
mod guide;
mod history;
mod inspection;
mod log;
mod monitoring;
mod pdf;
mod phosphor;
mod receiver;
mod recorder;
mod remote;
mod settings;
mod source;
mod speaker;
mod speech;
mod storage;
mod uecp;
mod update;
mod web;

pub use remote::Remote;
pub use settings::{Settings, SourceKind};
pub use storage::Storage;
pub use update::{CHECK_ANSWER, CHECK_COMMAND, Program};
pub use web::{DEFAULT_PORT, Exit, Server};

/// Version number, and the commit if the program was made by GitHub Actions.
pub fn version() -> String {
    let number = env!("CARGO_PKG_VERSION");
    match option_env!("MPX_COMMIT") {
        Some(commit) => format!("{number} ({commit})"),
        None => number.to_owned(),
    }
}
