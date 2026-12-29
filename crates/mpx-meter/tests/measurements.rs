//! Compares the measurements with the known values of simulated signals.

use mpx_dsp::frontend::MPX_RATE;
use mpx_dsp::{Kernels, SimdLevel};
use mpx_meter::*;
use mpx_sim::calibrator::{Receiver, Samples};
use mpx_sim::rds::Program;
use mpx_sim::{AmTone, Echo, MpxConfig, MpxGenerator, Noise, Pilot, Preset, RdsCarrier, Sca, Tone};
use std::f64::consts::TAU;

const PERCENT: f64 = FULL_DEVIATION / 100.0;

fn kernels() -> Kernels {
    Kernels::for_level(SimdLevel::highest()).unwrap()
}

/// Measures a signal that goes through the simulated receiver.
fn measure(receiver: &Receiver, config: &AnalyzerConfig, mpx: &MpxConfig, seconds: f64) -> Report {
    let config = AnalyzerConfig {
        front_end: receiver.front_end,
        ..config.clone()
    };
    let mut analyzer = Analyzer::new(kernels(), &config);
    receiver.play(mpx, seconds, |samples| match samples {
        Samples::Bytes(bytes) => analyzer.process_u8(bytes),
        Samples::Iq(iq) => analyzer.process_iq(iq),
    });
    analyzer.report()
}

/// Measures an MPX signal directly. This is faster for long measurements.
fn measure_mpx(config: &AnalyzerConfig, mpx: &MpxConfig, seconds: f64) -> Report {
    let mut generator = MpxGenerator::new(mpx, MPX_RATE);
    let mut analyzer = Analyzer::new(kernels(), config);
    for _ in 0..(seconds * 100.0) as usize {
        let block: Vec<f32> = (0..3000).map(|_| generator.next_value() as f32).collect();
        analyzer.process_mpx(&block);
    }
    analyzer.report()
}

fn with_noise(cnr: f64) -> Receiver {
    Receiver {
        noise: Some(Noise {
            cnr,
            bandwidth: 250e3,
            seed: 7,
        }),
        ..Receiver::rtl_sdr()
    }
}

fn station() -> MpxConfig {
    Preset::find("station").unwrap().config()
}

fn tone(frequency: f64, percent: f64) -> Tone {
    Tone {
        frequency,
        deviation: percent * PERCENT,
    }
}

fn mono(frequency: f64, percent: f64) -> MpxConfig {
    MpxConfig {
        tones: vec![tone(frequency, percent)],
        ..Default::default()
    }
}

#[track_caller]
fn near(name: &str, actual: f64, expected: f64, tolerance: f64) {
    println!("{name}: {actual:.4} (correct: {expected})");
    assert!(
        (actual - expected).abs() <= tolerance,
        "{name}: {actual} is not {expected}"
    );
}

#[test]
fn station_with_8_bit_receiver() {
    let report = measure(
        &with_noise(45.0),
        &AnalyzerConfig::default(),
        &station(),
        4.0,
    );
    near("carrier offset", report.carrier_offset.unwrap(), 0.0, 5.0);
    near("pilot level", report.pilot.deviation, 6750.0, 2.0);
    near("pilot frequency", report.pilot.frequency, 19e3, 0.002);
    near("RDS level", report.rds.deviation, 3000.0, 10.0);
    near("RDS phase", report.rds.phase.unwrap().abs(), 90.0, 0.2);
    assert_eq!(report.rds.locked, Some(true));
    assert_eq!(report.rds.status, RdsStatus::Normal);
    assert_eq!(report.rds.block_error_rate, Some(0.0));
    assert_eq!(report.rds.data.pi, Some(0x8FFF));
    assert_eq!(report.rds.data.ps.as_deref(), Some("DESVIO75"));
    let text = report.rds.data.radio_text.as_deref();
    assert_eq!(text, Some("Desvio75 test signal"));

    let stereo = &report.stereo;
    // The noise increases the peaks.
    near("left peak", stereo.left.peak, 30_300.0, 300.0);
    near("right peak", stereo.right.peak, 30_300.0, 300.0);
    // 40% is -7.96 dB.
    near("left RMS", stereo.left.rms_db, -7.96, 0.01);
    near("sum RMS", stereo.sum.rms_db, -10.97, 0.01);
    near("correlation", stereo.correlation.unwrap(), 0.0, 0.001);
    near("38 kHz phase", stereo.subcarrier_phase.unwrap(), 0.0, 0.1);
    assert!(stereo.subcarrier_db < -70.0);
}

