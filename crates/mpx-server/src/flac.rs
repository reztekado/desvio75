//! Encoder for FLAC frames (RFC 9639) with 48 kHz, two channels and 16 bits.
//!
//! It uses only the fixed predictors. The files of a full encoder are some percent smaller.

const SAMPLE_BITS: u32 = 16;
/// Each channel has 2^3 parts, and each part has its own Rice parameter.
const PARTITION_ORDER: u32 = 3;
const MAX_ORDER: usize = 4;

#[derive(Default)]
pub struct FlacEncoder {
    /// Number of the next frame.
    number: u64,
}

/// Collects bits, with the highest bit first.
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    /// Bits that do not fill a byte.
    rest: u64,
    count: u32,
}

/// One channel, ready to write.
struct Subframe {
    samples: Vec<i32>,
    sample_bits: u32,
    order: usize,
    residual: Vec<i32>,
    parameters: Vec<u32>,
    /// Approximate length in bits.
    size: u64,
}

impl BitWriter {
    /// Adds the lowest `count` bits of a value. `count` is 32 at most.
    fn put(&mut self, value: u32, count: u32) {
        let mask = (1u64 << count) - 1;
        self.rest = (self.rest << count) | (u64::from(value) & mask);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            self.bytes.push((self.rest >> self.count) as u8);
        }
    }

    fn put_signed(&mut self, value: i32, count: u32) {
        self.put(value as u32, count);
    }

    fn put_rice(&mut self, value: i32, parameter: u32) {
        let folded = fold(value);
        let mut zeros = folded >> parameter;
        while zeros > 31 {
            self.put(0, 31);
            zeros -= 31;
        }
        self.put(1, zeros + 1);
        self.put(folded, parameter);
    }

    fn fill_byte(&mut self) {
        if self.count > 0 {
            self.put(0, 8 - self.count);
        }
    }
}

/// Changes 0, -1, 1, -2, 2… to 0, 1, 2, 3, 4…
fn fold(value: i32) -> u32 {
    ((value << 1) ^ (value >> 31)) as u32
}

fn crc(bytes: &[u8], polynomial: u16, bits: u32) -> u16 {
    let top = 1u16 << (bits - 1);
    let mask = u16::MAX >> (16 - bits);
    bytes.iter().fold(0, |start, &byte| {
        let start = start ^ (u16::from(byte) << (bits - 8));
        (0..8).fold(start, |crc, _| {
            let next = if crc & top == 0 { 0 } else { polynomial };
            ((crc << 1) ^ next) & mask
        })
    })
}

impl Subframe {
    fn new(samples: Vec<i32>, sample_bits: u32) -> Self {
        // Each predictor is the difference of the values of the predictor before it.
        let mut residual = samples.clone();
        let mut best: Option<(u64, usize, Vec<i32>)> = None;
        for order in 0..=MAX_ORDER {
            if order > 0 {
                residual = residual.windows(2).map(|w| w[1] - w[0]).collect();
            }
            // All predictors use the same samples for the comparison.
            let compared = &residual[MAX_ORDER - order..];
            let sum = compared.iter().map(|x| u64::from(x.unsigned_abs())).sum();
            if best.as_ref().is_none_or(|(lowest, ..)| sum < *lowest) {
                best = Some((sum, order, residual.clone()));
            }
        }
        let (_, order, residual) = best.unwrap_or_default();
        let mut frame = Self {
            samples,
            sample_bits,
            order,
            residual,
            parameters: Vec::new(),
            size: (order as u32 * sample_bits).into(),
        };
        let (parameters, sizes): (Vec<_>, Vec<_>) = frame.parts().map(best_parameter).unzip();
        frame.parameters = parameters;
        frame.size += sizes.iter().sum::<u64>();
        frame
    }

    /// The first part is shorter, because the predictor needs the first samples.
    fn parts(&self) -> impl Iterator<Item = &[i32]> {
        let length = self.samples.len() >> PARTITION_ORDER;
        let (first, others) = self.residual.split_at(length - self.order);
        std::iter::once(first).chain(others.chunks(length))
    }

    fn write(&self, bits: &mut BitWriter) {
        const FIXED: u32 = 0b1000;
        bits.put((FIXED | self.order as u32) << 1, 8);
        for &sample in &self.samples[..self.order] {
            bits.put_signed(sample, self.sample_bits);
        }
        // Rice parameters with 4 bits.
        bits.put(0, 2);
        bits.put(PARTITION_ORDER, 4);
        for (part, &parameter) in self.parts().zip(&self.parameters) {
            bits.put(parameter, 4);
            for &value in part {
                bits.put_rice(value, parameter);
            }
        }
    }
}

/// Rice parameter with the shortest result, and the length in bits.
fn best_parameter(values: &[i32]) -> (u32, u64) {
    /// The value 15 has a different function.
    const MAX_PARAMETER: u32 = 14;
    let size = |parameter: u32| {
        let zeros: u64 = values
            .iter()
            .map(|&x| u64::from(fold(x) >> parameter))
            .sum();
        zeros + values.len() as u64 * u64::from(parameter + 1)
    };
    (0..=MAX_PARAMETER)
        .map(|parameter| (parameter, size(parameter)))
        .min_by_key(|&(_, size)| size)
        .unwrap_or_default()
}

