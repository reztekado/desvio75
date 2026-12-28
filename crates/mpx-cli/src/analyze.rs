//! The commands that measure a file or a sound card input.

use crate::Format;
use crate::session::{Options, ReceiverOptions, Session};
use clap::Args;
use mpx_dsp::{FrontEndConfig, Kernels};
use mpx_input::Error;
use mpx_input::mpx_file::MpxFile;
use mpx_input::sound_card::{self, SoundCard};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

#[derive(Args)]
pub struct FileArguments {
    /// File with receiver samples or a WAV file with an MPX signal. Use - for receiver samples
    /// from the standard input
    input: String,
    /// Format of receiver samples. A file name with the end .wav is always an MPX signal
    #[arg(long, value_enum, default_value = "cu8")]
    format: Format,
    #[command(flatten)]
    mpx: MpxOptions,
    #[command(flatten)]
    receiver: ReceiverOptions,
    #[command(flatten)]
    options: Options,
}

#[derive(Args)]
pub struct SoundCardArguments {
    /// Show all inputs and stop
    #[arg(long)]
    list: bool,
    /// Identifier of the input [default: the default input of the system]
    #[arg(long)]
    device: Option<String>,
    /// Sample rate in Hz
    #[arg(long, default_value_t = 192_000)]
    rate: u32,
    #[command(flatten)]
    mpx: MpxOptions,
    #[command(flatten)]
    options: Options,
}

/// Settings of MPX signals that do not come from a receiver.
#[derive(Args)]
struct MpxOptions {
    /// Deviation in kHz that is equal to the full range of the MPX signal
    #[arg(long, default_value_t = 75.0)]
    full_scale: f64,
    /// Channel with the MPX signal, starting with 1
    #[arg(long, default_value_t = 1)]
    channel: usize,
}

impl MpxOptions {
    /// Full scale in Hz, and the channel starting with 0.
    fn values(&self) -> Result<(f64, usize), Error> {
        if self.full_scale <= 0.0 || self.channel == 0 {
            return Err("the full scale and the channel must be more than 0".into());
        }
        Ok((self.full_scale * 1e3, self.channel - 1))
    }
}

pub fn run_file(arguments: &FileArguments, kernels: Kernels) -> Result<(), Error> {
    let path = Path::new(&arguments.input);
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
    {
        return run_wav(path, arguments, kernels);
    }

    const BLOCK: usize = 65_536;
    let mut input: Box<dyn Read> = if arguments.input == "-" {
        Box::new(std::io::stdin().lock())
    } else {
        let file = File::open(path);
        Box::new(file.map_err(|error| format!("{}: {error}", arguments.input))?)
    };
    let front_end = arguments.receiver.front_end()?;
    let mut session = Session::new(kernels, &arguments.options, front_end, 0.0)?;
    let mut bytes = vec![0; BLOCK];
    loop {
        let count = read_block(&mut input, &mut bytes)?;
        let block = &mut bytes[..count];
        if let Format::Cs8 = arguments.format {
            block.iter_mut().for_each(|byte| *byte ^= 0x80);
        }
        session.add_receiver_samples(block);
        let is_end = count < BLOCK || session.is_complete();
        session.update(is_end, |_, _| {})?;
        if is_end {
            return Ok(());
        }
    }
}

fn run_wav(path: &Path, arguments: &FileArguments, kernels: Kernels) -> Result<(), Error> {
    let (full_scale, channel) = arguments.mpx.values()?;
    let mut file = MpxFile::open(path, full_scale, channel)?;
    show_bandwidth(file.bandwidth());
    let mut session = Session::new(kernels, &arguments.options, FrontEndConfig::default(), 0.0)?;
    loop {
        let block = file.read()?;
        let is_end = block.is_none() || session.is_complete();
        session.add_mpx_samples(&block.unwrap_or_default());
        session.update(is_end, |_, _| {})?;
        if is_end {
            return Ok(());
        }
    }
}

pub fn run_sound_card(arguments: &SoundCardArguments, kernels: Kernels) -> Result<(), Error> {
    if arguments.list {
        for (id, name) in sound_card::inputs()? {
            println!("{id}\n    {name}");
        }
        return Ok(());
    }
    let (full_scale, channel) = arguments.mpx.values()?;
    let device = arguments.device.as_deref();
    let mut card = SoundCard::open(device, arguments.rate, full_scale, channel)?;
    show_bandwidth(card.bandwidth());
    let mut session = Session::new(kernels, &arguments.options, FrontEndConfig::default(), 0.0)?;
    let mut reported = 0;
    loop {
        session.add_mpx_samples(&card.read()?);
        if card.lost_blocks() > reported {
            reported = card.lost_blocks();
            eprintln!("WARNING: the input signal had an interruption");
        }
        let is_end = session.is_complete();
        session.update(is_end, |_, _| {})?;
        if is_end {
            return Ok(());
        }
    }
}

fn show_bandwidth(bandwidth: f64) {
    eprintln!("MPX signal to {:.0} kHz", bandwidth / 1e3);
}

/// Fills the buffer. Gives a lower number of bytes only at the end of the input.
fn read_block(input: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut count = 0;
    while count < buffer.len() {
        match input.read(&mut buffer[count..]) {
            Ok(0) => break,
            Ok(n) => count += n,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(count)
}
