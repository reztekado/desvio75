//! File with the networks for the measurement of speech. It is not a part of the program file.

use mpx_input::Error;
use mpx_meter::SpeechNetworks;
use std::fs;
use std::path::PathBuf;

const FILE: &str = "speech.safetensors";

/// Reads the file from the directory `speech` beside the program.
pub fn read_networks() -> Result<SpeechNetworks, Error> {
    let file = directories()
        .into_iter()
        .find_map(|directory| fs::read(directory.join(FILE)).ok())
        .ok_or_else(|| {
            format!(
                "The speech meter needs the file {FILE}. Copy the folder \"speech\" from the zip file to the \
                 folder of the program."
            )
        })?;
    SpeechNetworks::read(&file).ok_or_else(|| {
        format!(
            "The file {FILE} of the speech meter is not correct. Copy it again from the zip file."
        )
        .into()
    })
}

fn directories() -> Vec<PathBuf> {
    let program = std::env::current_exe().unwrap_or_default();
    let mut directories = vec![program.with_file_name("speech")];
    // During the development, the program is not in its final directory.
    if cfg!(debug_assertions) {
        directories.push(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/speech").into());
    }
    directories
}