impl FlacEncoder {
    /// Adds one frame to `output`. The number of samples must be the same for all frames, and a
    /// multiple of 8.
    pub fn encode(&mut self, samples: &[[i32; 2]], output: &mut Vec<u8>) {
        const LEFT_RIGHT: u32 = 0b0001;
        const LEFT_SIDE: u32 = 0b1000;
        const MID_SIDE: u32 = 0b1010;
        let channel = |bits: u32, value: fn(&[i32; 2]) -> i32| {
            Subframe::new(samples.iter().map(value).collect(), bits)
        };
        let left = channel(SAMPLE_BITS, |[l, _]| *l);
        let right = channel(SAMPLE_BITS, |[_, r]| *r);
        let mid = channel(SAMPLE_BITS, |[l, r]| (l + r) >> 1);
        let side = channel(SAMPLE_BITS + 1, |[l, r]| l - r);
        let pairs = [
            (LEFT_RIGHT, &left, &right),
            (LEFT_SIDE, &left, &side),
            (MID_SIDE, &mid, &side),
        ];
        let [first, others @ ..] = pairs;
        let (assignment, first, second) = others.into_iter().fold(first, |best, pair| {
            let size = |(_, a, b): &(u32, &Subframe, &Subframe)| a.size + b.size;
            if size(&pair) < size(&best) {
                pair
            } else {
                best
            }
        });

        let mut bits = BitWriter::default();
        // Synchronization, and a constant number of samples.
        bits.put(0xFFF8, 16);
        // The number of samples has 16 bits, and the sample rate is 48 kHz.
        bits.put(0b0111_1010, 8);
        bits.put(assignment, 4);
        // 16 bits.
        bits.put(0b1000, 4);
        put_number(&mut bits, self.number);
        bits.put(samples.len() as u32 - 1, 16);
        let check = crc(&bits.bytes, 0x07, 8);
        bits.put(check.into(), 8);
        first.write(&mut bits);
        second.write(&mut bits);
        bits.fill_byte();
        let check = crc(&bits.bytes, 0x8005, 16);
        bits.put(check.into(), 16);
        output.extend(bits.bytes);
        self.number += 1;
    }
}

/// Writes a number with the method of UTF-8, which RFC 9639 extends to 36 bits.
fn put_number(bits: &mut BitWriter, number: u64) {
    if number < 0x80 {
        bits.put(number as u32, 8);
        return;
    }
    // With n additional bytes, there are 6n bits in them and 6 - n bits in the first byte.
    let additional = (1..=6).find(|n| number < 1 << (6 * n + 6 - n)).unwrap_or(6);
    let mark = 0xFF00 >> (additional + 1) & 0xFF;
    bits.put(mark | (number >> (6 * additional)) as u32, 8);
    for n in (0..additional).rev() {
        bits.put(0x80 | (number >> (6 * n)) as u32 & 0x3F, 8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const LENGTH: usize = 1920;

    /// Encodes, and compares the result of a different decoder.
    fn check(name: &str, first_number: u64, sample: impl Fn(usize) -> [i32; 2]) {
        let samples: Vec<[i32; 2]> = (0..5 * LENGTH).map(sample).collect();
        let mut encoder = FlacEncoder {
            number: first_number,
        };
        let mut file = b"fLaC\x80\0\0\x22".to_vec();
        file.extend([
            0x07, 0x80, 0x07, 0x80, 0, 0, 0, 0, 0, 0, 0x0B, 0xB8, 0x02, 0xF0,
        ]);
        file.extend([0; 20]);
        let header = file.len();
        for frame in samples.chunks(LENGTH) {
            encoder.encode(frame, &mut file);
        }
        println!("{name}: {} of {}", file.len() - header, 4 * samples.len());
        let mut reader = claxon::FlacReader::new(Cursor::new(file)).unwrap();
        let decoded: Vec<i32> = reader.samples().map(Result::unwrap).collect();
        assert!(decoded == samples.as_flattened(), "{name}");
    }

    #[test]
    fn a_different_decoder_gives_the_same_samples() {
        let tone = |n: usize, hz: f64, level: f64| {
            (level * (n as f64 * hz * std::f64::consts::TAU / 48e3).sin()).round() as i32
        };
        // A simple generator of noise.
        let noise = |n: usize| (n as u32).wrapping_mul(2_654_435_761).rotate_left(13) as i16;
        check("silence", 0, |_| [0; 2]);
        check("tone", 125, |n| [tone(n, 1e3, 20e3), tone(n, 1e3, 19e3)]);
        check("two tones", 2045, |n| {
            [tone(n, 440.0, 3e4), tone(n, 5e3, 9e3)]
        });
        check("noise", 65_533, |n| {
            [noise(n).into(), noise(3 * n + 1).into()]
        });
        check("extreme", 2_097_150, |n| {
            let high = if n % 2 == 0 { 32767 } else { -32768 };
            [high, -1 - high]
        });
        check("steps", 0, |n| [if n % 700 < 9 { 32767 } else { 1 }, -5]);
    }
}
