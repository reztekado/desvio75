//! Encoder for FLAC frames with 48 kHz, two channels and 16 bits. It uses libFLAC.

use libflac_sys as ffi;
use mpx_input::Error;
use std::ffi::c_void;

/// Makes frames that a browser can decode one by one.
pub struct FlacEncoder {
    encoder: *mut ffi::FLAC__StreamEncoder,
    /// Data from the callback. Only this value and its encoder use the pointer.
    output: *mut Vec<u8>,
    header: Vec<u8>,
}

// SAFETY: libFLAC uses no data of a specific thread, and each value has its own pointers.
unsafe impl Send for FlacEncoder {}

impl FlacEncoder {
    /// `frame` is the number of samples in one frame for each channel.
    pub fn new(sample_rate: u32, frame: usize) -> Result<Self, Error> {
        /// The smallest data. The calculation needs little time for one signal.
        const COMPRESSION: u32 = 8;
        // SAFETY: the function has no conditions.
        let encoder = unsafe { ffi::FLAC__stream_encoder_new() };
        if encoder.is_null() {
            return Err("FLAC encoder: there is not sufficient memory".into());
        }
        let mut new = Self {
            encoder,
            output: Box::into_raw(Box::default()),
            header: Vec::new(),
        };
        // SAFETY: the encoder is valid and was not started. The output stays valid until the end of
        // the encoder.
        let status = unsafe {
            ffi::FLAC__stream_encoder_set_compression_level(encoder, COMPRESSION);
            ffi::FLAC__stream_encoder_set_channels(encoder, 2);
            ffi::FLAC__stream_encoder_set_bits_per_sample(encoder, 16);
            ffi::FLAC__stream_encoder_set_sample_rate(encoder, sample_rate);
            ffi::FLAC__stream_encoder_set_blocksize(encoder, frame as u32);
            ffi::FLAC__stream_encoder_init_stream(
                encoder,
                Some(write),
                None,
                None,
                None,
                new.output.cast(),
            )
        };
        if status != ffi::FLAC__STREAM_ENCODER_INIT_STATUS_OK {
            return Err(format!("FLAC encoder: error {status}").into());
        }
        new.header = new.take_output();
        Ok(new)
    }

    /// Adds the samples of one frame. libFLAC gives a frame only after the first sample of the
    /// next one, thus the result is the frame of the last call. It is empty after the first call.
    pub fn encode(&mut self, samples: &[[i32; 2]]) -> Result<Vec<u8>, Error> {
        // SAFETY: the encoder operates, and the buffer has two values for each sample.
        let is_complete = unsafe {
            ffi::FLAC__stream_encoder_process_interleaved(
                self.encoder,
                samples.as_ptr().cast(),
                samples.len() as u32,
            )
        };
        if is_complete == 0 {
            return Err("FLAC encoder: the calculation failed".into());
        }
        Ok(self.take_output())
    }

    /// Start of a file. The browser has its own copy.
    pub fn header(&self) -> &[u8] {
        &self.header
    }

    /// Ends the signal, and gives the last frame.
    pub fn finish(self) -> Result<Vec<u8>, Error> {
        // SAFETY: the encoder operates.
        if unsafe { ffi::FLAC__stream_encoder_finish(self.encoder) } == 0 {
            return Err("FLAC encoder: the end of the file failed".into());
        }
        Ok(self.take_output())
    }

    fn take_output(&self) -> Vec<u8> {
        // SAFETY: the encoder writes only during a call, and there is no call now.
        unsafe { std::mem::take(&mut *self.output) }
    }
}

impl Drop for FlacEncoder {
    fn drop(&mut self) {
        // SAFETY: the pointers are valid. The encoder can write its last frame, thus the output must
        // stay until the encoder is deleted.
        unsafe {
            ffi::FLAC__stream_encoder_delete(self.encoder);
            drop(Box::from_raw(self.output));
        }
    }
}

/// libFLAC calls this function with new data.
unsafe extern "C" fn write(
    _encoder: *const ffi::FLAC__StreamEncoder,
    data: *const u8,
    length: usize,
    _samples: u32,
    _frame: u32,
    output: *mut c_void,
) -> ffi::FLAC__StreamEncoderWriteStatus {
    // SAFETY: `output` is the vector from `FlacEncoder::new`, and libFLAC gives a valid buffer.
    unsafe { (*output.cast::<Vec<u8>>()).extend(std::slice::from_raw_parts(data, length)) };
    ffi::FLAC__STREAM_ENCODER_WRITE_STATUS_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const LENGTH: usize = 1920;

    /// Encodes, and compares the result of a different decoder.
    fn check(name: &str, sample: impl Fn(usize) -> [i32; 2]) {
        let samples: Vec<[i32; 2]> = (0..5 * LENGTH).map(sample).collect();
        let mut encoder = FlacEncoder::new(48_000, LENGTH).unwrap();
        let mut file = b"fLaC\x80\0\0\x22".to_vec();
        file.extend([
            0x07, 0x80, 0x07, 0x80, 0, 0, 0, 0, 0, 0, 0x0B, 0xB8, 0x02, 0xF0,
        ]);
        file.extend([0; 20]);
        let header = file.len();
        for frame in samples.chunks(LENGTH) {
            file.extend(encoder.encode(frame).unwrap());
        }
        println!("{name}: {} of {}", file.len() - header, 4 * samples.len());
        let mut reader = claxon::FlacReader::new(Cursor::new(file)).unwrap();
        let decoded: Vec<i32> = reader.samples().map(Result::unwrap).collect();
        assert!(
            decoded == samples[..samples.len() - LENGTH].as_flattened(),
            "{name}"
        );
    }

    #[test]
    fn a_different_decoder_gives_the_same_samples() {
        let tone = |n: usize, hz: f64, level: f64| {
            (level * (n as f64 * hz * std::f64::consts::TAU / 48e3).sin()).round() as i32
        };
        // A simple generator of noise.
        let noise = |n: usize| (n as u32).wrapping_mul(2_654_435_761).rotate_left(13) as i16;
        check("silence", |_| [0; 2]);
        check("tone", |n| [tone(n, 1e3, 20e3), tone(n, 1e3, 19e3)]);
        check("two tones", |n| [tone(n, 440.0, 3e4), tone(n, 5e3, 9e3)]);
        check("noise", |n| [noise(n).into(), noise(3 * n + 1).into()]);
        check("extreme", |n| {
            let high = if n % 2 == 0 { 32767 } else { -32768 };
            [high, -1 - high]
        });
        check("steps", |n| [if n % 700 < 9 { 32767 } else { 1 }, -5]);
    }
}
