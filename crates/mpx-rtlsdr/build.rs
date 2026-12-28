//! Compiles the RTL-SDR driver as a static library.

use std::env;

fn main() {
    println!("cargo::rerun-if-changed=vendor");
    // The crate libusb1-sys gives the directory of its header file.
    let libusb = env::var("DEP_USB_1.0_INCLUDE").expect("libusb1-sys gives no header file");
    let names = [
        "librtlsdr",
        "tuner_e4k",
        "tuner_fc0012",
        "tuner_fc0013",
        "tuner_fc2580",
        "tuner_r82xx",
    ];
    cc::Build::new()
        .files(names.map(|name| format!("vendor/src/{name}.c")))
        .include("vendor/include")
        .include(libusb)
        .define("rtlsdr_STATIC", None)
        // Linux loads a television driver for the dongle, which must be stopped first.
        .define("DETACH_KERNEL_DRIVER", "1")
        .warnings(false)
        .compile("rtlsdr");
}
