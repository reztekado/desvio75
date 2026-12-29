//! On Linux, makes a small function for each function of the sound libraries. See `linux.rs`.

use std::env;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Name of the package, name of the library file, and start of the function names.
const LIBRARIES: [(&str, &str, &str); 2] = [
    ("alsa", "libasound.so", "snd_"),
    ("libpipewire-0.3", "libpipewire-0.3.so", "pw_"),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "linux" {
        return;
    }
    let architecture = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    assert_eq!(
        architecture, "x86_64",
        "This processor type is not supported."
    );

    let mut code = String::from(".text\n");
    let mut names = String::from("[");
    let mut count = 0;
    for (package, file, start) in LIBRARIES {
        names += "&[";
        for name in functions(package, file, start) {
            // The jump changes no register, thus the real function gets all parameters.
            writeln!(
                code,
                ".globl {name}\n.hidden {name}\n.type {name}, @function\n\
                 {name}: jmp *mpx_sound_addresses+{}(%rip)\n.size {name}, . - {name}",
                8 * count
            )
            .unwrap();
            write!(names, "c\"{name}\",").unwrap();
            count += 1;
        }
        names += "],";
    }
    names += "]";
    // Until the library is open, each function gives zero or a null pointer.
    write!(
        code,
        "mpx_sound_missing: xorl %eax, %eax\nret\n\
         .data\n.balign 8\n.globl mpx_sound_addresses\n.hidden mpx_sound_addresses\n\
         mpx_sound_addresses:\n{}.text\n",
        ".quad mpx_sound_missing\n".repeat(count)
    )
    .unwrap();
    let directory = env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&directory).join("functions.s"), code).unwrap();
    fs::write(Path::new(&directory).join("names.rs"), names).unwrap();
}

/// Names of the functions in the library of the build computer.
fn functions(package: &str, file: &str, start: &str) -> Vec<String> {
    let directory = pkg_config::get_variable(package, "libdir")
        .unwrap_or_else(|error| panic!("The development package of {package} is missing: {error}"));
    let path = Path::new(&directory).join(file);
    println!("cargo:rerun-if-changed={}", path.display());
    let output = Command::new("nm")
        .args(["--dynamic", "--defined-only", "--format=posix"])
        .arg(&path)
        .output()
        .expect("The program nm (package binutils) is missing");
    let mut names: Vec<String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(' ')?;
            let name = name.split('@').next()?;
            (rest.starts_with(['T', 'W']) && name.starts_with(start)).then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names.dedup();
    assert!(!names.is_empty(), "{} has no functions", path.display());
    names
}
