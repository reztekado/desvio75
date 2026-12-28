//! Real frequency of the Rafael Micro tuners (R820T, R820T2 and R828D).
//!
//! The tuner can set its oscillator only in steps, and the driver does not report the real
//! frequency. This module repeats the calculation of `r82xx_set_pll` in the driver.

/// Nominal frequency of the crystal in Hz.
const CRYSTAL: u64 = 28_800_000;
/// Intermediate frequency that the driver selects for the sample rate [`SAMPLE_RATE`].
const INTERMEDIATE_FREQUENCY: u32 = 1_815_000;
/// The calculation is valid only for this sample rate, because the driver selects the
/// intermediate frequency by the sample rate.
pub const SAMPLE_RATE: u32 = 2_400_000;

/// Real center frequency in Hz after the driver received the setting `frequency`. A clock error is
/// not included.
pub fn real_center(frequency: u32) -> f64 {
    let oscillator = u64::from(frequency + INTERMEDIATE_FREQUENCY);
    let (vco_min, vco_max) = (1_770_000, 3_540_000);
    let khz = (oscillator + 500) / 1000;
    let divider = [2u64, 4, 8, 16, 32, 64]
        .into_iter()
        .find(|divider| (vco_min..vco_max).contains(&(khz * divider)))
        .unwrap_or(128);

    let step = 2 * CRYSTAL;
    let vco = oscillator * divider;
    let integer = vco / step;
    // The driver uses full kilohertz, thus it loses a part of the frequency.
    let mut rest = (vco % step) / 1000;
    let mut fraction = 0;
    for bit in 1..=15 {
        let weight = (step / 1000) >> bit;
        if rest > 1 && rest > weight {
            fraction += 65_536 >> bit;
            rest -= weight;
        }
    }
    let oscillator = step as f64 * (integer as f64 + fraction as f64 / 65_536.0) / divider as f64;

    // The second mixer in the RTL2832U also has steps.
    const MIXER_STEPS: f64 = 4_194_304.0;
    let crystal = CRYSTAL as f64;
    let mixer = (f64::from(INTERMEDIATE_FREQUENCY) * MIXER_STEPS / crystal).trunc();
    oscillator - mixer * crystal / MIXER_STEPS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agrees_with_two_measurements_of_one_station() {
        // The same station with an RTL-SDR Blog V3: the settings of the driver, and the measured
        // offsets from the expected position.
        let (first, second) = ((104_200_000, 213.8), (104_200_208, 39.7));
        let change = real_center(first.0) - real_center(second.0);
        // The clock changed by less than 0.15 ppm between the measurements.
        assert!((change - (second.1 - first.1)).abs() < 15.0, "{change}");
        // Without the calculation, the change would be -208 Hz.
        assert!((change + 164.795).abs() < 0.001, "{change}");
    }

    /// The values come from a separate program that repeats the C code of the driver.
    #[test]
    fn agrees_with_the_driver_code() {
        for (setting, real) in [
            (104_200_000, 104_199_993.896),
            (88_000_123, 88_000_103.760),
            (107_700_007, 107_699_963.379),
            (791_000_000, 791_000_189.209),
            (912_472_985, 912_471_624.756),
        ] {
            assert!((real_center(setting) - real).abs() < 0.001, "{setting}");
        }
    }

    #[test]
    fn errors_are_small_in_all_bands() {
        for (range, limit) in [
            (65_000_000..108_000_000, 120.0),
            (758_000_000..960_000_000, 1500.0),
        ] {
            for frequency in range.step_by(12_345) {
                let error = real_center(frequency) - f64::from(frequency);
                assert!(error.abs() < limit, "{frequency}: {error}");
            }
        }
    }
}
