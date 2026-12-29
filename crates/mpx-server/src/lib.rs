//! Graphical display of the MPX analyzer.
//!
//! A thread receives and measures the signal ([`engine`]). A small web server on this computer
//! sends the results to the display, which operates in a browser.

mod display;
mod engine;
mod receiver;
mod settings;
mod source;
mod speaker;
mod storage;
mod web;

pub use settings::{Settings, SourceKind};
pub use storage::Storage;
pub use web::{DEFAULT_PORT, Server};
