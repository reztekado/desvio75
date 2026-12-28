//! Time-critical functions, with one compiled version for each instruction set.
//!
//! The algorithms are in the private `generic` module. They use fixed-size arrays, which the
//! compiler changes into vector instructions of the applicable width. The `kernels!` macro makes
//! the versions and the table of function pointers.

use std::fmt;
use std::hint::black_box;
use std::str::FromStr;
use std::time::{Duration, Instant};

/// Number of samples that one call of [`Kernels::mix`] processes at most.
pub const MIX_BLOCK: usize = 64;

/// Instruction set of a kernel version, from the lowest to the highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SimdLevel {
    /// What the compiler can use on all CPUs of the target architecture.
    Portable,
    /// SSE4.2 and POPCNT.
    Sse42,
    /// AVX without FMA (2nd and 3rd generation Intel Core).
    Avx,
    /// AVX2, FMA and BMI2.
    Avx2,
    /// AVX-512 F, BW, DQ and VL.
    Avx512,
}

impl SimdLevel {
    pub const ALL: [Self; 5] = [
        Self::Portable,
        Self::Sse42,
        Self::Avx,
        Self::Avx2,
        Self::Avx512,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Portable => "portable",
            Self::Sse42 => "sse4.2",
            Self::Avx => "avx",
            Self::Avx2 => "avx2",
            Self::Avx512 => "avx512",
        }
    }

    /// True if this CPU and its operating system can run this level.
    #[cfg(target_arch = "x86_64")]
    pub fn is_available(self) -> bool {
        match self {
            Self::Portable => true,
            Self::Sse42 => is_x86_feature_detected!("sse4.2") && is_x86_feature_detected!("popcnt"),
            Self::Avx => Self::Sse42.is_available() && is_x86_feature_detected!("avx"),
            Self::Avx2 => {
                Self::Avx.is_available()
                    && is_x86_feature_detected!("avx2")
                    && is_x86_feature_detected!("fma")
                    && is_x86_feature_detected!("bmi2")
            }
            Self::Avx512 => {
                Self::Avx2.is_available()
                    && is_x86_feature_detected!("avx512f")
                    && is_x86_feature_detected!("avx512bw")
                    && is_x86_feature_detected!("avx512dq")
                    && is_x86_feature_detected!("avx512vl")
            }
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    pub fn is_available(self) -> bool {
        self == Self::Portable
    }

    /// All levels that this CPU can run.
    pub fn available() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|level| level.is_available())
    }

    /// The highest level that this CPU can run. This is not always the fastest one.
    pub fn highest() -> Self {
        Self::available().last().unwrap_or(Self::Portable)
    }
}

impl fmt::Display for SimdLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl FromStr for SimdLevel {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|level| level.name() == text)
            .ok_or_else(|| {
                let names = Self::ALL.map(Self::name).join(", ");
                format!("unknown instruction set '{text}' (use one of: {names})")
            })
    }
}

/// Basic statistics of a block of samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub min: f32,
    pub max: f32,
    pub sum: f64,
    pub sum_squares: f64,
}

