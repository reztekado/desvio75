//! Command line tool of Desvio75.

mod terminal;

use clap::{Args, Parser, Subcommand, ValueEnum};
use mpx_dsp::frontend::{CHANNEL_RATE, INPUT_RATE};
use mpx_dsp::{FrontEndConfig, Kernels, SimdLevel};
use mpx_input::Error;
use mpx_meter::{Analyzer, AnalyzerConfig, ScaConfig};
use mpx_server::{
    CHECK_ANSWER, CHECK_COMMAND, DEFAULT_PORT, Exit, Program, Server, Storage, version,
};
use mpx_sim::calibrator::{Reading, Receiver};
use mpx_sim::{FULL_DEVIATION, FmConfig, FmGenerator, Noise, PRESETS, Preset};
use std::fs::File;
use std::io::{BufWriter, IsTerminal, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use terminal::{Keys, stop_signal};

/// Desvio75, the FM modulation monitor
///
/// Without a command, the program starts and shows the address of its web page. All settings are on
/// this page.
#[derive(Parser)]
#[command(name = "desvio75", version = version(), args_conflicts_with_subcommands = true)]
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
    /// File with all settings [default: desvio75-settings.json in the directory of the program]
    #[arg(long)]
    settings: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Set the password and switch on the access from other computers
    Remote {
        /// Switch off the access
        #[arg(long)]
        off: bool,
        /// Set the second password, for persons who can only look
        #[arg(long, conflicts_with_all = ["off", "no_view_password", "port"])]
        view_password: bool,
        /// Remove the second password
        #[arg(long, conflicts_with_all = ["off", "port"])]
        no_view_password: bool,
        /// Port for other computers
        #[arg(long)]
        port: Option<u16>,
        /// File with all settings [default: desvio75-settings.json in the directory of the program]
        #[arg(long)]
        settings: Option<PathBuf>,
    },
    /// An older version uses this command before it starts this one
    #[command(name = CHECK_COMMAND, hide = true)]
    CheckUpdate {
        #[arg(long)]
        settings: PathBuf,
    },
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
        /// Name of the signal (`desvio75 selftest` shows all names)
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    let is_server = cli.command.is_none();
    match run(cli) {
        Ok(code) => code,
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

/// Result of a test.
fn exit_code(passed: bool) -> ExitCode {
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run(cli: Cli) -> Result<ExitCode, Error> {
    let Some(command) = cli.command else {
        return serve(cli.server, select_kernels(cli.simd)?);
    };
    match command {
        Command::Remote {
            off,
            view_password,
            no_view_password,
            port,
            settings,
        } => {
            let path = settings_path(settings)?;
            if view_password || no_view_password {
                set_view_password(view_password, path)?;
            } else {
                set_remote_access(!off, port, path)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::CheckUpdate { settings } => {
            println!("{CHECK_ANSWER}{}", version());
            Storage::check(&settings)?;
            let passed = selftest(&Receiver::rtl_sdr(), select_kernels(cli.simd)?);
            if !passed {
                return Err("The measurements of this version are not correct.".into());
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Cpu => {
            show_cpu();
            Ok(ExitCode::SUCCESS)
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
            Ok(exit_code(selftest(&receiver, select_kernels(cli.simd)?)))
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
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Operates the measurements and the web page until the user stops the program.
fn settings_path(selected: Option<PathBuf>) -> Result<PathBuf, Error> {
    selected.map_or_else(Storage::default_path, Ok)
}

fn serve(arguments: ServerArguments, kernels: Kernels) -> Result<ExitCode, Error> {
    let program = Program::current()?;
    let open = || -> Result<_, Error> {
        let storage = Storage::open(settings_path(arguments.settings)?)?;
        let server = Server::bind(arguments.port, &storage.contents.remote)?;
        Ok((storage, server))
    };
    let (storage, server) = match (open(), Program::previous()) {
        (Ok(ready), _) => ready,
        (Err(error), Some(previous)) => {
            eprintln!("The new version does not start: {error}\nThe old version starts again.");
            program.replace(&previous)?;
            return program.start(None);
        }
        (Err(error), None) => return Err(error),
    };
    println!("Desvio75 {}", version());
    println!("Settings file: {}", storage.path().display());
    println!("Open this address in your browser: {}", server.url());
    if let Some((port, fingerprint)) = server.remote() {
        println!("From other computers: https://<address of this computer>:{port}/");
        println!("SHA-256 of the certificate: {fingerprint}");
    }
    let mut keys = Keys::open();
    println!(
        "Press {} to stop the program.",
        if keys.is_some() { "Q" } else { "Ctrl+C" }
    );
    let exit = server.run(kernels, storage, stop_signal(keys.as_mut()))?;
    // The terminal must have its normal mode for the next program.
    drop(keys);
    match exit {
        Exit::Stop => {
            println!("The program stopped.");
            Ok(ExitCode::SUCCESS)
        }
        Exit::Restart { previous } => {
            println!("The program starts again.");
            match (program.start(previous.as_deref()), previous) {
                (Err(error), Some(previous)) => {
                    eprintln!("The new version does not start: {error}");
                    program.replace(&previous)?;
                    program.start(None)
                }
                (result, _) => result,
            }
        }
    }
}

/// Opens the settings file for a change. The program must not operate at the same time, because it
/// would write its own settings into the file.
fn open_storage(path: PathBuf) -> Result<Storage, Error> {
    if TcpStream::connect((Ipv4Addr::LOCALHOST, DEFAULT_PORT)).is_ok() {
        return Err("the program operates now. Stop it, and use this command again".into());
    }
    Storage::open(path)
}

/// Sets or removes the password for persons who can only look.
fn set_view_password(is_on: bool, path: PathBuf) -> Result<(), Error> {
    let mut storage = open_storage(path)?;
    let remote = &mut storage.contents.remote;
    if is_on && !remote.settings.enabled {
        return Err("the remote access is off. Switch it on first: desvio75 remote".into());
    }
    let password = is_on.then(read_password).transpose()?;
    remote.set_view_password(password.as_deref())?;
    storage.save()?;
    storage.close()?;
    if is_on {
        println!("Persons with this password can look, but not change something.");
    } else {
        println!("There is no password for persons who can only look.");
    }
    Ok(())
}

fn set_remote_access(enabled: bool, port: Option<u16>, path: PathBuf) -> Result<(), Error> {
    let mut storage = open_storage(path)?;
    let remote = &mut storage.contents.remote;
    if enabled {
        remote.set_password(&read_password()?)?;
    }
    let mut settings = remote.settings.clone();
    settings.enabled = enabled;
    settings.port = port.unwrap_or(settings.port);
    let port = settings.port;
    remote.change(settings)?;
    let has_view_password = remote.has_view_password();
    storage.save()?;
    storage.close()?;
    if enabled {
        println!("The remote access is on, with port {port}. Start the program: desvio75");
    } else {
        println!("The remote access is off.");
    }
    if has_view_password {
        println!(
            "The password for persons who can only look stays stored. To remove it: desvio75 remote \
             --no-view-password"
        );
    }
    Ok(())
}

fn read_password() -> Result<String, Error> {
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_owned());
    }
    let password = rpassword::prompt_password("New password: ")?;
    if rpassword::prompt_password("The same password again: ")? != password {
        return Err("the two passwords are different".into());
    }
    Ok(password)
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
