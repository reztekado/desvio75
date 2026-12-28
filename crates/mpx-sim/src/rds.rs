//! RDS data groups and the RDS data signal of IEC 62106.

use std::f64::consts::PI;

pub const BIT_RATE: f64 = 1187.5;
/// Generator polynomial x^10 + x^8 + x^7 + x^5 + x^4 + x^3 + 1.
const POLYNOMIAL: u32 = 0x5B9;
/// Offset words of blocks A, B, C and D.
const OFFSETS: [u32; 4] = [0x0FC, 0x198, 0x168, 0x1B4];

/// Contents of the RDS signal.
#[derive(Clone, Copy, Debug)]
pub struct Program {
    pub pi: u16,
    /// Station name, at most 8 characters.
    pub ps: &'static str,
    /// RadioText, at most 64 characters.
    pub radio_text: &'static str,
    /// Program type, from 0 to 31.
    pub pty: u8,
    pub tp: bool,
    pub ta: bool,
    pub music: bool,
}

impl Default for Program {
    fn default() -> Self {
        Self {
            pi: 0x8FFF,
            ps: "MPX SIM",
            radio_text: "MPX analyzer test signal",
            pty: 10,
            tp: true,
            ta: false,
            music: true,
        }
    }
}

impl Program {
    /// One full sequence of groups: the station name (0A) and the RadioText (2A).
    pub fn groups(&self) -> Vec<[u16; 4]> {
        assert!(self.ps.is_ascii() && self.ps.len() <= 8);
        assert!(self.radio_text.is_ascii() && self.radio_text.len() <= 64);
        let ps = format!("{:<8}", self.ps);
        // A carriage return shows the end of a text of less than 64 characters.
        let mut text = self.radio_text.to_owned();
        if text.len() < 64 {
            text.push('\r');
        }
        let text = format!("{text:<width$}", width = text.len().next_multiple_of(4));

        let pair = |chars: &[u8]| u16::from_be_bytes([chars[0], chars[1]]);
        let common = u16::from(self.tp) << 10 | u16::from(self.pty & 31) << 5;
        let name = ps
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .zip(0u16..)
            .map(|(c, n)| {
                // Decoder identification bits are sent in the order d3 to d0. Only d0 (stereo) is 1.
                let stereo = u16::from(n == 3) << 2;
                let flags = u16::from(self.ta) << 4 | u16::from(self.music) << 3 | stereo;
                // 0xE0CD: no alternative frequencies.
                [self.pi, common | flags | n, 0xE0CD, pair(c)]
            });
        let text = text
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(0u16..)
            .map(|(c, n)| [self.pi, 0x2000 | common | n, pair(&c[..2]), pair(&c[2..])]);
        name.chain(text).collect()
    }
}

/// Remainder of the division by the generator polynomial.
fn remainder(mut value: u32, bits: u32) -> u32 {
    for shift in (0..bits - 10).rev() {
        if value >> (shift + 10) & 1 == 1 {
            value ^= POLYNOMIAL << shift;
        }
    }
    value
}

/// The 104 bits of a group, with checkwords. The first sent bit is first.
pub fn encode_group(group: [u16; 4]) -> impl Iterator<Item = bool> {
    group.into_iter().zip(OFFSETS).flat_map(|(data, offset)| {
        let shifted = u32::from(data) << 10;
        let block = shifted | (remainder(shifted, 26) ^ offset);
        (0..26).rev().map(move |bit| block >> bit & 1 == 1)
    })
}

/// Repeats the program data as a shaped biphase signal with a peak value of 1.
#[derive(Clone, Debug)]
pub struct DataSignal {
    /// One period of the signal.
    samples: Vec<f64>,
    /// Samples for each step of the output.
    step: f64,
    position: f64,
}

/// Samples per data bit in the stored signal.
const OVERSAMPLING: usize = 128;
/// The symbol shape is calculated for this number of bits before and after its center.
const SPAN: usize = 16;

