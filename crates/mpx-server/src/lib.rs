//! Graphical display of the MPX analyzer.
//!
//! A thread receives and measures the signal ([`engine`]). A small web server on this computer
//! sends the results to the display, which operates in a browser window.

mod browser;
mod display;
mod engine;
mod settings;
mod source;
mod web;

pub use browser::open_window;
pub use settings::{Settings, SourceKind};
pub use web::{Server, ServerOptions};
