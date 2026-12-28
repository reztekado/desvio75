//! Reads an MPX signal from WAV files.

use hound::{SampleFormat, WavSpec, WavWriter};
use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::tone::measure_tone;
use mpx_input::mpx_file::MpxFile;
use mpx_sim::{MpxGenerator, Preset};

#[test]
fn wav_files_have_the_correct_level() {
    let directory = std::env::temp_dir().join(format!("mpx-test-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    for (format, bits) in [
        (SampleFormat::Int, 16),
        (SampleFormat::Int, 24),
        (SampleFormat::Float, 32),
    ] {
        let path = directory.join(format!("{bits}.wav"));
        let spec = WavSpec {
            channels: 2,
            sample_rate: 192_000,
            bits_per_sample: bits,
            sample_format: format,
        };
        let mut writer = WavWriter::create(&path, spec).unwrap();
        let config = Preset::find("station").unwrap().config();
        let mut generator = MpxGenerator::new(&config, 192e3);
        for _ in 0..96_000 {
            let value = generator.next_value() / 75e3;
            if format == SampleFormat::Float {
                writer.write_sample(0.0f32).unwrap();
                writer.write_sample(value as f32).unwrap();
            } else {
                let scale = f64::from(1u32 << (bits - 1));
                writer.write_sample(0i32).unwrap();
                writer.write_sample((value * scale) as i32).unwrap();
            }
        }
        writer.finalize().unwrap();

        let mut file = MpxFile::open(&path, 75e3, 1).unwrap();
        assert!((file.bandwidth() - 87_936.0).abs() < 1.0);
        let mut mpx = Vec::new();
        while let Some(block) = file.read().unwrap() {
            mpx.extend(block);
        }
        let (pilot, _) = measure_tone(&mpx[1000..], 19e3, MPX_RATE);
        assert!((pilot - 6750.0).abs() < 1.0, "{bits} bits: {pilot}");
        assert!(MpxFile::open(&path, 75e3, 2).is_err());
    }
    std::fs::remove_dir_all(&directory).unwrap();
}
