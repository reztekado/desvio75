//! Accuracy of the path from receiver samples to the MPX signal.
//!
//! The limits are those in `docs/accuracy.md`. Change the document if a limit changes.

use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::tone::measure_tone;
use mpx_dsp::{FrontEndConfig, Kernels, SimdLevel};
use mpx_sim::calibrator::{Reading, Receiver};
use mpx_sim::{FULL_DEVIATION, MpxConfig, Noise, PRESETS, Preset, Tone};

fn kernels() -> Kernels {
    Kernels::for_level(SimdLevel::highest()).unwrap()
}

fn ideal_receiver(bandwidth: f64) -> Receiver {
    let mut receiver = Receiver::ideal();
    receiver.front_end.bandwidth = bandwidth;
    receiver
}

/// A channel filter that has no effect on the signal.
fn wide_receiver() -> Receiver {
    ideal_receiver(FrontEndConfig::MAX_BANDWIDTH)
}

fn tones(list: &[(f64, f64)]) -> MpxConfig {
    let tone = |&(frequency, deviation)| Tone {
        frequency,
        deviation,
    };
    MpxConfig {
        tones: list.iter().map(tone).collect(),
        ..Default::default()
    }
}

fn amplitude(mpx: &[f32], frequency: f64) -> f64 {
    measure_tone(mpx, frequency, MPX_RATE).0
}

/// A narrow channel filter removes the outer sidebands of high modulation frequencies. Thus the
/// demodulator is tested with the widest filter, and the default filter with a higher limit.
#[test]
fn response_is_flat_to_100_khz() {
    for (bandwidth, tolerance) in [(400e3, 1e-4), (300e3, 1e-3)] {
        let receiver = ideal_receiver(bandwidth);
        for frequency in [30.0, 1e3, 15e3, 19e3, 38e3, 57e3, 76e3, 92e3, 100e3] {
            let config = tones(&[(frequency, 7500.0)]);
            let mpx = receiver.receive(&config, kernels(), 0.2);
            let error = amplitude(&mpx, frequency) / 7500.0 - 1.0;
            println!("{bandwidth} {frequency:>8} Hz: {:+.5}%", error * 100.0);
            assert!(error.abs() < tolerance, "{frequency} Hz: error {error}");
        }
    }
}

#[test]
fn full_deviation_is_correct() {
    for frequency in [400.0, 1e3, 5e3, 15e3] {
        let config = tones(&[(frequency, FULL_DEVIATION)]);
        let mpx = wide_receiver().receive(&config, kernels(), 0.1);
        let reading = Reading::new(&mpx, kernels());
        println!("{frequency:>8} Hz: {reading:?}");
        assert!((reading.positive_peak - FULL_DEVIATION).abs() < 40.0);
        assert!((reading.negative_peak - FULL_DEVIATION).abs() < 40.0);
        assert!((reading.power_dbr - 11.926).abs() < 0.002);
    }
}

#[test]
fn presets_have_the_correct_total() {
    for (receiver, tolerance) in [(wide_receiver(), 0.01), (Receiver::rtl_sdr(), 0.2)] {
        for preset in PRESETS {
            let Some(total) = preset.total else { continue };
            let mpx = receiver.receive(&preset.config(), kernels(), 0.2);
            let measured = Reading::new(&mpx, kernels()).peak() / FULL_DEVIATION * 100.0;
            println!("{:<12} {measured:.3}% (correct: {total}%)", preset.name);
            assert!((measured - total).abs() < tolerance, "{}", preset.name);
        }
    }
}

/// Only the receiver path is tested here. The amplitudes of the sum and difference signals
/// show the separation that an ideal stereo decoder would get.
#[test]
fn stereo_separation_of_the_path() {
    for (name, audio) in [
        ("left-1k", 1e3),
        ("left-5k", 5e3),
        ("left-10k", 10e3),
        ("left-15k", 15e3),
    ] {
        let config = Preset::find(name).unwrap().config();
        for receiver in [Receiver::ideal(), Receiver::rtl_sdr()] {
            let mpx = receiver.receive(&config, kernels(), 0.2);
            let sum = amplitude(&mpx, audio);
            let difference = amplitude(&mpx, 38e3 - audio) + amplitude(&mpx, 38e3 + audio);
            let separation = -20.0 * ((sum - difference) / (sum + difference)).abs().log10();
            println!("{name}, 8 bit {}: {separation:.1} dB", receiver.eight_bit);
            assert!(separation >= 84.0, "{name}: {separation}");
        }
    }
}

