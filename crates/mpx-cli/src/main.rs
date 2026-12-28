//! Command line tool of the MPX analyzer.

mod terminal;

use clap::{Args, Parser, Subcommand, ValueEnum};
use mpx_dsp::frontend::{CHANNEL_RATE, INPUT_RATE};
use mpx_dsp::{FrontEndConfig, Kernels, SimdLevel};
use mpx_input::Error;
use mpx_meter::{Analyzer, AnalyzerConfig, ScaConfig};
use mpx_server::{DEFAULT_PORT, Server, Storage};
use mpx_sim::calibrator::{Reading, Receiver};
use mpx_sim::{FULL_DEVIATION, FmConfig, FmGenerator, Noise, PRESETS, Preset};
use std::fs::File;
use std::io::{BufWriter, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use terminal::{Keys, stop_signal};

/// FM broadcast MPX analyzer
///
/// Without a command, the program starts and shows the address of its web page. All settings are on
/// this page.
#[derive(Parser)]
#[command(name = "mpx", version = version(), args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(flatten)]
    server: ServerArguments,
    /// Instruction set: portable, sse4.2, avx, avx2 or avx512 [default: the fastest]
    #[arg(long, global = true)]
    simd: Option<SimdLevel>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Args)]
struct ServerArguments {
    /// Port of the web page on this computer
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
    /// File with all settings [default: mpx-settings.json in the directory of the program]
    #[arg(long)]
    settings: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Show the instruction sets of this CPU and the speed of each one
    Cpu,
    /// Send all calibrator signals through the receiver path and compare the results
    Selftest {
        /// Width of the channel filter in kHz
        #[arg(long, default_value_t = FrontEndConfig::default().bandwidth / 1e3)]
        bandwidth: f64,
        /// Do not simulate the 8-bit converter
        #[arg(long)]
        ideal: bool,
        /// Add noise with this carrier-to-noise ratio in 250 kHz, in dB
        #[arg(long)]
        cnr: Option<f64>,
    },
    /// Write a calibrator signal to a file of receiver samples (2.4 MS/s)
    Simulate {
        /// Name of the signal (`mpx selftest` shows all names)
        preset: String,
        output: PathBuf,
        #[arg(long, default_value_t = 10.0)]
        seconds: f64,
        #[arg(long, value_enum, default_value = "cu8")]
        format: Format,
        /// Carrier frequency relative to the center, in kHz
        #[arg(long, default_value_t = 300.0, allow_negative_numbers = true)]
        offset: f64,
        /// Carrier level in dBFS
        #[arg(long, default_value_t = -3.0, allow_negative_numbers = true)]
        level: f64,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    /// Unsigned 8-bit samples (RTL-SDR)
    Cu8,
    /// Signed 8-bit samples (HackRF)
    Cs8,
}

/// Version number, and the commit if the program was made by GitHub Actions.
fn version() -> String {
    let number = env!("CARGO_PKG_VERSION");
    match option_env!("MPX_COMMIT") {
        Some(commit) => format!("{number} ({commit})"),
        None => number.to_owned(),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let is_server = cli.command.is_none();
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("Error: {error}");
            // A console window that was opened for this program closes at the end.
            if cfg!(windows) && is_server && std::io::stdin().is_terminal() {
                eprintln!("Press Enter to close the program.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            ExitCode::FAILURE
        }
    }
}

/// Returns false if a test found an incorrect result.
fn run(cli: Cli) -> Result<bool, Error> {
    let Some(command) = cli.command else {
        serve(cli.server, select_kernels(cli.simd)?)?;
        return Ok(true);
    };
    match command {
        Command::Cpu => {
            show_cpu();
            Ok(true)
        }
        Command::Selftest {
            bandwidth,
            ideal,
            cnr,
        } => {
            let mut receiver = if ideal {
                Receiver::ideal()
            } else {
                Receiver::rtl_sdr()
            };
            receiver.front_end.bandwidth = bandwidth * 1e3;
            receiver.front_end.check()?;
            receiver.noise = cnr.map(|cnr| Noise {
                cnr,
                bandwidth: 250e3,
                seed: 1,
            });
            Ok(selftest(&receiver, select_kernels(cli.simd)?))
        }
        Command::Simulate {
            preset,
            output,
            seconds,
            format,
            offset,
            level,
        } => {
            let preset = Preset::find(&preset).ok_or_else(|| {
                let names: Vec<_> = PRESETS.iter().map(|p| p.name).collect();
                format!(
                    "unknown signal '{preset}' (use one of: {})",
                    names.join(", ")
                )
            })?;
            let config = FmConfig {
                sample_rate: INPUT_RATE,
                carrier_offset: offset * 1e3,
                level_dbfs: level,
                noise: None,
                echo: None,
                am: None,
                mpx: preset.config(),
            };
            write_samples(&config, seconds, format, File::create(output)?)?;
            Ok(true)
        }
    }
}

/// Operates the measurements and the web page until the user stops the program.
fn serve(arguments: ServerArguments, kernels: Kernels) -> Result<(), Error> {
    let path = match arguments.settings {
        Some(path) => path,
        None => Storage::default_path()?,
    };
    let storage = Storage::open(path)?;
    let server = Server::bind(arguments.port)?;
    println!("Settings file: {}", storage.path().display());
    println!("Open this address in your browser: {}", server.url());
    let mut keys = Keys::open();
    println!(
        "Press {} to stop the program.",
        if keys.is_some() { "Q" } else { "Ctrl+C" }
    );
    server.run(kernels, storage, stop_signal(keys.as_mut()))?;
    println!("The program stopped.");
    Ok(())
}

fn select_kernels(level: Option<SimdLevel>) -> Result<Kernels, String> {
    match level {
        Some(level) => Kernels::for_level(level)
            .ok_or_else(|| format!("this CPU cannot run the instruction set {level}")),
        None => Ok(Kernels::tuned().0),
    }
}

fn show_cpu() {
    let (tuned, timings) = Kernels::tuned();
    let levels: Vec<SimdLevel> = SimdLevel::available().collect();

    println!("Speed of each kernel in million input samples per second (* = selected)\n");
    print!("{:<16}", "");
    levels.iter().for_each(|level| print!("{level:>11}"));
    println!();
    for (kernel, selected) in tuned.levels() {
        print!("{kernel:<16}");
        for timing in timings.iter().filter(|timing| timing.kernel == kernel) {
            let mark = if timing.level == selected { '*' } else { ' ' };
            print!("{:>10.0}{mark}", timing.rate / 1e6);
        }
        println!();
    }

    println!("\nAll measurements with a receiver signal of 2.4 MS/s, on one CPU core\n");
    let fixed = levels
        .iter()
        .filter_map(|&level| Some((level.name(), Kernels::for_level(level)?)));
    for (name, kernels) in fixed.chain([("selected", tuned)]) {
        let load = analyzer_load(kernels);
        println!("{name:<16}{:>9.2}% load", load * 100.0);
    }
}

/// Processing time divided by the signal time.
fn analyzer_load(kernels: Kernels) -> f64 {
    const BLOCK: usize = 32_768;
    const BLOCKS: usize = 40;
    let mut generator = FmGenerator::new(&FmConfig {
        sample_rate: INPUT_RATE,
        carrier_offset: FrontEndConfig::default().carrier_offset,
        level_dbfs: -3.0,
        noise: None,
        echo: None,
        am: None,
        mpx: Preset::find("station")
            .map(Preset::config)
            .unwrap_or_default(),
    });
    let mut bytes = vec![0; BLOCK * BLOCKS];
    generator.fill_u8(&mut bytes);
    let config = AnalyzerConfig {
        rds2: true,
        sca: vec![ScaConfig::default(); 2],
        ..Default::default()
    };
    let mut analyzer = Analyzer::new(kernels, &config);
    let mut blocks = 0;
    let start = Instant::now();
    for block in bytes.chunks(BLOCK) {
        analyzer.process_u8(block);
        blocks += 1;
    }
    let signal_time = f64::from(blocks) * (BLOCK / 2) as f64 / INPUT_RATE;
    start.elapsed().as_secs_f64() / signal_time
}

fn selftest(receiver: &Receiver, kernels: Kernels) -> bool {
    /// Permitted error in percent of 75 kHz.
    const TOLERANCE: f64 = 0.5;
    println!(
        "Channel filter {} kHz, demodulator {} kS/s\n",
        receiver.front_end.bandwidth / 1e3,
        CHANNEL_RATE / 1e3
    );
    println!(
        "{:<12} {:>9} {:>9} {:>9} {:>10} {:>8}  Signal",
        "Name", "+ peak %", "- peak %", "correct", "power dBr", "result"
    );
    let mut passed = true;
    for preset in PRESETS {
        let mpx = receiver.receive(&preset.config(), kernels, 0.5);
        let reading = Reading::new(&mpx, kernels);
        let percent = |deviation: f64| deviation / FULL_DEVIATION * 100.0;
        let (correct, result) = match preset.total {
            Some(total) => {
                let good = (percent(reading.peak()) - total).abs() <= TOLERANCE;
                passed &= good;
                (format!("{total:.2}"), if good { "PASS" } else { "FAIL" })
            }
            None => ("-".to_owned(), "-"),
        };
        println!(
            "{:<12} {:>9.2} {:>9.2} {correct:>9} {:>10.2} {result:>8}  {}",
            preset.name,
            percent(reading.positive_peak),
            percent(reading.negative_peak),
            reading.power_dbr,
            preset.description
        );
    }
    println!(
        "\n{}: permitted error {TOLERANCE}% of 75 kHz",
        if passed { "PASS" } else { "FAIL" }
    );
    passed
}

fn write_samples(
    config: &FmConfig,
    seconds: f64,
    format: Format,
    file: File,
) -> std::io::Result<()> {
    const BLOCK: usize = 65_536;
    let mut generator = FmGenerator::new(config);
    let mut writer = BufWriter::new(file);
    let mut remaining = 2 * (seconds * config.sample_rate).round() as usize;
    let mut bytes = vec![0; BLOCK];
    while remaining > 0 {
        let block = &mut bytes[..remaining.min(BLOCK)];
        match format {
            Format::Cu8 => generator.fill_u8(block),
            Format::Cs8 => generator.fill_i8(block),
        }
        writer.write_all(block)?;
        remaining -= block.len();
    }
    writer.flush()
}