impl DataSignal {
    pub fn new(program: &Program, rate: f64) -> Self {
        let bits: Vec<bool> = program
            .groups()
            .into_iter()
            .flat_map(encode_group)
            .collect();
        // Differential coding. If the number of ones is odd, the second repetition is inverted.
        // Thus two repetitions always make a full period.
        let mut level = false;
        let symbols: Vec<f64> = bits
            .iter()
            .chain(&bits)
            .map(|&bit| {
                level ^= bit;
                if level { 1.0 } else { -1.0 }
            })
            .collect();

        let half = SPAN * OVERSAMPLING;
        let shape: Vec<f64> = (0..=2 * half)
            .map(|n| symbol_shape((n as f64 - half as f64) / OVERSAMPLING as f64))
            .collect();
        let len = symbols.len() * OVERSAMPLING;
        let mut samples = vec![0.0; len];
        for (n, symbol) in symbols.iter().enumerate() {
            for (k, value) in shape.iter().enumerate() {
                samples[(n * OVERSAMPLING + len + k - half) % len] += symbol * value;
            }
        }
        let peak = samples.iter().fold(0.0, |max: f64, x| max.max(x.abs()));
        samples.iter_mut().for_each(|x| *x /= peak);
        Self {
            samples,
            step: BIT_RATE * OVERSAMPLING as f64 / rate,
            position: 0.0,
        }
    }

    /// Ratio of the peak value to the RMS value.
    pub fn crest_factor(&self) -> f64 {
        let power: f64 = self.samples.iter().map(|x| x * x).sum();
        (self.samples.len() as f64 / power).sqrt()
    }

    pub fn next_value(&mut self) -> f64 {
        let len = self.samples.len();
        let index = self.position as usize;
        let t = self.position - index as f64;
        let at = |n: usize| self.samples[(index + n) % len];
        let (a, b, c, d) = (at(len - 1), at(0), at(1), at(2));
        self.position += self.step;
        if self.position >= len as f64 {
            self.position -= len as f64;
        }
        // Cubic interpolation. The error is less than 1e-5, because the signal has no
        // components above 2.4 kHz.
        let (u, v, w) = (t + 1.0, t - 1.0, t - 2.0);
        -t * v * w / 6.0 * a + u * v * w / 2.0 * b - u * t * w / 2.0 * c + u * t * v / 6.0 * d
    }
}

/// Shape of one biphase symbol. `t` is in bits from the center of the symbol.
///
/// The standard uses two pulses of opposite polarity with a distance of half a bit, and the
/// filter cos(pi f T / 4) up to the frequency 2 / T.
fn symbol_shape(t: f64) -> f64 {
    pulse(t + 0.25) - pulse(t - 0.25)
}

/// Inverse Fourier transform of the filter, for T = 1.
fn pulse(t: f64) -> f64 {
    let (a, b) = (PI / 4.0, 2.0 * PI * t);
    let denominator = a * a - b * b;
    if denominator.abs() < 1e-9 {
        // The limit at t = 1/8 and t = -1/8.
        return 2.0;
    }
    2.0 * a * (2.0 * b).cos() / denominator
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkwords_give_the_offset_words() {
        for group in Program::default().groups() {
            let bits: Vec<bool> = encode_group(group).collect();
            for ((block, offset), data) in bits.chunks(26).zip(OFFSETS).zip(group) {
                let value = block.iter().fold(0, |v, &bit| v << 1 | u32::from(bit));
                assert_eq!(value >> 10, u32::from(data));
                assert_eq!(remainder(value, 26), offset);
            }
        }
    }

    #[test]
    fn groups_contain_the_texts() {
        let groups = Program::default().groups();
        let text = |kind: u16, blocks: std::ops::Range<usize>| -> String {
            groups
                .iter()
                .filter(|g| g[1] >> 12 == kind)
                .flat_map(|g| g[blocks.clone()].iter().flat_map(|b| b.to_be_bytes()))
                .map(char::from)
                .collect()
        };
        assert_eq!(text(0, 3..4), "MPX SIM ");
        assert_eq!(text(2, 2..4).trim_end(), "MPX analyzer test signal");
    }

    #[test]
    fn pulse_is_the_transform_of_the_filter() {
        for t in [0.0, 0.05, 0.125, 0.3, 1.7] {
            let steps = 100_000;
            let df = 4.0 / f64::from(steps);
            let sum: f64 = (0..steps)
                .map(|n| -2.0 + (f64::from(n) + 0.5) * df)
                .map(|f| (PI * f / 4.0).cos() * (2.0 * PI * f * t).cos() * df)
                .sum();
            assert!((pulse(t) - sum).abs() < 1e-6, "t = {t}: {} {sum}", pulse(t));
        }
    }
}
