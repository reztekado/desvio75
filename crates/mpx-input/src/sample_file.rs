//! Files with receiver samples of 2.4 MS/s.

use crate::Error;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

/// File with 8-bit I/Q samples. The samples are signed if the name ends with `.cs8`.
#[derive(Debug)]
pub struct SampleFile {
    file: File,
    is_signed: bool,
}

impl SampleFile {
    const BLOCK: usize = 65_536;

    pub fn open(path: &Path) -> Result<Self, Error> {
        Ok(Self {
            file: File::open(path).map_err(|error| format!("{}: {error}", path.display()))?,
            is_signed: path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("cs8")),
        })
    }

    /// The next block of unsigned samples. `None` at the end of the file.
    pub fn read(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let mut block = vec![0; Self::BLOCK];
        let mut count = 0;
        while count < block.len() {
            match self.file.read(&mut block[count..]) {
                Ok(0) => break,
                Ok(n) => count += n,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        // A sample has two values.
        block.truncate(count / 2 * 2);
        if self.is_signed {
            block.iter_mut().for_each(|byte| *byte ^= 0x80);
        }
        Ok((!block.is_empty()).then_some(block))
    }
}
