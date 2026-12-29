//! Base stations of mobile networks. They have a very accurate frequency.

use crate::noise::Random;
use mpx_dsp::mobile::{
    GSM_BIT_RATE, GSM_TONE, LTE_PREFIX, LTE_ROOTS, LTE_SLOT, LTE_SPACING, lte_sync,
};
use rustfft::num_complex::Complex64;
use rustfft::{Fft, FftPlanner};
use std::f64::consts::TAU;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    /// Carrier with the control channel.
    Gsm,
    /// `cell` from 0 to 2 selects the synchronization signal.
    Lte { cell: usize },
}

/// Signal of one base station.
pub struct BaseStation {
    signal: Signal,
    amplitude: f64,
    /// Turns of the carrier, and their change in one sample.
    phase: f64,
    step: f64,
    /// Time in seconds, and its change in one sample.
    time: f64,
    period: f64,
}

impl BaseStation {
    /// `carrier_offset` and `sample_rate` are in Hz.
    pub fn new(
        network: Network,
        carrier_offset: f64,
        level_dbfs: f64,
        sample_rate: f64,
        seed: u64,
    ) -> Self {
        let mut random = Random::new(seed);
        // Each base station starts at a different time.
        let time = (random.next_u64() % 10_000) as f64 * 1e-6;
        Self {
            signal: match network {
                Network::Gsm => Signal::Gsm(Gsm::new(random)),
                Network::Lte { cell } => Signal::Lte(Box::new(Lte::new(LTE_ROOTS[cell], random))),
            },
            amplitude: 10f64.powf(level_dbfs / 20.0),
            phase: 0.0,
            step: carrier_offset / sample_rate,
            time,
            period: 1.0 / sample_rate,
        }
    }

    pub fn next_sample(&mut self) -> [f64; 2] {
        let value = match &mut self.signal {
            Signal::Gsm(gsm) => gsm.value(self.time, self.period),
            Signal::Lte(lte) => lte.value(self.time),
        };
        self.time += self.period;
        self.phase = (self.phase + self.step).fract();
        let sample = value * Complex64::from_polar(self.amplitude, TAU * self.phase);
        [sample.re, sample.im]
    }
}

enum Signal {
    Gsm(Gsm),
    Lte(Box<Lte>),
}

/// Bits with a constant amplitude: each bit turns the phase by a quarter.
struct Gsm {
    random: Random,
    bit: u64,
    frequency: f64,
    turns: f64,
}

impl Gsm {
    fn new(random: Random) -> Self {
        Self {
            random,
            bit: u64::MAX,
            frequency: 0.0,
            turns: 0.0,
        }
    }

    fn value(&mut self, time: f64, period: f64) -> Complex64 {
        let bit = (time * GSM_BIT_RATE) as u64;
        if bit != self.bit {
            self.bit = bit;
            let slot = bit * 4 / 625;
            let frame = slot / 8 % 51;
            let is_correction_burst =
                slot.is_multiple_of(8) && frame.is_multiple_of(10) && frame < 50;
            let is_up = is_correction_burst || self.random.next_u64() & 1 == 0;
            self.frequency = if is_up { GSM_TONE } else { -GSM_TONE };
        }
        self.turns = (self.turns + self.frequency * period).fract();
        Complex64::from_polar(1.0, TAU * self.turns)
    }
}

/// Symbols with 144 subcarriers around the center of the channel.
struct Lte {
    random: Random,
    fft: Arc<dyn Fft<f64>>,
    root: u32,
    symbol: Option<u64>,
    /// One period of the active symbol.
    wave: Vec<Complex64>,
}

impl Lte {
    const LEN: usize = 2048;
    const RATE: f64 = LTE_SPACING * Self::LEN as f64;
    const SYMBOLS: u64 = 7;
    /// The larger numbers are outside the range of the receiver.
    const HIGHEST: i32 = 72;

    fn new(root: u32, random: Random) -> Self {
        Self {
            random,
            fft: FftPlanner::new().plan_fft_inverse(Self::LEN),
            root,
            symbol: None,
            wave: vec![Complex64::default(); Self::LEN],
        }
    }

    fn value(&mut self, time: f64) -> Complex64 {
        const LENGTH: f64 = 1.0 / LTE_SPACING + LTE_PREFIX;
        let slot = (time / LTE_SLOT) as u64;
        // Time to the end of the slot. All symbols but the first one have the same length.
        let rest = (slot + 1) as f64 * LTE_SLOT - time;
        let from_end = ((rest / LENGTH) as u64).min(Self::SYMBOLS - 1);
        let symbol = slot * Self::SYMBOLS + Self::SYMBOLS - 1 - from_end;
        if self.symbol != Some(symbol) {
            self.symbol = Some(symbol);
            self.modulate(symbol);
        }
        let start = 1.0 / LTE_SPACING - (rest - from_end as f64 * LENGTH);
        let position = (start * Self::RATE).rem_euclid(Self::LEN as f64);
        let index = position as usize;
        let part = position - index as f64;
        let value = |n: usize| self.wave[n % Self::LEN];
        value(index) * (1.0 - part) + value(index + 1) * part
    }

    fn modulate(&mut self, symbol: u64) {
        let bin = |k: i32| k.rem_euclid(Self::LEN as i32) as usize;
        let count = f64::from(2 * Self::HIGHEST);
        let scale = 1.0 / count.sqrt();
        self.wave.fill(Complex64::default());
        for k in (-Self::HIGHEST..=Self::HIGHEST).filter(|&k| k != 0) {
            let bits = self.random.next_u64();
            let phase = TAU * ((bits % 4) as f64 / 4.0 + 0.125);
            self.wave[bin(k)] = Complex64::from_polar(scale, phase);
        }
        let half_frame = 10 * Self::SYMBOLS;
        if symbol % half_frame == Self::SYMBOLS - 1 {
            // The subcarriers next to the synchronization signal are empty.
            for k in -36..=36 {
                self.wave[bin(k)] = Complex64::default();
            }
            for (k, value) in lte_sync(self.root) {
                self.wave[bin(k)] = value * scale;
            }
        }
        self.fft.process(&mut self.wave);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_is_correct() {
        for network in [Network::Gsm, Network::Lte { cell: 1 }] {
            let mut station = BaseStation::new(network, 100e3, -20.0, 2.4e6, 1);
            let samples = std::iter::repeat_with(|| station.next_sample()).take(240_000);
            let power = samples.map(|[i, q]| i * i + q * q).sum::<f64>() / 240_000.0;
            let level = 10.0 * power.log10();
            assert!((level + 20.0).abs() < 0.2, "{network:?}: {level}");
        }
    }

    /// The end of each symbol is also before its start.
    #[test]
    fn lte_symbols_have_a_prefix() {
        let mut lte = Lte::new(25, Random::new(1));
        let time = 3.0 * LTE_SLOT - 1.0 / LTE_SPACING - 2e-6;
        let before = lte.value(time);
        let end = lte.value(time + 1.0 / LTE_SPACING);
        assert!((before - end).norm() < 1e-6);
    }
}
