//! Compares all kernel versions with a calculation in 64-bit precision.

use mpx_dsp::kernels::MIX_BLOCK;
use mpx_dsp::{Kernels, SimdLevel};

const N: usize = 1003;

fn all_levels() -> impl Iterator<Item = (SimdLevel, Kernels)> {
    SimdLevel::available().map(|level| (level, Kernels::for_level(level).unwrap()))
}

/// Simple pseudo-random values from -1 to +1.
fn noise(seed: u32, count: usize) -> Vec<f32> {
    let mut state = seed;
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(state) / f64::from(u32::MAX) * 2.0 - 1.0) as f32
        })
        .collect()
}

#[track_caller]
fn assert_near(actual: f32, expected: f64, tolerance: f64, what: impl std::fmt::Display) {
    let error = (f64::from(actual) - expected).abs();
    assert!(error <= tolerance, "{what}: {actual} is not {expected}");
}

#[test]
fn converts_all_byte_values() {
    let input: Vec<u8> = (0..=255).flat_map(|n| [n, 255 - n]).collect();
    for (level, k) in all_levels() {
        let (mut i, mut q) = (vec![0.0; 256], vec![0.0; 256]);
        k.convert_u8(&input, &mut i, &mut q);
        for n in 0..256 {
            let expected = (n as f64 - 127.5) / 127.5;
            assert_near(i[n], expected, 1e-7, level);
            assert_near(q[n], -expected, 1e-7, level);
        }
    }
}

#[test]
fn mixes_blocks_of_all_lengths() {
    let step = 0.123_f64;
    let table = [
        std::array::from_fn(|n| (step * n as f64).cos() as f32),
        std::array::from_fn(|n| (step * n as f64).sin() as f32),
    ];
    let start = 0.7_f64;
    for (level, k) in all_levels() {
        for len in 0..=MIX_BLOCK {
            let (i, q) = (noise(1, len), noise(2, len));
            let (mut a, mut b) = (i.clone(), q.clone());
            k.mix(
                &mut a,
                &mut b,
                &table,
                [start.cos() as f32, start.sin() as f32],
            );
            for n in 0..len {
                let (s, c) = (start + step * n as f64).sin_cos();
                let (x, y) = (f64::from(i[n]), f64::from(q[n]));
                assert_near(a[n], x * c - y * s, 4e-7, level);
                assert_near(b[n], x * s + y * c, 4e-7, level);
            }
        }
    }
}

#[test]
fn filters() {
    for (level, k) in all_levels() {
        for tap_count in [1, 7, 32, 45, 160] {
            let taps = noise(4, tap_count);
            for len in [1, 31, 64, N] {
                let input = noise(3, len + tap_count - 1);
                let mut output = vec![0.5; len];
                k.fir_add(&taps, &input, &mut output);
                for (n, &out) in output.iter().enumerate() {
                    let expected: f64 = (0..tap_count)
                        .map(|t| f64::from(taps[t]) * f64::from(input[n + t]))
                        .sum();
                    assert_near(out, expected + 0.5, 1e-5, level);
                }
            }
        }
    }
}

#[test]
fn splits_and_joins() {
    let input = noise(5, 332);
    for (level, k) in all_levels() {
        let split = |x: &[f32]| {
            let (mut even, mut odd) = (vec![0.0; x.len() / 2], vec![0.0; x.len() / 2]);
            k.split_pairs(x, &mut even, &mut odd);
            [even, odd]
        };
        let [even, odd] = split(&input);
        let [[a, c], [b, d]] = [split(&even), split(&odd)];
        let mut output = vec![0.0; input.len()];
        k.join_quads(&[a, b, c, d], &mut output);
        assert_eq!(output, input, "{level}");
    }
}

#[test]
fn finds_phase_differences() {
    // Steps from almost -180 to almost +180 degrees, with a change of level.
    let steps: Vec<f64> = (0..N)
        .map(|n| 179f64.to_radians() * (n as f64 * 0.7).sin())
        .collect();
    let mut angle = 0.3_f64;
    let (mut i, mut q) = (vec![angle.cos() as f32], vec![angle.sin() as f32]);
    for (n, step) in steps.iter().enumerate() {
        angle += step;
        let level = 10f64.powi(-(n as i32 % 4));
        i.push((level * angle.cos()) as f32);
        q.push((level * angle.sin()) as f32);
    }
    for (level, k) in all_levels() {
        let mut output = vec![0.0; N];
        k.discriminate(&i, &q, 1.0, &mut output);
        for (&out, &step) in output.iter().zip(&steps) {
            assert_near(out, step, 6e-7, level);
        }
    }
}

#[test]
fn discriminator_accepts_silence() {
    for (level, k) in all_levels() {
        let mut output = vec![1.0; 40];
        k.discriminate(&[0.0; 41], &[0.0; 41], 1.0, &mut output);
        assert!(output.iter().all(|&x| x == 0.0), "{level}: {output:?}");
    }
}

#[test]
fn calculates_magnitudes() {
    let (i, q) = (noise(8, N), noise(9, N));
    for (level, k) in all_levels() {
        let mut output = vec![0.0; N];
        k.magnitude(&i, &q, &mut output);
        for n in 0..N {
            assert_near(
                output[n],
                f64::from(i[n]).hypot(f64::from(q[n])),
                2e-7,
                level,
            );
        }
    }
}

#[test]
fn calculates_statistics() {
    for len in [0, 1, 15, 16, N] {
        let input = noise(7, len);
        let sum: f64 = input.iter().map(|&x| f64::from(x)).sum();
        let squares: f64 = input.iter().map(|&x| f64::from(x).powi(2)).sum();
        for (level, k) in all_levels() {
            let stats = k.stats(&input);
            assert_eq!(
                stats.min,
                input.iter().copied().fold(f32::INFINITY, f32::min)
            );
            assert_eq!(
                stats.max,
                input.iter().copied().fold(f32::NEG_INFINITY, f32::max)
            );
            assert!((stats.sum - sum).abs() < 1e-9, "{level}");
            assert!((stats.sum_squares - squares).abs() < 1e-9, "{level}");
        }
    }
}

#[test]
fn finds_peaks_between_samples() {
    for (level, k) in all_levels() {
        assert_eq!(k.curve_range(&[2.0]), [2.0, 2.0], "{level}");
        assert_eq!(
            k.curve_range(&[1.0, 3.0, 2.0, 2.0]),
            [1.0, 3.0 + 1.0 / 24.0],
            "{level}"
        );
        // The samples of this sine wave never reach the peak.
        for len in [40, 41, 55, 1000] {
            let wave: Vec<f32> = (0..len)
                .map(|n| (std::f64::consts::PI * (f64::from(n) + 0.5) / 10.0).sin() as f32)
                .collect();
            for peak in k.curve_range(&wave) {
                assert_near(peak.abs(), 1.0, 2e-3, format!("{level}, {len} samples"));
            }
        }
    }
}

#[test]
fn tuning_selects_available_levels() {
    let (best, timings) = Kernels::tuned();
    assert!(best.levels().iter().all(|(_, level)| level.is_available()));
    assert_eq!(
        timings.len(),
        best.levels().len() * SimdLevel::available().count()
    );
}
