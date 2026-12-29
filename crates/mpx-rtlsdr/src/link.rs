//! Quality of the USB connection, from the arrival times of the blocks.

use crate::{BLOCK_LEN, SAMPLE_RATE, USB_BLOCKS};
use serde::Serialize;
use std::collections::VecDeque;
use std::time::Instant;

/// Duration of one block in seconds.
const BLOCK_TIME: f64 = BLOCK_LEN as f64 / 2.0 / SAMPLE_RATE as f64;
/// The first blocks do not arrive at regular times.
const START_BLOCKS: u64 = 2 * USB_BLOCKS as u64;
/// Blocks in the graph: approximately 10 s.
const GRAPH_BLOCKS: usize = 732;
/// The clock measurement needs this time in seconds.
const MIN_CLOCK_TIME: f64 = 10.0;

/// Compares the arrival times of the blocks with the nominal sample rate.
#[derive(Debug, Default)]
pub(crate) struct LinkMonitor {
    /// Number and time of the first and the last block.
    first: Option<(u64, Instant)>,
    last: Option<(u64, Instant)>,
    skipped: u64,
    fit: LineFit,
    delays: VecDeque<f32>,
    largest_delay: f64,
    most_waiting: u64,
}

/// Straight line through points that arrive one after the other.
#[derive(Debug, Default)]
struct LineFit {
    count: f64,
    x: f64,
    y: f64,
    xx: f64,
    xy: f64,
    yy: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LinkReport {
    /// Duration of this measurement.
    pub seconds: f64,
    /// Error of the sample clock, compared with the clock of the computer, and the uncertainty
    /// from the irregular arrival times.
    pub clock_ppm: Option<f64>,
    pub clock_uncertainty_ppm: f64,
    /// Standard deviation of the arrival times in ms.
    pub jitter_ms: f64,
    /// Longest additional time between two blocks in ms.
    pub largest_delay_ms: f64,
    /// Samples are lost after a longer delay in the USB driver, in ms.
    pub permitted_delay_ms: f64,
    /// Highest number of blocks that waited for the program, and the space for them.
    pub most_waiting: u64,
    pub space: u64,
    /// Blocks that were lost because the program was too slow.
    pub lost_blocks: u64,
    /// Additional time before each of the last blocks in ms.
    #[serde(skip)]
    pub delays_ms: Vec<f32>,
}

impl LineFit {
    fn add(&mut self, x: f64, y: f64) {
        self.count += 1.0;
        self.x += x;
        self.y += y;
        self.xx += x * x;
        self.xy += x * y;
        self.yy += y * y;
    }

    /// Slope of the line, its standard deviation, and the standard deviation of the points.
    fn result(&self) -> Option<(f64, f64, f64)> {
        if self.count < 3.0 {
            return None;
        }
        let xx = self.xx - self.x * self.x / self.count;
        let xy = self.xy - self.x * self.y / self.count;
        let yy = self.yy - self.y * self.y / self.count;
        let slope = xy / xx;
        let deviation = ((yy - slope * xy).max(0.0) / (self.count - 2.0)).sqrt();
        Some((slope, deviation / xx.sqrt(), deviation))
    }
}

impl LinkMonitor {
    /// `index` is the number of the block, and `waiting` is the number of blocks after it.
    pub fn add(&mut self, index: u64, arrival: Instant, waiting: u64) {
        if self.skipped < START_BLOCKS {
            self.skipped += 1;
            return;
        }
        self.most_waiting = self.most_waiting.max(waiting);
        let &mut (first, start) = self.first.get_or_insert((index, arrival));
        let nominal = (index - first) as f64 * BLOCK_TIME;
        let real = arrival.duration_since(start).as_secs_f64();
        self.fit.add(nominal, real - nominal);
        if let Some((last, time)) = self.last.replace((index, arrival)) {
            let nominal = (index - last) as f64 * BLOCK_TIME;
            let delay = 1e3 * (arrival.duration_since(time).as_secs_f64() - nominal);
            self.largest_delay = self.largest_delay.max(delay);
            if self.delays.len() == GRAPH_BLOCKS {
                self.delays.pop_front();
            }
            self.delays.push_back(delay as f32);
        }
    }

    pub fn report(&self, space: u64, lost_blocks: u64) -> LinkReport {
        let seconds = match (self.first, self.last) {
            (Some((_, first)), Some((_, last))) => last.duration_since(first).as_secs_f64(),
            _ => 0.0,
        };
        let (slope, uncertainty, jitter) = self.fit.result().unwrap_or_default();
        LinkReport {
            seconds,
            // With a clock that is too fast, the blocks arrive earlier.
            clock_ppm: (seconds >= MIN_CLOCK_TIME).then_some(-1e6 * slope),
            clock_uncertainty_ppm: 2e6 * uncertainty,
            jitter_ms: 1e3 * jitter,
            largest_delay_ms: self.largest_delay,
            permitted_delay_ms: 1e3 * f64::from(USB_BLOCKS - 1) * BLOCK_TIME,
            most_waiting: self.most_waiting,
            space,
            lost_blocks,
            delays_ms: self.delays.iter().copied().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Blocks with a clock error, and with an irregular delay up to 2 ms.
    fn monitor(ppm: f64, blocks: u64, missing: std::ops::Range<u64>) -> LinkReport {
        let start = Instant::now();
        let mut monitor = LinkMonitor::default();
        for index in (0..blocks).filter(|n| !missing.contains(n)) {
            let time = index as f64 * BLOCK_TIME / (1.0 + ppm * 1e-6);
            let delay = 2e-3 * (index as f64 * 0.618).fract();
            monitor.add(
                index,
                start + Duration::from_secs_f64(time + delay),
                index % 4,
            );
        }
        monitor.report(128, 0)
    }

    #[test]
    fn clock_error_has_the_correct_value_and_sign() {
        for ppm in [-2.0, 0.0, 30.0] {
            let report = monitor(ppm, 4400, 0..0);
            let error = report.clock_ppm.unwrap() - ppm;
            assert!(error.abs() < 0.5, "{ppm}: {report:?}");
            assert!(error.abs() < report.clock_uncertainty_ppm.max(0.05));
            assert!((report.jitter_ms - 0.58).abs() < 0.05);
            assert_eq!(report.most_waiting, 3);
        }
        assert_eq!(monitor(0.0, 100, 0..0).clock_ppm, None);
    }

    /// The numbers of the blocks show the gap, thus the clock stays correct.
    #[test]
    fn lost_blocks_do_not_change_the_clock() {
        let report = monitor(-2.0, 4400, 1000..1100);
        assert!((report.clock_ppm.unwrap() + 2.0).abs() < 0.5);
        assert!(report.largest_delay_ms < 2.1);
    }
}
