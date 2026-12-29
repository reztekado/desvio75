//! Error of the measurements for different values of the C/N. This is the table in
//! `docs/accuracy.md`. It needs approximately one minute, thus it is not a part of the usual tests:
//! `cargo test -p mpx-meter --test noise -- --ignored --nocapture`

use mpx_dsp::{Kernels, SimdLevel};
use mpx_meter::{Analyzer, AnalyzerConfig, DeviationConfig, Report};
use mpx_sim::{FmConfig, FmGenerator, MpxConfig, Noise, Preset};

/// Seconds of the mean value. The highest noise peak is different in each second.
const SECONDS: usize = 12;
/// The limits of the peak deviation in Hz.
const BANDWIDTHS: [f64; 2] = [DeviationConfig::MAX_BANDWIDTH, 60e3];

#[derive(Clone, Copy, Default)]
struct Errors {
    /// Mean of the highest peak in each second, for both bandwidths, in Hz.
    peaks: [f64; 2],
    power: f64,
    pilot: f64,
    rds: f64,
    block_errors: f64,
}

/// Mean values of the station with noise.
fn measure(mpx: &MpxConfig, cnr: f64, seconds: usize) -> Errors {
    let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
    let mut analyzers = BANDWIDTHS.map(|bandwidth| {
        let config = AnalyzerConfig {
            deviation: DeviationConfig {
                bandwidth,
                ..Default::default()
            },
            ..Default::default()
        };
        Analyzer::new(kernels, &config)
    });
    let mut generator = FmGenerator::new(&FmConfig {
        sample_rate: 2.4e6,
        carrier_offset: 300e3,
        level_dbfs: -3.0,
        noise: Some(Noise {
            cnr,
            bandwidth: 200e3,
            seed: 7,
        }),
        echo: None,
        am: None,
        mpx: mpx.clone(),
    });
    let mut second = vec![0; 4_800_000];
    let mut sum = Errors::default();
    // The first two seconds have the start of the filters.
    for n in 0..seconds + 2 {
        generator.fill_u8(&mut second);
        let [full, limited]: [Report; 2] = analyzers.each_mut().map(|analyzer| {
            analyzer.process_u8(&second);
            analyzer.report()
        });
        if n < 2 {
            continue;
        }
        let mean = |x: f64| x / seconds as f64;
        sum.peaks[0] += mean(full.deviation.peak);
        sum.peaks[1] += mean(limited.deviation.peak);
        sum.power += mean(full.power.one_second.unwrap());
        sum.pilot += mean(full.pilot.deviation);
        sum.rds += mean(full.rds.deviation);
        sum.block_errors += mean(100.0 * full.rds.block_error_rate.unwrap_or(1.0));
    }
    sum
}

#[test]
#[ignore = "needs one minute"]
fn error_for_each_noise_ratio() {
    // The C/N, and the highest permitted errors: peaks in kHz, and MPX power in dB.
    const LIMITS: [(f64, [f64; 3]); 7] = [
        (45.0, [1.2, 0.6, 0.02]),
        (40.0, [2.0, 0.9, 0.03]),
        (30.0, [6.2, 2.9, 0.05]),
        (25.0, [11.5, 5.2, 0.12]),
        (20.0, [21.0, 9.5, 0.3]),
        (15.0, [38.0, 17.0, 0.9]),
        (12.0, [80.0, 32.0, 1.7]),
    ];
    let signals = ["station", "mono-1k"].map(|name| Preset::find(name).unwrap().config());
    let lines = std::thread::scope(|scope| {
        let signals = &signals;
        let clean = signals.each_ref().map(|mpx| measure(mpx, 200.0, 1));
        let workers = LIMITS.map(|(cnr, limits)| {
            let run = move || {
                let results = signals.each_ref().map(|mpx| measure(mpx, cnr, SECONDS));
                let largest = |read: fn(&Errors) -> f64| {
                    let error = |n: usize| read(&results[n]) - read(&clean[n]);
                    error(0).max(error(1))
                };
                let errors = [
                    largest(|e| e.peaks[0]) / 1e3,
                    largest(|e| e.peaks[1]) / 1e3,
                    largest(|e| e.power),
                ];
                (cnr, limits, errors, results[0])
            };
            scope.spawn(run)
        });
        workers.map(|worker| worker.join().unwrap())
    });
    for (cnr, _, [full, limited, power], station) in &lines {
        println!(
            "| {cnr} dB | {full:+.1} kHz | {limited:+.1} kHz | {power:+.2} dB | {:+.0} Hz | {:+.0} Hz | {:.0}% |",
            station.pilot - 6750.0,
            station.rds - 3000.0,
            station.block_errors
        );
    }
    for (cnr, limits, errors, station) in lines {
        for (error, limit) in errors.into_iter().zip(limits) {
            assert!(error <= limit, "C/N {cnr} dB: {error} is above {limit}");
        }
        assert!((station.pilot - 6750.0).abs() < 25.0);
        assert!((station.rds - 3000.0).abs() < 60.0);
    }
}