/// The position of the station in the receiver signal must not change the results.
#[test]
fn frequency_offset_has_no_effect() {
    for offset in [300e3, 600e3, -600e3, 850e3] {
        // Also the peak and the stereo separation, without noise.
        let mut receiver = Receiver::rtl_sdr();
        receiver.front_end.carrier_offset = offset;
        let preset = Preset::find("left-10k").unwrap();
        let config = AnalyzerConfig::default();
        let report = measure(&receiver, &config, &preset.config(), 2.0);
        let total = report.deviation.peak / PERCENT;
        near("total peak", total, preset.total.unwrap(), 0.25);
        assert!(report.stereo.separation_db < -66.0);

        let mut receiver = with_noise(45.0);
        receiver.front_end.carrier_offset = offset;
        let report = measure(&receiver, &AnalyzerConfig::default(), &station(), 3.0);
        near("carrier offset", report.carrier_offset.unwrap(), 0.0, 5.0);
        near("pilot level", report.pilot.deviation, 6750.0, 10.0);
        near("left RMS", report.stereo.left.rms_db, -7.96, 0.01);
        assert_eq!(report.rds.data.ps.as_deref(), Some("DESVIO75"));
        assert!(report.reflection.unwrap().channel_response.unwrap() < 0.2);
    }
}

#[test]
fn deemphasis_agrees_with_the_analog_filter() {
    for (deemphasis, time) in [(Deemphasis::Us50, 50e-6), (Deemphasis::Us75, 75e-6)] {
        let config = AnalyzerConfig {
            deemphasis,
            ..Default::default()
        };
        for frequency in [400.0, 5e3, 15e3] {
            let left = measure_mpx(&config, &mono(frequency, 50.0), 2.0)
                .stereo
                .left;
            let expected = -10.0 * (1.0 + (TAU * frequency * time).powi(2)).log10();
            let measured = left.rms_deemphasized_db - left.rms_db;
            near(&format!("{frequency} Hz"), measured, expected, 0.003);
        }
    }
}

#[test]
fn separation_of_the_decoder() {
    // The limits of the separation are those in `docs/accuracy.md`.
    for (name, receiver, separation) in [
        ("ideal", Receiver::ideal(), 87.0),
        ("8 bit", Receiver::rtl_sdr(), 66.0),
    ] {
        for preset in ["left-1k", "left-5k", "left-10k", "left-15k"] {
            let preset = Preset::find(preset).unwrap();
            let report = measure(&receiver, &AnalyzerConfig::default(), &preset.config(), 2.0);
            let total = report.deviation.peak / PERCENT;
            near("total peak", total, preset.total.unwrap(), 0.25);
            let (stereo, preset) = (report.stereo, preset.name);
            println!("{name} {preset}: {:.1} dB", stereo.separation_db);
            assert!(stereo.separation_db <= -separation);
            near("left peak", stereo.left.peak / PERCENT, 90.0, 0.2);
        }
    }
}

#[test]
fn wrong_pilot_frequency_is_measured() {
    let mut mpx = station();
    let pilot = Pilot {
        frequency: 19_001.7,
        deviation: 6750.0,
    };
    mpx.pilot = Some(pilot);
    mpx.rds[0].frequency = 3.0 * pilot.frequency;
    let report = measure_mpx(&AnalyzerConfig::default(), &mpx, 7.0);
    near("pilot frequency", report.pilot.frequency, 19_001.7, 0.001);
    near("RDS phase", report.rds.phase.unwrap().abs(), 90.0, 0.1);
    near(
        "38 kHz phase",
        report.stereo.subcarrier_phase.unwrap(),
        0.0,
        0.05,
    );
    near("left RMS", report.stereo.left.rms_db, -7.96, 0.01);
    assert!(report.pilot.am_percent < 0.2, "{}", report.pilot.am_percent);
}

