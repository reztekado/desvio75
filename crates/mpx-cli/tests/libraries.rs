//! The program must start on a computer that has only the operating system.

use object::read::elf::ElfFile64;
use object::read::pe::PeFile64;
use object::{Endianness, Object};
use std::collections::BTreeSet;

/// Libraries that must exist at the start of a Linux program.
fn linux_libraries(program: &[u8]) -> BTreeSet<String> {
    let file = ElfFile64::<Endianness>::parse(program).unwrap();
    let endian = file.endian();
    let sections = file.elf_section_table();
    let (entries, names) = sections.dynamic(endian, program).unwrap().unwrap();
    let names = sections.strings(endian, program, names).unwrap();
    entries
        .iter()
        .filter(|entry| entry.d_tag.get(endian) == object::elf::DT_NEEDED)
        .map(|entry| names.get(entry.d_val.get(endian) as u32).unwrap())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}

/// Libraries that must exist at the start of a Windows program.
fn windows_libraries(program: &[u8]) -> BTreeSet<String> {
    let file = PeFile64::parse(program).unwrap();
    let imports = file.imports().unwrap();
    imports
        .map(|import| String::from_utf8_lossy(import.unwrap().library()).to_lowercase())
        .collect()
}

/// True if each Linux computer with glibc, or each new Windows 10, has the library.
fn is_in_system(library: &str) -> bool {
    /// Starts of names that are in the Visual C++ package, or that only the C runtime uses.
    const RUNTIME: [&str; 5] = ["vcruntime", "msvcp", "msvcr", "ucrtbase", "api-ms-win-crt"];
    if cfg!(windows) {
        let directory = std::env::var("SystemRoot").unwrap();
        let file = std::path::Path::new(&directory)
            .join("System32")
            .join(library);
        let is_api = library.starts_with("api-ms-win-");
        !RUNTIME.iter().any(|name| library.starts_with(name)) && (is_api || file.exists())
    } else {
        [
            "ld-linux-x86-64.so.2",
            "libc.so.6",
            "libgcc_s.so.1",
            "libm.so.6",
        ]
        .contains(&library)
    }
}

#[test]
fn the_program_needs_only_the_operating_system() {
    let program = std::fs::read(env!("CARGO_BIN_EXE_desvio75")).unwrap();
    let libraries = if cfg!(windows) {
        windows_libraries(&program)
    } else {
        linux_libraries(&program)
    };
    println!("{libraries:?}");
    assert!(!libraries.is_empty());
    let others: Vec<_> = libraries
        .iter()
        .filter(|name| !is_in_system(name))
        .collect();
    assert!(others.is_empty(), "The program also needs {others:?}.");
}
