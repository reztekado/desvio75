//! Live values and tests of the receiver and its USB connection.

use crate::display::{Frame, Stream};
use crate::settings::Settings;
use crate::source::TunerSource;
use mpx_dsp::Kernels;
use mpx_input::{
    ConnectionResult, ConnectionTest, Error, GainResult, GainTest, SignalMeter, SignalReport, Tuner,
};
use mpx_rtlsdr::LinkReport;
use mpx_scan::{
    BandScan, ClockResult, ClockSearch, HarmonicResult, HarmonicSearch, OffsetResult, OffsetSearch,
    ScanOptions, ScanPlan, ScanResult,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Points of the I/Q diagram in each frame.
const IQ_POINTS: usize = 1500;
/// Duration of one measurement in seconds.
const MEASURE_TIME: f64 = 1.0;

/// Measures while a display shows the results.
pub struct ReceiverMeter {
    signal: SignalMeter,
    /// Interleaved 8-bit samples of the last block.
    last_block: Vec<u8>,
    histogram: Vec<f32>,
    /// Time for the calculations, and duration of the signal.
    busy: f64,
    time: f64,
    report: Option<ReceiverReport>,
}

#[derive(Serialize)]
pub struct ReceiverReport {
    #[serde(flatten)]
    signal: SignalReport,
    /// Time for the calculations in percent of the time of the signal.
    load_percent: f64,
    /// `None` for a receiver without a USB connection.
    link: Option<LinkReport>,
}

impl ReceiverMeter {
    pub fn new(kernels: Kernels) -> Self {
        Self {
            signal: SignalMeter::new(kernels),
            last_block: Vec::new(),
            histogram: Vec::new(),
            busy: 0.0,
            time: 0.0,
            report: None,
        }
    }

    pub fn add(&mut self, bytes: &[u8]) {
        self.signal.add(bytes);
        self.last_block.clear();
        self.last_block.extend_from_slice(bytes);
    }

    pub fn add_time(&mut self, busy: Duration, signal: f64) {
        self.busy += busy.as_secs_f64();
        self.time += signal;
    }

    pub fn report(&self) -> Option<&ReceiverReport> {
        self.report.as_ref()
    }

    /// Makes a new report if the measurement is complete.
    ///
    /// The frame has the 256 values of the histogram, the number of delays, the delays of the USB
    /// blocks in ms, and the points of the I/Q diagram from -1 to 1.
    pub fn update(&mut self, station: f64, link: Option<LinkReport>) -> Option<Frame> {
        let delays = link
            .as_ref()
            .map_or(Vec::new(), |link| link.delays_ms.clone());
        if self.time >= MEASURE_TIME {
            if let Some(mut signal) = self.signal.take(station) {
                self.histogram = std::mem::take(&mut signal.histogram);
                self.report = Some(ReceiverReport {
                    signal,
                    load_percent: 100.0 * self.busy / self.time,
                    link,
                });
            }
            (self.busy, self.time) = (0.0, 0.0);
        }
        self.report.as_ref()?;
        let points = self.last_block.iter().take(2 * IQ_POINTS);
        let points = points.map(|&x| (f32::from(x) - 127.5) / 127.5);
        let values = self.histogram.iter().copied();
        Some(Frame::new(
            Stream::Receiver,
            values
                .chain([delays.len() as f32])
                .chain(delays)
                .chain(points),
        ))
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TestKind {
    Connection,
    Gains,
    Scan(ScanPlan),
    Harmonics,
    Offsets,
    Clock,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct TestResults {
    connection: Option<ConnectionResult>,
    gains: Option<GainResult>,
    pub scan: Option<ScanResult>,
    harmonics: Option<HarmonicResult>,
    offsets: Option<OffsetResult>,
    clock: Option<ClockResult>,
}

pub enum ReceiverTest {
    Connection(ConnectionTest),
    Gains(Box<GainTest>),
    Scan(Box<BandScan>),
    Harmonics(Box<HarmonicSearch>),
    Offsets(Box<OffsetSearch>),
    Clock(Box<ClockSearch>),
}

impl ReceiverTest {
    pub fn new(
        kind: TestKind,
        kernels: Kernels,
        source: &TunerSource,
        settings: &Settings,
    ) -> Result<Self, Error> {
        let station = source.carrier_offset;
        let correct_rtl_filter = settings.front_end().correct_rtl_filter;
        let gain = match settings.gain {
            Some(gain) => Some(source.nearest_gain(gain)?),
            None => None,
        };
        Ok(match kind {
            TestKind::Connection => Self::Connection(ConnectionTest::default()),
            TestKind::Gains => Self::Gains(Box::new(GainTest::new(kernels, station))),
            TestKind::Scan(plan) => {
                plan.check()?;
                let options = ScanOptions {
                    correct_rtl_filter,
                    clock_ppm: source.ppm(),
                    gain,
                    level: source.profile.level.clone(),
                    loss_db: settings.loss_db,
                };
                Self::Scan(Box::new(BandScan::new(kernels, plan, options)))
            }
            TestKind::Harmonics => {
                let frequency = settings.frequency_mhz * 1e6;
                let search = HarmonicSearch::new(kernels, frequency, correct_rtl_filter);
                Self::Harmonics(Box::new(search))
            }
            TestKind::Offsets => {
                let frequency = settings.frequency_mhz * 1e6;
                let search = OffsetSearch::new(kernels, frequency, settings.front_end(), gain);
                Self::Offsets(Box::new(search))
            }
            TestKind::Clock => Self::Clock(Box::new(ClockSearch::new(source.ppm()))),
        })
    }

    pub fn progress(&self) -> f64 {
        match self {
            Self::Connection(test) => test.progress(),
            Self::Gains(test) => test.progress(),
            Self::Scan(test) => test.progress(),
            Self::Harmonics(test) => test.progress(),
            Self::Offsets(test) => test.progress(),
            Self::Clock(test) => test.progress(),
        }
    }

    /// Does a small part of the test. Gives true at the end, and stores the result.
    pub fn advance(
        &mut self,
        tuner: &mut dyn Tuner,
        results: &mut TestResults,
    ) -> Result<bool, Error> {
        Ok(match self {
            Self::Connection(test) => test
                .advance(tuner)?
                .map(|result| results.connection = Some(result)),
            Self::Gains(test) => test
                .advance(tuner)?
                .map(|result| results.gains = Some(result)),
            // The display also shows the results before the end.
            Self::Scan(test) => {
                let is_complete = test.advance(tuner)?;
                results.scan = Some(test.result().clone());
                is_complete.then_some(())
            }
            Self::Harmonics(test) => {
                let is_complete = test.advance(tuner)?;
                results.harmonics = Some(test.result().clone());
                is_complete.then_some(())
            }
            Self::Offsets(test) => {
                let is_complete = test.advance(tuner)?;
                results.offsets = Some(test.result().clone());
                is_complete.then_some(())
            }
            Self::Clock(test) => {
                let is_complete = test.advance(tuner)?;
                results.clock = Some(test.result().clone());
                is_complete.then_some(())
            }
        }
        .is_some())
    }
}