#[test]
fn clock_error_corrects_the_pilot_frequency() {
    let config = AnalyzerConfig {
        clock_ppm: -2.0,
        ..Default::default()
    };
    // A clock that is 2 ppm too slow shows the correct pilot at a frequency that is too high.
    let mut mpx = station();
    mpx.pilot = Some(Pilot {
        frequency: 19_000.038,
        deviation: 6750.0,
    });
    let frequency = measure_mpx(&config, &mpx, 3.0).pilot.frequency;
    near("pilot frequency", frequency, 19e3, 0.001);
}

#[test]
fn rds_without_lock() {
    let mut mpx = station();
    mpx.rds[0].frequency += 0.5;
    let rds = measure_mpx(&AnalyzerConfig::default(), &mpx, 7.0).rds;
    assert_eq!(rds.locked, Some(false));
    assert_eq!(rds.phase, None);
    near("RDS level", rds.deviation, 3000.0, 15.0);
    assert_eq!(rds.data.ps.as_deref(), Some("DESVIO75"));

    // The limit of the standard is 6 Hz. This station has no pilot.
    mpx.rds[0].frequency = 57_006.0;
    mpx.pilot = None;
    let report = measure_mpx(&AnalyzerConfig::default(), &mpx, 7.0);
    assert!(!report.pilot.present);
    assert_eq!(report.rds.locked, None);
    assert_eq!(report.rds.data.ps.as_deref(), Some("DESVIO75"));
}

#[test]
fn rds_level_in_noise() {
    for (cnr, tolerance) in [(35.0, 10.0), (25.0, 20.0)] {
        let rds = measure(
            &with_noise(cnr),
            &AnalyzerConfig::default(),
            &station(),
            5.0,
        )
        .rds;
        let snr = rds.snr_db.unwrap();
        println!(
            "C/N {cnr} dB: {:?}, S/N {snr:.1} dB, errors {:?}",
            rds.status, rds.block_error_rate
        );
        near("RDS level", rds.deviation, 3000.0, tolerance);
        assert_eq!(rds.data.pi, Some(0x8FFF));
    }
    let mut mpx = station();
    mpx.rds.clear();
    let rds = measure(&with_noise(20.0), &AnalyzerConfig::default(), &mpx, 3.0).rds;
    assert_eq!(rds.status, RdsStatus::None);
    assert!(!rds.synchronized);
}

#[test]
fn rds2_subcarriers() {
    let mut mpx = station();
    for (frequency, percent) in [(66.5e3, 2.0), (71.25e3, 3.0)] {
        mpx.rds.push(RdsCarrier {
            frequency,
            deviation: percent * PERCENT,
            phase: 0.0,
            program: Program::default(),
        });
    }
    let config = AnalyzerConfig {
        rds2: true,
        ..Default::default()
    };
    let report = measure(&Receiver::rtl_sdr(), &config, &mpx, 4.0);
    near("RDS2 at 66.5 kHz", report.rds2[0].deviation, 1500.0, 30.0);
    near("RDS2 at 71.25 kHz", report.rds2[1].deviation, 2250.0, 30.0);
    assert_eq!(report.rds2[2].status, RdsStatus::None);
    for rds in &report.rds2[..2] {
        assert_eq!(rds.locked, Some(true));
        assert_eq!(rds.block_error_rate, Some(0.0));
    }
    near("RDS at 57 kHz", report.rds.deviation, 3000.0, 30.0);
}

#[test]
fn peak_detector_reads_tones_correctly() {
    use PeakResponse::*;
    for response in [Instant, Us125, Us250, Us500, Ms1] {
        for frequency in [100.0, 1e3, 15e3, 57e3, 76e3] {
            let config = AnalyzerConfig {
                deviation: DeviationConfig {
                    response,
                    ..Default::default()
                },
                ..Default::default()
            };
            let deviation = measure_mpx(&config, &mono(frequency, 100.0), 3.0).deviation;
            let name = format!("{response:?} {frequency} Hz");
            near(
                &name,
                deviation.peak,
                FULL_DEVIATION,
                0.005 * FULL_DEVIATION,
            );
            near(
                &name,
                deviation.positive,
                FULL_DEVIATION,
                0.002 * FULL_DEVIATION,
            );
        }
    }
}