/// Makes one module with a version of each kernel for one instruction set.
macro_rules! level_module {
    ($module:ident, $attribute:meta, $fma:literal,
     $(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {
        mod $module {
            use super::*;
            $(
                #[$attribute]
                pub unsafe fn $name($($arg: $ty),*) $(-> $ret)? {
                    generic::$name::<$fma>($($arg),*)
                }
            )*
        }
    };
}

macro_rules! kernels {
    ($($(#[$doc:meta])* fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {
        level_module!(portable, inline, false,
            $(fn $name($($arg: $ty),*) $(-> $ret)?;)*);
        #[cfg(target_arch = "x86_64")]
        level_module!(sse42, target_feature(enable = "sse4.2,popcnt"), false,
            $(fn $name($($arg: $ty),*) $(-> $ret)?;)*);
        #[cfg(target_arch = "x86_64")]
        level_module!(avx, target_feature(enable = "avx,popcnt"), false,
            $(fn $name($($arg: $ty),*) $(-> $ret)?;)*);
        #[cfg(target_arch = "x86_64")]
        level_module!(avx2, target_feature(enable = "avx2,fma,bmi2,popcnt"), true,
            $(fn $name($($arg: $ty),*) $(-> $ret)?;)*);
        #[cfg(target_arch = "x86_64")]
        level_module!(avx512, target_feature(enable = "avx512f,avx512bw,avx512dq,avx512vl,avx2,fma,bmi2,popcnt"), true,
            $(fn $name($($arg: $ty),*) $(-> $ret)?;)*);

        /// Table of kernel versions that this CPU can run.
        #[derive(Clone, Copy)]
        pub struct Kernels {
            $($name: (SimdLevel, unsafe fn($($ty),*) $(-> $ret)?),)*
        }

        impl Kernels {
            /// Uses one level for all kernels. Returns `None` if this CPU cannot run it.
            pub fn for_level(level: SimdLevel) -> Option<Self> {
                if !level.is_available() {
                    return None;
                }
                Some(match level {
                    #[cfg(target_arch = "x86_64")]
                    SimdLevel::Sse42 => Self { $($name: (level, sse42::$name),)* },
                    #[cfg(target_arch = "x86_64")]
                    SimdLevel::Avx => Self { $($name: (level, avx::$name),)* },
                    #[cfg(target_arch = "x86_64")]
                    SimdLevel::Avx2 => Self { $($name: (level, avx2::$name),)* },
                    #[cfg(target_arch = "x86_64")]
                    SimdLevel::Avx512 => Self { $($name: (level, avx512::$name),)* },
                    _ => Self { $($name: (level, portable::$name),)* },
                })
            }

            /// The selected level of each kernel.
            pub fn levels(&self) -> Vec<(&'static str, SimdLevel)> {
                vec![$((stringify!($name), self.$name.0),)*]
            }

            $(
                $(#[$doc])*
                #[inline]
                pub fn $name(&self, $($arg: $ty),*) $(-> $ret)? {
                    // SAFETY: only `for_level` makes these pointers, and it makes sure that the
                    // CPU has the necessary instructions.
                    unsafe { (self.$name.1)($($arg),*) }
                }
            )*
        }
    };
}

kernels! {
    /// Changes interleaved unsigned 8-bit I/Q samples to separate values from -1 to +1.
    fn convert_u8(input: &[u8], i: &mut [f32], q: &mut [f32]);

    /// Multiplies at most [`MIX_BLOCK`] samples by `start * table[n]`.
    fn mix(i: &mut [f32], q: &mut [f32], table: &[[f32; MIX_BLOCK]; 2], start: [f32; 2]);

    /// Adds the output of an FIR filter to `output`: the sum of `taps[k] * input[n + k]`.
    /// `input` has `taps.len() - 1` more samples than `output`.
    fn fir_add(taps: &[f32], input: &[f32], output: &mut [f32]);

    /// Divides a signal into its even and odd samples.
    fn split_pairs(input: &[f32], even: &mut [f32], odd: &mut [f32]);

    /// Puts together four signals of equal length: the first samples of all, then the second
    /// samples, and so on.
    fn join_quads(input: &[Vec<f32>; 4], output: &mut [f32]);

    /// Phase difference between adjacent samples, in radians, multiplied by `gain`.
    /// `i` and `q` have one more sample than `output`.
    fn discriminate(i: &[f32], q: &[f32], gain: f32, output: &mut [f32]);

    /// Magnitude of complex samples.
    fn magnitude(i: &[f32], q: &[f32], output: &mut [f32]);

    /// Minimum, maximum, sum and sum of squares.
    fn stats(input: &[f32]) -> Stats;

    /// Lowest and highest value of the curve through the samples. A parabola through three
    /// samples gives the value of a peak that is between two samples.
    fn curve_range(input: &[f32]) -> [f32; 2];
}

impl fmt::Debug for Kernels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.levels()).finish()
    }
}

/// Speed of one kernel with one instruction set.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub kernel: &'static str,
    pub level: SimdLevel,
    /// Input samples per second.
    pub rate: f64,
}

impl Kernels {
    /// Measures all available versions and selects the fastest version of each kernel.
    pub fn tuned() -> (Self, Vec<Timing>) {
        const N: usize = 4096;

        let bytes: Vec<u8> = (0..2 * N).map(|n| (n * 37 % 256) as u8).collect();
        let wave: Vec<f32> = (0..N + 1).map(|n| (n as f32 * 0.37).sin()).collect();
        let taps = vec![0.01; 80];
        let table = [[0.6; MIX_BLOCK], [0.8; MIX_BLOCK]];
        let mut a = vec![0.0; N];
        let mut b = vec![0.0; N];
        let quads = [0, 1, 2, 3].map(|_| vec![0.5; N / 4]);

        let candidates: Vec<Self> = SimdLevel::available().filter_map(Self::for_level).collect();
        let mut best = candidates[0];
        let mut timings = Vec::new();

        macro_rules! tune {
            ($kernel:ident, |$k:ident| $run:expr) => {{
                let mut fastest = 0.0;
                for $k in &candidates {
                    let rate = N as f64 / fastest_run(|| $run).as_secs_f64();
                    timings.push(Timing {
                        kernel: stringify!($kernel),
                        level: $k.$kernel.0,
                        rate,
                    });
                    if rate > fastest {
                        fastest = rate;
                        best.$kernel = $k.$kernel;
                    }
                }
            }};
        }

        tune!(convert_u8, |k| k.convert_u8(
            black_box(&bytes),
            &mut a,
            &mut b
        ));
        a.fill(0.5);
        b.fill(0.5);
        tune!(mix, |k| {
            for (i, q) in a.chunks_mut(MIX_BLOCK).zip(b.chunks_mut(MIX_BLOCK)) {
                k.mix(i, q, black_box(&table), [0.8, 0.6]);
            }
        });
        let filtered = N + 2 - taps.len();
        tune!(fir_add, |k| {
            a[..filtered].fill(0.0);
            k.fir_add(black_box(&taps), &wave, &mut a[..filtered]);
        });
        tune!(split_pairs, |k| k.split_pairs(
            black_box(&wave),
            &mut a[..N / 2],
            &mut b[..N / 2]
        ));
        tune!(join_quads, |k| k.join_quads(black_box(&quads), &mut a));
        tune!(discriminate, |k| k.discriminate(
            black_box(&wave),
            &wave,
            1.0,
            &mut a
        ));
        tune!(magnitude, |k| k.magnitude(
            black_box(&wave[1..]),
            &wave[1..],
            &mut a
        ));
        tune!(stats, |k| {
            black_box(k.stats(black_box(&wave)));
        });
        tune!(curve_range, |k| {
            black_box(k.curve_range(black_box(&wave)));
        });
        (best, timings)
    }
}

/// Shortest time of many runs. The shortest time has the least effect of other programs.
fn fastest_run(mut run: impl FnMut()) -> Duration {
    const TOTAL: Duration = Duration::from_millis(2);
    let start = Instant::now();
    let mut fastest = Duration::MAX;
    while start.elapsed() < TOTAL {
        let before = Instant::now();
        run();
        fastest = fastest.min(before.elapsed());
    }
    fastest.max(Duration::from_nanos(1))
}

/// The algorithms. `FMA` is true only for levels that have the fused multiply-add instruction.
/// Without that instruction, `mul_add` would be a slow function call.
mod generic {
    use super::{MIX_BLOCK, Stats};
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

    #[inline(always)]
    fn madd<const FMA: bool>(a: f32, b: f32, c: f32) -> f32 {
        if FMA { a.mul_add(b, c) } else { a * b + c }
    }

    #[inline(always)]
    pub fn convert_u8<const FMA: bool>(input: &[u8], i: &mut [f32], q: &mut [f32]) {
        const SCALE: f32 = 1.0 / 127.5;
        let (pairs, _) = input.as_chunks::<2>();
        assert!(pairs.len() == i.len() && pairs.len() == q.len());
        for ((pair, i), q) in pairs.iter().zip(i).zip(q) {
            *i = (f32::from(pair[0]) - 127.5) * SCALE;
            *q = (f32::from(pair[1]) - 127.5) * SCALE;
        }
    }

    #[inline(always)]
    pub fn mix<const FMA: bool>(
        i: &mut [f32],
        q: &mut [f32],
        table: &[[f32; MIX_BLOCK]; 2],
        start: [f32; 2],
    ) {
        assert!(i.len() == q.len() && i.len() <= MIX_BLOCK);
        let [cos, sin] = table;
        for (((i, q), &c), &s) in i.iter_mut().zip(q).zip(cos).zip(sin) {
            let re = madd::<FMA>(c, start[0], -(s * start[1]));
            let im = madd::<FMA>(c, start[1], s * start[0]);
            let (x, y) = (*i, *q);
            *i = madd::<FMA>(x, re, -(y * im));
            *q = madd::<FMA>(x, im, y * re);
        }
    }

    #[inline(always)]
    pub fn fir_add<const FMA: bool>(taps: &[f32], input: &[f32], output: &mut [f32]) {
        assert!(!taps.is_empty() && input.len() == output.len() + taps.len() - 1);
        // The CPUs with FMA need more parallel sums, because they start two operations in each
        // clock cycle. The older CPUs do not have sufficient registers for this.
        if FMA {
            fir_blocks::<FMA, 64>(taps, input, output);
        } else {
            fir_blocks::<FMA, 32>(taps, input, output);
        }
    }

    /// Calculates `LANES` adjacent outputs at the same time. Thus it is not necessary to add
    /// the elements of a vector register, which is slow.
    #[inline(always)]
    fn fir_blocks<const FMA: bool, const LANES: usize>(
        taps: &[f32],
        input: &[f32],
        output: &mut [f32],
    ) {
        let (blocks, rest) = output.as_chunks_mut::<LANES>();
        let done = blocks.len() * LANES;
        for (n, block) in blocks.iter_mut().enumerate() {
            let input = &input[n * LANES..][..LANES + taps.len() - 1];
            let mut sums = *block;
            for (window, &tap) in input.array_windows::<LANES>().zip(taps) {
                for (sum, &x) in sums.iter_mut().zip(window) {
                    *sum = madd::<FMA>(x, tap, *sum);
                }
            }
            *block = sums;
        }
        for (window, out) in input[done..].windows(taps.len()).zip(rest) {
            *out += window.iter().zip(taps).map(|(x, tap)| x * tap).sum::<f32>();
        }
    }

    #[inline(always)]
    pub fn split_pairs<const FMA: bool>(input: &[f32], even: &mut [f32], odd: &mut [f32]) {
        let (pairs, _) = input.as_chunks::<2>();
        assert!(pairs.len() == even.len() && pairs.len() == odd.len());
        for ((&[a, b], even), odd) in pairs.iter().zip(even).zip(odd) {
            *even = a;
            *odd = b;
        }
    }

    #[inline(always)]
    pub fn join_quads<const FMA: bool>(input: &[Vec<f32>; 4], output: &mut [f32]) {
        let (quads, _) = output.as_chunks_mut::<4>();
        let [a, b, c, d] = input.each_ref().map(|x| &x[..quads.len()]);
        for (n, quad) in quads.iter_mut().enumerate() {
            *quad = [a[n], b[n], c[n], d[n]];
        }
    }

    /// Four-quadrant arctangent without branches. The error is less than 3e-7 rad.
    /// The polynomial is the one of `atanf` in the Cephes library.
    #[inline(always)]
    fn atan2<const FMA: bool>(y: f32, x: f32) -> f32 {
        const TAN_PI_8: f32 = 0.414_213_57;
        let (ax, ay) = (x.abs(), y.abs());
        let swap = ay > ax;
        let (high, low) = if swap { (ay, ax) } else { (ax, ay) };
        let reduce = low > TAN_PI_8 * high;
        let numerator = if reduce { low - high } else { low };
        let denominator = if reduce { low + high } else { high };
        // An input of zero must give zero, not NaN.
        let t = numerator / (denominator + f32::MIN_POSITIVE);
        let z = t * t;
        let p = madd::<FMA>(8.053_744_5e-2, z, -1.387_768_6e-1);
        let p = madd::<FMA>(p, z, 1.997_771_1e-1);
        let p = madd::<FMA>(p, z, -3.333_295e-1);
        let angle = madd::<FMA>(p * z, t, t);
        let angle = if reduce { angle + FRAC_PI_4 } else { angle };
        let angle = if swap { FRAC_PI_2 - angle } else { angle };
        let angle = if x < 0.0 { PI - angle } else { angle };
        angle.copysign(y)
    }

    #[inline(always)]
    pub fn discriminate<const FMA: bool>(i: &[f32], q: &[f32], gain: f32, output: &mut [f32]) {
        let n = output.len();
        assert!(i.len() == n + 1 && q.len() == n + 1);
        let (i0, i1) = (&i[..n], &i[1..]);
        let (q0, q1) = (&q[..n], &q[1..]);
        for k in 0..n {
            let re = madd::<FMA>(i1[k], i0[k], q1[k] * q0[k]);
            let im = madd::<FMA>(q1[k], i0[k], -(i1[k] * q0[k]));
            output[k] = gain * atan2::<FMA>(im, re);
        }
    }

    #[inline(always)]
    pub fn magnitude<const FMA: bool>(i: &[f32], q: &[f32], output: &mut [f32]) {
        assert!(i.len() == output.len() && q.len() == output.len());
        for ((&i, &q), out) in i.iter().zip(q).zip(output) {
            *out = madd::<FMA>(i, i, q * q).sqrt();
        }
    }

    #[inline(always)]
    pub fn stats<const FMA: bool>(input: &[f32]) -> Stats {
        const LANES: usize = 16;
        let (blocks, rest) = input.as_chunks::<LANES>();
        let mut min = [f32::INFINITY; LANES];
        let mut max = [f32::NEG_INFINITY; LANES];
        let mut sum = [0.0f64; LANES];
        let mut squares = [0.0f64; LANES];
        let mut add = |n: usize, x: f32| {
            min[n] = if x < min[n] { x } else { min[n] };
            max[n] = if x > max[n] { x } else { max[n] };
            let x = f64::from(x);
            sum[n] += x;
            squares[n] += x * x;
        };
        for block in blocks {
            for (n, &x) in block.iter().enumerate() {
                add(n, x);
            }
        }
        for (n, &x) in rest.iter().enumerate() {
            add(n, x);
        }
        Stats {
            min: min.into_iter().fold(f32::INFINITY, f32::min),
            max: max.into_iter().fold(f32::NEG_INFINITY, f32::max),
            sum: sum.iter().sum(),
            sum_squares: squares.iter().sum(),
        }
    }

    /// Value of the highest point near `b`, for samples `a`, `b` and `c`.
    #[inline(always)]
    fn parabola_top(a: f32, b: f32, c: f32) -> f32 {
        let curvature = 2.0 * b - a - c;
        let is_top = (b >= a) & (b >= c) & (curvature > 0.0);
        let divisor = if is_top { 8.0 * curvature } else { 1.0 };
        let rise = (a - c) * (a - c) / divisor;
        if is_top { b + rise } else { b }
    }

    #[inline(always)]
    pub fn curve_range<const FMA: bool>(input: &[f32]) -> [f32; 2] {
        const LANES: usize = 16;
        let mut min = [f32::INFINITY; LANES];
        let mut max = [f32::NEG_INFINITY; LANES];
        let mut add = |n: usize, a: f32, b: f32, c: f32| {
            let (low, high) = (-parabola_top(-a, -b, -c), parabola_top(a, b, c));
            min[n] = if low < min[n] { low } else { min[n] };
            max[n] = if high > max[n] { high } else { max[n] };
        };
        // The first and the last sample have only one neighbour.
        for &x in input.first().into_iter().chain(input.last()) {
            add(0, x, x, x);
        }
        let count = input.len().saturating_sub(2);
        let blocks = count / LANES;
        for block in 0..blocks {
            let window: &[f32; LANES + 2] = input[block * LANES..].first_chunk().unwrap();
            for n in 0..LANES {
                add(n, window[n], window[n + 1], window[n + 2]);
            }
        }
        for window in input[(blocks * LANES).min(input.len())..].windows(3) {
            add(0, window[0], window[1], window[2]);
        }
        [
            min.into_iter().fold(f32::INFINITY, f32::min),
            max.into_iter().fold(f32::NEG_INFINITY, f32::max),
        ]
    }
}
