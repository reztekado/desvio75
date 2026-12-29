//! Access to the sound system: PipeWire or ALSA on Linux, and WASAPI on Windows.
//!
//! Use these functions, and not the functions of `cpal` with the same purpose: on Linux, the sound
//! libraries must be open before the first use.

#[cfg(target_os = "linux")]
mod linux;

/// The usual sound system of the computer.
pub fn default_host() -> Result<cpal::Host, String> {
    #[cfg(target_os = "linux")]
    linux::open_libraries()?;
    Ok(cpal::default_host())
}

/// ALSA, which also shows the devices that PipeWire does not use.
#[cfg(target_os = "linux")]
pub fn alsa_host() -> Result<cpal::Host, String> {
    linux::open_libraries()?;
    cpal::host_from_id(cpal::HostId::Alsa).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_sound_libraries_open() {
        use cpal::traits::HostTrait;
        // A computer without a sound card has an empty list, or an error.
        let _ = super::default_host().unwrap().output_devices();
    }
}