#[test]
fn deviation_includes_only_the_selected_frequencies() {
    let peak = |bandwidth, frequency| {
        let config = AnalyzerConfig {
            deviation: DeviationConfig {
                bandwidth,
                ..Default::default()
            },
            ..Default::default()
        };
        let report = measure_mpx(&config, &mono(frequency, 100.0), 3.0);
        report.deviation.positive
    };
    for bandwidth in [60e3, 75e3, 99e3, DeviationConfig::MAX_BANDWIDTH] {
        let name = format!("tone at the end of {bandwidth} Hz");
        let tolerance = 0.002 * FULL_DEVIATION;
        near(&name, peak(bandwidth, bandwidth), FULL_DEVIATION, tolerance);
    }
    for bandwidth in [60e3, 75e3, 90e3] {
        let name = format!("tone above {bandwidth} Hz");
        near(&name, peak(bandwidth, bandwidth + 6.5e3), 0.0, 10.0);
    }
}

#[test]
fn slow_detector_decreases_the_effect_of_noise() {
    let peak = |response, bandwidth| {
        let config = AnalyzerConfig {
            deviation: DeviationConfig {
                response,
                bandwidth,
            },
            ..Default::default()
        };
        let report = measure(&with_noise(20.0), &config, &mono(1e3, 100.0), 3.0);
        report.deviation.peak / PERCENT
    };
    let full = DeviationConfig::MAX_BANDWIDTH;
    let instant = peak(PeakResponse::Instant, full);
    let us125 = peak(PeakResponse::Us125, full);
    let ms1 = peak(PeakResponse::Ms1, full);
    let filtered = peak(PeakResponse::Us125, 60e3);
    println!("C/N 20 dB: {instant:.1}%, {us125:.1}%, {ms1:.1}%, to 60 kHz {filtered:.1}%");
    assert!(instant > us125 && us125 > ms1 && us125 > filtered);
}

#[test]
fn bass_does_not_change_the_carrier_offset() {
    let mut analyzer = Analyzer::new(kernels(), &AnalyzerConfig::default());
    let mut generator = MpxGenerator::new(&mono(40.7, 100.0), MPX_RATE);
    for _ in 0..80 {
        let block: Vec<f32> = (0..15_000)
            .map(|_| (generator.next_value() + 1300.0) as f32)
            .collect();
        analyzer.process_mpx(&block);
    }
    let report = analyzer.report();
    near(
        "carrier offset",
        report.carrier_offset.unwrap(),
        1300.0,
        20.0,
    );
    near(
        "positive peak",
        report.deviation.positive,
        FULL_DEVIATION,
        50.0,
    );
    near(
        "negative peak",
        report.deviation.negative,
        FULL_DEVIATION,
        50.0,
    );
}

#[test]
fn mpx_power_uses_a_60_second_window() {
    // A sine wave with 19 kHz deviation is 0 dBr by definition.
    let reference = mono(1e3, 19e3 / PERCENT);
    let power = measure_mpx(&AnalyzerConfig::default(), &reference, 63.0).power;
    assert_eq!(power.window_seconds, 60);
    near("60 s", power.sixty_seconds.unwrap(), 0.0, 0.001);
    near("maximum", power.maximum.unwrap(), 0.0, 0.001);

    let short = measure_mpx(&AnalyzerConfig::default(), &reference, 5.0).power;
    near("short", short.sixty_seconds.unwrap(), 0.0, 0.001);
    assert!(short.window_seconds < 5 && short.maximum.is_none());
}

#[test]
fn statistics_of_a_sine_wave() {
    // A sine wave with the amplitude A is above the limit x for 1 - 2/pi * asin(x / A) of the
    // time.
    let amplitude = 80e3;
    let statistics = measure_mpx(
        &AnalyzerConfig::default(),
        &mono(997.0, amplitude / PERCENT),
        5.0,
    )
    .statistics;
    let expected = |limit: f64| 1.0 - 2.0 / std::f64::consts::PI * (limit / amplitude).asin();
    near(
        "above 77 kHz",
        statistics.fraction_above_limit(),
        expected(77e3),
        1e-3,
    );
    let exceedance = statistics.exceedance();
    near("above 0 kHz", exceedance[0], 1.0, 0.0);
    near("above 40 kHz", exceedance[80], expected(40e3), 1e-3);
    assert!(!statistics.is_within_limit());
    // All 50 ms blocks have a peak of 80 kHz.
    let blocks: u64 = statistics.peak_histogram.iter().sum();
    let near_peak = statistics.peak_histogram[79] + statistics.peak_histogram[80];
    assert_eq!((near_peak, statistics.overshoots), (blocks, blocks));

    let legal = measure_mpx(&AnalyzerConfig::default(), &mono(997.0, 100.0), 5.0).statistics;
    assert!(legal.is_within_limit());
}