#[test]
fn carrier_offset_is_the_mean_frequency() {
    let mpx = Receiver::rtl_sdr().receive(&MpxConfig::default(), kernels(), 0.1);
    let mean = Reading::new(&mpx, kernels()).mean;
    assert!(mean.abs() < 0.5, "{mean} Hz");
}

#[test]
fn eight_bit_noise_is_low() {
    let config = Preset::find("station").unwrap().config();
    let mpx = Receiver::rtl_sdr().receive(&config, kernels(), 0.5);
    // Empty places in the MPX spectrum of this signal.
    let noise = [17.1e3, 21.3e3, 48.7e3, 66e3].map(|f| amplitude(&mpx, f));
    println!("noise lines: {noise:.3?} Hz");
    assert!(noise.iter().all(|&x| x < 3.0));
}

/// For a high C/N, theory gives a noise deviation of sqrt(W^3 / (3 C/N0)) for the MPX
/// bandwidth W.
#[test]
fn noise_agrees_with_theory() {
    let (cnr, bandwidth) = (40.0, 250e3);
    let receiver = Receiver {
        noise: Some(Noise {
            cnr,
            bandwidth,
            seed: 1,
        }),
        ..Receiver::ideal()
    };
    let mpx = receiver.receive(&MpxConfig::default(), kernels(), 0.5);
    let measured = 19e3 / 2f64.sqrt() * 10f64.powf(Reading::new(&mpx, kernels()).power_dbr / 20.0);
    let carrier_to_density = 10f64.powf(cnr / 10.0) * bandwidth;
    // The correction filter also passes a part of the noise from 100 kHz to 120 kHz.
    let theory = |w: f64| (w.powi(3) / (3.0 * carrier_to_density)).sqrt();
    println!(
        "{measured:.1} Hz, theory {:.1} to {:.1} Hz",
        theory(100e3),
        theory(120e3)
    );
    assert!(theory(100e3) < measured && measured < theory(120e3));
}

/// All instruction sets must give the same measurement results.
#[test]
fn instruction_sets_agree() {
    let config = Preset::find("station").unwrap().config();
    let reference = Receiver::rtl_sdr().receive(&config, kernels(), 0.05);
    for level in SimdLevel::available() {
        let kernels = Kernels::for_level(level).unwrap();
        let mpx = Receiver::rtl_sdr().receive(&config, kernels, 0.05);
        let error = reference
            .iter()
            .zip(&mpx)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        println!("{level}: maximum difference {error} Hz");
        assert_eq!(mpx.len(), reference.len());
        assert!(error < 0.5, "{level}: {error} Hz");
    }
}

/// The size of the input blocks must not change the result.
#[test]
fn block_size_has_no_effect() {
    use mpx_dsp::FrontEnd;
    let bytes: Vec<u8> = (0..200_000u32)
        .map(|n| (n.wrapping_mul(n) / 7 % 251) as u8)
        .collect();
    let run = |size: usize| {
        let mut front_end = FrontEnd::new(kernels(), FrontEndConfig::default());
        let mut mpx = Vec::new();
        for block in bytes.chunks(size) {
            front_end.process_u8(block, &mut mpx);
        }
        mpx
    };
    let reference = run(bytes.len());
    for size in [2, 62, 1000, 16_384] {
        let mpx = run(size);
        assert_eq!(mpx.len(), reference.len());
        // The block limits of the oscillator are different, thus there are rounding errors.
        let error = reference.iter().zip(&mpx).map(|(a, b)| (a - b).abs());
        let error = error.fold(0.0, f32::max);
        assert!(error < 2.0, "block size {size}: {error} Hz");
    }
}

#[test]
fn rds_signal_has_the_theoretical_crest_factor() {
    use mpx_sim::rds::{DataSignal, Program};
    let crest = DataSignal::new(&Program::default(), MPX_RATE).crest_factor();
    println!("crest factor {crest:.4}");
    assert!((1.40..1.50).contains(&crest));
}
