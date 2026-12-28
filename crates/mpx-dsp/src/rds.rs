//! Coding rules of RDS (IEC 62106) that the simulator and the receiver use.

use std::f64::consts::PI;

pub const BIT_RATE: f64 = 1187.5;
/// Bits in one block: 16 data bits and a checkword of 10 bits.
pub const BLOCK_BITS: u32 = 26;
/// Offset words of blocks A, B, C and D.
pub const OFFSETS: [u32; 4] = [0x0FC, 0x198, 0x168, 0x1B4];
/// Offset word of block C in groups of version B.
pub const OFFSET_C2: u32 = 0x350;

/// Generator polynomial x^10 + x^8 + x^7 + x^5 + x^4 + x^3 + 1.
const POLYNOMIAL: u32 = 0x5B9;

/// Remainder of the division of a block by the generator polynomial. For a block without
/// errors, this is the offset word.
pub fn syndrome(mut block: u32) -> u32 {
    for shift in (0..BLOCK_BITS - 10).rev() {
        if (block >> (shift + 10)) & 1 == 1 {
            block ^= POLYNOMIAL << shift;
        }
    }
    block
}

/// Adds the checkword to 16 data bits.
pub fn encode_block(data: u16, offset: u32) -> u32 {
    let shifted = u32::from(data) << 10;
    shifted | (syndrome(shifted) ^ offset)
}

/// Shape of one biphase symbol. `t` is in bits from the center of the symbol.
///
/// The standard uses two pulses of opposite polarity with a distance of half a bit, and the
/// filter cos(pi f T / 4) up to the frequency 2 / T.
pub fn symbol_shape(t: f64) -> f64 {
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
        for offset in OFFSETS.into_iter().chain([OFFSET_C2]) {
            for data in [0, 1, 0x1234, 0xFFFF] {
                let block = encode_block(data, offset);
                assert_eq!(block >> 10, u32::from(data));
                assert_eq!(syndrome(block), offset);
            }
        }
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