#[test]
fn sca_injection_and_modulation() {
    let mut mpx = MpxConfig {
        sca: [(67e3, 10.0, 3000.0), (92e3, 8.0, 0.0)]
            .map(|(frequency, percent, deviation)| Sca {
                frequency,
                deviation: percent * PERCENT,
                tone: Tone {
                    frequency: 1e3,
                    deviation,
                },
            })
            .into(),
        ..station()
    };
    let config = AnalyzerConfig {
        sca: [67e3, 91.95e3]
            .map(|frequency| ScaConfig {
                frequency,
                half_bandwidth: 7.5e3,
                audio_bandwidth: 5e3,
            })
            .into(),
        ..Default::default()
    };
    let sca = measure(&Receiver::rtl_sdr(), &config, &mpx, 3.0).sca;
    near("injection 67 kHz", sca[0].injection, 7500.0, 40.0);
    // The upper edge of the RDS signal gets into the filter and increases the peak.
    near("modulation 67 kHz", sca[0].modulation, 3000.0, 200.0);
    near("offset 67 kHz", sca[0].offset, 0.0, 5.0);
    near("injection 92 kHz", sca[1].injection, 6000.0, 40.0);
    near("offset 92 kHz", sca[1].offset, 50.0, 5.0);
    assert!(sca[1].modulation < 100.0, "{}", sca[1].modulation);

    mpx.rds.clear();
    let sca = measure(&Receiver::ideal(), &config, &mpx, 3.0).sca;
    near("without RDS", sca[0].modulation, 3000.0, 5.0);
}

/// The frequency response of two signals is known: |1 + r exp(-j (w t + p))|.
#[test]
fn reflections_agree_with_theory() {
    let (delay, amplitude) = (5e-6, 0.10);
    for phase in [0.0, 90.0] {
        let receiver = Receiver {
            echo: Some(Echo {
                delay,
                amplitude,
                phase,
            }),
            ..Receiver::ideal()
        };
        let mpx = mono(400.0, 100.0);
        let result = measure(&receiver, &AnalyzerConfig::default(), &mpx, 11.0);
        let result = result.reflection.unwrap();
        let level = |f: f64| {
            let angle = TAU * f * delay - f64::to_radians(phase);
            (1.0 + amplitude * angle.cos()).hypot(amplitude * angle.sin())
        };
        let points: Vec<f64> = (-740..=740).map(|n| level(f64::from(n) * 100.0)).collect();
        let max = points.iter().copied().fold(0.0, f64::max);
        let min = points.iter().copied().fold(9.0, f64::min);
        let response = 100.0 * (max - min) / (2.0 * level(0.0));
        let slope = points
            .windows(2)
            .map(|w| (w[1] - w[0]).abs() / 0.1)
            .fold(0.0, f64::max);
        near(
            "channel response",
            result.channel_response.unwrap(),
            response,
            0.3,
        );
        // The AM depth uses the mean value during the sine wave, not the value at the carrier.
        let deviation = |n: i32| 75e3 * (TAU * f64::from(n) / 1000.0).sin();
        let mean = (0..1000).map(|n| level(deviation(n))).sum::<f64>() / 1000.0;
        near(
            "AM depth",
            result.am_depth,
            response * level(0.0) / mean,
            0.2,
        );
        near("gradient", result.gradient.unwrap(), 100.0 * slope, 0.02);
        println!("echo product {:.1}", result.echo_product.unwrap());
        // The AM depth is above 5%, but the gradient of a short echo is below 0.4 %/kHz.
        assert_eq!(result.suitable, Some(true));
    }

    let receiver = Receiver {
        echo: Some(Echo {
            delay: 9e-6,
            amplitude: 0.3,
            phase: 90.0,
        }),
        ..Receiver::ideal()
    };
    let report = measure(
        &receiver,
        &AnalyzerConfig::default(),
        &mono(400.0, 100.0),
        11.0,
    );
    assert_eq!(report.reflection.unwrap().suitable, Some(false));
}

