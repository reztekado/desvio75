//! The command that starts the graphical display.

use clap::Args;
use mpx_dsp::Kernels;
use mpx_input::Error;
use mpx_server::{DEFAULT_PORT, Server, Settings, SourceKind};

#[derive(Args)]
pub struct Arguments {
    /// Frequency of the station in MHz [default: the last one]
    frequency: Option<f64>,
    /// Use the simulated station
    #[arg(long)]
    simulator: bool,
    /// Port on this computer
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
}

pub fn run(arguments: &Arguments, kernels: Kernels) -> Result<(), Error> {
    let mut settings = Settings::load();
    if let Some(frequency) = arguments.frequency {
        settings.frequency_mhz = frequency;
    }
    if arguments.simulator {
        settings.source = SourceKind::Simulator;
    }
    settings.check()?;

    let server = Server::bind(arguments.port)?;
    println!("Open this address in Google Chrome: {}", server.url());
    println!("Press Ctrl+C to stop the program.");
    server.run(kernels, settings, mpx_server::stop_signal())
}
