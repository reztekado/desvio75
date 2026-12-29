//! Opens the sound libraries at the first use of the sound, and not at the program start.
//!
//! The libraries cannot be a part of the program, because they load modules of the installed sound
//! system. If the linker connects them, the program does not start on a computer without them. Thus
//! `build.rs` makes a function for each of their functions. It jumps to an address in a table, and
//! this module writes the addresses of the real functions into the table.

use std::ffi::{CStr, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, Ordering};

std::arch::global_asm!(
    include_str!(concat!(env!("OUT_DIR"), "/functions.s")),
    options(att_syntax, raw)
);

/// Functions of ALSA and of PipeWire, in the sequence of the table.
static NAMES: [&[&CStr]; 2] = include!(concat!(env!("OUT_DIR"), "/names.rs"));

unsafe extern "C" {
    /// The first address of the table.
    static mpx_sound_addresses: AtomicPtr<c_void>;
}

/// Opens the libraries one time. PipeWire is optional, because ALSA can replace it.
pub fn open_libraries() -> Result<(), String> {
    static RESULT: OnceLock<Result<(), String>> = OnceLock::new();
    RESULT
        .get_or_init(|| {
            let [alsa, pipewire] = NAMES;
            if !open(c"libasound.so.2", alsa, 0) {
                return Err(
                    "The sound library libasound.so.2 (package alsa-lib) is missing.".into(),
                );
            }
            open(c"libpipewire-0.3.so.0", pipewire, alsa.len());
            Ok(())
        })
        .clone()
}

/// Writes the addresses of the functions into the table, from the position `start`.
fn open(library: &CStr, names: &[&CStr], start: usize) -> bool {
    // SAFETY: the library is the system library with this name, and it stays open.
    let handle = unsafe { libc::dlopen(library.as_ptr(), libc::RTLD_NOW) };
    if handle.is_null() {
        return false;
    }
    for (n, name) in names.iter().enumerate() {
        // SAFETY: the library is open. The table has one address for each name.
        unsafe {
            let address = libc::dlsym(handle, name.as_ptr());
            // An old library does not have all functions.
            if !address.is_null() {
                let table = &raw const mpx_sound_addresses;
                (*table.add(start + n)).store(address, Ordering::Release);
            }
        }
    }
    true
}