#[test]
fn am_noise() {
    let receiver = Receiver {
        am: Some(AmTone {
            frequency: 1e3,
            depth: 0.01,
        }),
        level_dbfs: -3.0,
        ..Receiver::ideal()
    };
    let config = AnalyzerConfig::default();
    let result = measure(&receiver, &config, &MpxConfig::default(), 3.0);
    let result = result.reflection.unwrap();
    // 1% AM is -40 dB. The de-emphasis decreases 1 kHz by 0.87 dB.
    near("synchronous AM", result.synchronous_am_db, -40.0, 0.05);
    near("AM noise", result.am_noise_db, -40.87, 0.05);
    near("AM depth", result.am_depth, 1.0, 0.01);
    near("level", result.level_dbfs, -3.0, 0.01);

    let clean = measure(&Receiver::rtl_sdr(), &config, &station(), 3.0);
    let clean = clean.reflection.unwrap();
    println!("clean: {clean:?}");
    assert!(clean.synchronous_am_db < -55.0);
}

#[test]
fn silence_gives_no_false_results() {
    let mut analyzer = Analyzer::new(
        kernels(),
        &AnalyzerConfig {
            rds2: true,
            sca: vec![ScaConfig::default()],
            ..Default::default()
        },
    );
    analyzer.process_u8(&vec![128; 4_800_000]);
    let report = analyzer.report();
    assert!(!report.reflection.unwrap().carrier_present);

    // Noise without a station.
    let noise = measure(
        &with_noise(-20.0),
        &AnalyzerConfig::default(),
        &station(),
        3.0,
    );
    assert!(!noise.reflection.unwrap().carrier_present);
    assert_eq!(noise.rds.status, RdsStatus::None);
    let weak = measure(
        &with_noise(12.0),
        &AnalyzerConfig::default(),
        &station(),
        3.0,
    );
    assert!(weak.reflection.unwrap().carrier_present);
}

#[test]
fn carrier_to_noise_is_estimated() {
    for cnr in [25.0, 35.0, 45.0] {
        for mpx in [station(), mono(1e3, 50.0)] {
            let report = measure(&with_noise(cnr), &AnalyzerConfig::default(), &mpx, 2.0);
            // The simulation uses 250 kHz and the report 200 kHz. The converter also adds noise.
            let expected = cnr + 10.0 * (250f64 / 200.0).log10();
            near("C/N", report.carrier_to_noise.unwrap(), expected, 1.5);
        }
    }
}

fn mask(detector: MaskDetector, mpx: &MpxConfig) -> MaskReport {
    let mut analyzer = Analyzer::new(kernels(), &AnalyzerConfig::default());
    let mut meter = MaskMeter::new(detector);
    with_noise(55.0).play(mpx, 3.0, |samples| {
        if let Samples::Bytes(bytes) = samples {
            analyzer.process_u8(bytes);
            meter.process(analyzer.wide());
        }
    });
    meter.report()
}

#[test]
fn spectrum_mask_finds_too_much_deviation() {
    for detector in [MaskDetector::Swept, MaskDetector::Realtime] {
        // The spectrum of a slow tone ends near its deviation. A tone with exactly 75 kHz would
        // be 0.5 dB above the mask, which starts at 74 kHz.
        let legal = mask(detector, &mono(1e3, 90.0));
        println!(
            "{detector:?}: {:?} dB at {} Hz",
            legal.margin, legal.margin_offset
        );
        assert!(legal.margin.unwrap() > 3.0);
        assert_eq!(legal.hold.len(), 341);
        assert!((legal.hold.iter().copied().fold(-99.0, f32::max)).abs() < 1e-3);
        // Far from the carrier there is only noise.
        assert!(legal.hold[0] < -50.0, "{}", legal.hold[0]);

        let illegal = mask(detector, &mono(1e3, 140.0));
        println!(
            "{detector:?}: {:?} dB at {} Hz",
            illegal.margin, illegal.margin_offset
        );
        assert!(illegal.margin.unwrap() < -5.0);
        assert!((95e3..115e3).contains(&illegal.margin_offset.abs()));
    }
}

