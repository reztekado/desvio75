//! Stereo decoder for listening. The bandwidth and the channels have no effect on the measurements.

use crate::BlockSignals;
use crate::stereo::{Deemphasis, StereoDecoder};
use mpx_dsp::Kernels;
use mpx_dsp::fir::Fir;
use serde::{Deserialize, Serialize};

/// Signals for the left and the right loudspeaker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorChannels {
    #[default]
    Stereo,
    Swapped,
    /// (L+R)/2 on both sides.
    Sum,
    /// (L-R)/2 on both sides.
    Difference,
    /// The 38 kHz signal with a phase error of 90° on both sides. If the phase of the station is
    /// correct, there is no sound. The idea comes from the program sdr-j-fm.
    PhaseTest,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorConfig {
    pub channels: MonitorChannels,
    /// End of the flat range in Hz, up to [`Self::FULL_BANDWIDTH`].
    pub low_pass: f64,
    pub deemphasis: Deemphasis,
}

impl MonitorConfig {
    /// Without a low-pass filter, this is the limit of an output with 48 kHz.
    pub const FULL_BANDWIDTH: f64 = 22e3;
    /// From the end of the flat range to the full attenuation. With 17.5 kHz, the pilot is silent.
    const TRANSITION: f64 = 1.5e3;
}

pub struct Monitor {
    channels: MonitorChannels,
    decoder: StereoDecoder,
    deemphasis: [Fir; 2],
    decoded: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    /// Time of the first block. The decoder itself starts at zero.
    start: Option<f64>,
}

impl Monitor {
    pub fn new(kernels: Kernels, config: MonitorConfig) -> Self {
        let (pass, stop) = (config.low_pass, config.low_pass + MonitorConfig::TRANSITION);
        let decoder = StereoDecoder::new(kernels, pass, stop);
        let taps = config.deemphasis.taps(decoder.rate(), pass);
        Self {
            channels: config.channels,
            decoder,
            deemphasis: [0, 1].map(|_| Fir::new(kernels, &taps)),
            decoded: Default::default(),
            output: Default::default(),
            start: None,
        }
    }

    /// Gives the signals of the left and the right loudspeaker in Hz, at [`Self::rate`].
    pub fn process(&mut self, block: &BlockSignals) -> [&[f32]; 2] {
        let start = *self.start.get_or_insert(block.time);
        let [left, right] = &mut self.decoded;
        left.clear();
        right.clear();
        let channels = self.channels;
        self.decoder
            .process(block.mpx, block.pilot, start, |sum, difference, test| {
                let (l, r) = (sum + difference, sum - difference);
                let (first, second) = match channels {
                    MonitorChannels::Stereo => (l, r),
                    MonitorChannels::Swapped => (r, l),
                    MonitorChannels::Sum => (sum, sum),
                    MonitorChannels::Difference => (difference, difference),
                    MonitorChannels::PhaseTest => (test, test),
                    MonitorChannels::Left => (l, l),
                    MonitorChannels::Right => (r, r),
                };
                left.push(first as f32);
                right.push(second as f32);
            });
        for ((filter, input), output) in self
            .deemphasis
            .iter_mut()
            .zip(&self.decoded)
            .zip(&mut self.output)
        {
            filter.process(input, output);
        }
        self.output.each_ref().map(Vec::as_slice)
    }

    pub fn rate(&self) -> f64 {
        self.decoder.rate()
    }
}
