//! The command that opens the graphical display.

use clap::Args;
use mpx_dsp::Kernels;
use mpx_input::Error;
use mpx_server::{Server, ServerOptions, Settings, SourceKind, open_window};
use std::time::Duration;

#[derive(Args)]
pub struct Arguments {
    /// Frequency of the station in MHz [default: the last one]
    frequency: Option<f64>,
    /// Use the simulated station
    #[arg(long)]
    simulator: bool,
    /// Do not open a window, and operate until Ctrl+C
    #[arg(long)]
    no_window: bool,
    /// Port on this computer [default: a free port]
    #[arg(long, default_value_t = 0)]
    port: u16,
}

pub fn run(arguments: &Arguments, kernels: Kernels) -> Result<(), Error> {
    /// Time to load the page again before the program stops.
    const CLOSE_DELAY: Duration = Duration::from_secs(5);
    let mut settings = Settings::load();
    if let Some(frequency) = arguments.frequency {
        settings.frequency_mhz = frequency;
    }
    if arguments.simulator {
        settings.source = SourceKind::Simulator;
    }
    settings.check()?;

    let server = Server::bind(ServerOptions {
        port: arguments.port,
        stop_without_display: (!arguments.no_window).then_some(CLOSE_DELAY),
    })?;
    let url = server.url();
    println!("Display: {url}");
    if !arguments.no_window && open_window(&url).is_err() {
        println!("No browser was found. Open this address in Google Chrome.");
    }
    server.run(kernels, settings)
}