#[test]
fn loudness_of_a_station() {
    // L and R have tones of 40% at 400 Hz and 1500 Hz.
    let loudness = measure_mpx(&AnalyzerConfig::default(), &station(), 5.0).loudness;
    near("momentary", loudness.momentary.unwrap(), -8.5, 0.5);
    near("PSR", loudness.psr.unwrap(), 0.5, 0.2);
}

/// Amplitude of a tone in the left and the right loudspeaker. The monitor starts 0.35 s later than
/// the analyzer.
fn listen(channels: MonitorChannels, low_pass: f64, mpx: &MpxConfig, frequency: f64) -> [f64; 2] {
    let config = MonitorConfig {
        channels,
        low_pass,
        deemphasis: Deemphasis::Us75,
    };
    let mut monitor = Monitor::new(kernels(), config);
    let mut generator = MpxGenerator::new(mpx, MPX_RATE);
    let mut analyzer = Analyzer::new(kernels(), &AnalyzerConfig::default());
    let mut audio = [Vec::new(), Vec::new()];
    let samples: Vec<f32> = (0..450_000)
        .map(|_| generator.next_value() as f32)
        .collect();
    analyzer.process_mpx_with(&samples, |block| {
        if block.time > 0.34 {
            for (all, new) in audio.iter_mut().zip(monitor.process(&block)) {
                all.extend_from_slice(new);
            }
        }
    });
    // Without the start of the filters.
    let rate = monitor.rate();
    let start = (rate * 0.2) as usize;
    audio.map(|x| mpx_dsp::tone::measure_tone(&x[start..], frequency, rate).0)
}

fn deemphasized(frequency: f64) -> f64 {
    1.0 / (1.0 + (TAU * frequency * 75e-6).powi(2)).sqrt()
}

#[test]
fn monitor_selects_the_channels() {
    use MonitorChannels::*;
    let left_only = MpxConfig {
        left: vec![tone(1e3, 90.0)],
        ..Preset::find("left-1k").unwrap().config()
    };
    let full = 90.0 * PERCENT * deemphasized(1e3);
    for (channels, left, right) in [
        (Stereo, 1.0, 0.0),
        (Swapped, 0.0, 1.0),
        (Sum, 0.5, 0.5),
        (Difference, 0.5, 0.5),
        (PhaseTest, 0.0, 0.0),
        (Left, 1.0, 1.0),
        (Right, 0.0, 0.0),
    ] {
        let levels = listen(channels, 15e3, &left_only, 1e3);
        near(&format!("{channels:?} left"), levels[0] / full, left, 0.002);
        near(
            &format!("{channels:?} right"),
            levels[1] / full,
            right,
            0.002,
        );
    }
    // A phase error of the station gives a part of the S signal with a phase of 90 degrees. These
    // two tones are 10% of 1 kHz with this phase. Only the test mode makes them audible.
    let phase_error = MpxConfig {
        tones: vec![tone(39e3, 5.0), tone(37e3, -5.0)],
        ..left_only
    };
    let [test, _] = listen(PhaseTest, 15e3, &phase_error, 1e3);
    near("test with an error", test / full, 10.0 / 90.0, 0.002);
    let [_, right] = listen(Stereo, 15e3, &phase_error, 1e3);
    near("stereo with an error", right / full, 0.0, 0.002);
}

#[test]
fn monitor_has_a_selectable_bandwidth() {
    let mpx = MpxConfig {
        tones: vec![tone(17e3, 20.0), tone(19e3, 9.0)],
        ..Default::default()
    };
    // Levels of 17 and 19 kHz without the effect of the de-emphasis.
    let levels = |low_pass| {
        [(17e3, 20.0), (19e3, 9.0)].map(|(frequency, percent)| {
            let [left, _] = listen(MonitorChannels::Sum, low_pass, &mpx, frequency);
            left / (percent * PERCENT * deemphasized(frequency))
        })
    };
    for (low_pass, tone, pilot) in [
        (15e3, 0.0, 0.0),
        (17.5e3, 1.0, 0.0),
        (20e3, 1.0, 1.0),
        (MonitorConfig::FULL_BANDWIDTH, 1.0, 1.0),
    ] {
        let [at_17, at_19] = levels(low_pass);
        near(&format!("17 kHz with {low_pass} Hz"), at_17, tone, 0.002);
        near(&format!("19 kHz with {low_pass} Hz"), at_19, pilot, 0.002);
    }
}
