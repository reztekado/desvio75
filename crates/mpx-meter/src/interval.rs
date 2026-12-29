//! Results of a longer interval, for a log.

use crate::range::{Range, RangeMeter};
use crate::{DeviationStatistics, Report};
use serde::{Deserialize, Serialize};

/// Results of an interval. Deviations and frequencies are in Hz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntervalReport {
    pub seconds: f64,
    /// Peak deviation of each second.
    pub peak: Option<Range>,
    /// Intervals of 50 ms with a peak above 75 kHz.
    pub overshoots: u64,
    /// Part of the samples above 77 kHz in percent.
    pub percent_above_limit: f64,
    /// Highest 60 s MPX power, and the mean power of the interval, in dBr.
    pub highest_power: Option<f64>,
    pub mean_power: Option<f64>,
    pub pilot: Option<Range>,
    pub pilot_frequency: Option<Range>,
    pub rds: Option<Range>,
    /// Part of the RDS blocks with errors, from 0 to 1.
    pub rds_errors: Option<Range>,
    pub carrier_offset: Option<Range>,
    pub carrier_to_noise: Option<Range>,
    /// Level relative to the full range of the converter in dB.
    pub level_dbfs: Option<Range>,
    /// RMS levels with de-emphasis in dB relative to 75 kHz.
    pub left: Option<Range>,
    pub right: Option<Range>,
    /// Short-term loudness in LUFS.
    pub loudness: Option<Range>,
    /// Mean value of the AM depth in percent. It shows reflections.
    pub am_depth: Option<Range>,
    /// Correlation of L and R, from -1 to +1.
    pub correlation: Option<Range>,
}

/// Collects the results of an interval. It does not change the statistics of the analyzer.
#[derive(Clone, Debug, Default)]
pub struct IntervalMeter {
    seconds: f64,
    /// Statistics at the last call: samples, samples above 77 kHz, and overshoots.
    before: Option<[u64; 3]>,
    counts: [u64; 3],
    peak: RangeMeter,
    highest_power: RangeMeter,
    /// Mean square relative to the reference.
    power: RangeMeter,
    pilot: RangeMeter,
    pilot_frequency: RangeMeter,
    rds: RangeMeter,
    rds_errors: RangeMeter,
    carrier_offset: RangeMeter,
    carrier_to_noise: RangeMeter,
    level_dbfs: RangeMeter,
    left: RangeMeter,
    right: RangeMeter,
    loudness: RangeMeter,
    am_depth: RangeMeter,
    correlation: RangeMeter,
}

fn counts(statistics: &DeviationStatistics) -> [u64; 3] {
    [
        statistics.samples,
        statistics.samples_above_limit,
        statistics.overshoots,
    ]
}

impl IntervalMeter {
    /// Adds the results of the last part. `seconds` is the time since the last call.
    pub fn update(&mut self, report: &Report, seconds: f64) {
        self.seconds += seconds;
        self.carrier_to_noise.add(report.carrier_to_noise);
        self.level_dbfs
            .add(report.reflection.as_ref().map(|r| r.level_dbfs));
        let now = counts(&report.statistics);
        let before = self.before.replace(now).unwrap_or(now);
        // The user can start the statistics again.
        let is_new = now[0] < before[0];
        // Without a carrier, all other results are only noise.
        if report
            .reflection
            .as_ref()
            .is_some_and(|r| !r.carrier_present)
        {
            return;
        }
        for ((sum, now), before) in self.counts.iter_mut().zip(now).zip(before) {
            *sum += if is_new { now } else { now - before };
        }
        // The first second has no complete results.
        if report.carrier_offset.is_none() {
            return;
        }
        let deviation = &report.deviation;
        self.peak.add(deviation.positive.max(deviation.negative));
        let power = &report.power;
        self.highest_power
            .add(power.maximum.and(power.sixty_seconds));
        self.power
            .add(power.one_second.map(|db| 10f64.powf(db / 10.0)));
        if report.pilot.present {
            self.pilot.add(report.pilot.deviation);
            self.pilot_frequency.add(report.pilot.frequency);
        }
        if report.rds.synchronized {
            self.rds.add(report.rds.deviation);
            self.rds_errors.add(report.rds.block_error_rate);
        }
        self.carrier_offset.add(report.carrier_offset);
        self.left.add(report.stereo.left.rms_deemphasized_db);
        self.right.add(report.stereo.right.rms_deemphasized_db);
        self.loudness.add(report.loudness.short_term);
        self.am_depth
            .add(report.reflection.as_ref().map(|r| r.am_depth));
        self.correlation.add(report.stereo.correlation);
    }

    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    /// Gives the results and starts the next interval.
    pub fn take(&mut self) -> IntervalReport {
        let next = Self {
            before: self.before,
            ..Self::default()
        };
        let meter = std::mem::replace(self, next);
        let [samples, above_limit, overshoots] = meter.counts;
        IntervalReport {
            seconds: meter.seconds,
            peak: meter.peak.range,
            overshoots,
            percent_above_limit: 100.0 * above_limit as f64 / samples.max(1) as f64,
            highest_power: meter.highest_power.range.map(|r| r.maximum),
            mean_power: meter.power.range.map(|r| 10.0 * r.mean.log10()),
            pilot: meter.pilot.range,
            pilot_frequency: meter.pilot_frequency.range,
            rds: meter.rds.range,
            rds_errors: meter.rds_errors.range,
            carrier_offset: meter.carrier_offset.range,
            carrier_to_noise: meter.carrier_to_noise.range,
            level_dbfs: meter.level_dbfs.range,
            left: meter.left.range,
            right: meter.right.range,
            loudness: meter.loudness.range,
            am_depth: meter.am_depth.range,
            correlation: meter.correlation.range,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Analyzer, AnalyzerConfig, FULL_DEVIATION};
    use mpx_dsp::{Kernels, SimdLevel};

    #[test]
    fn each_interval_has_its_own_results() {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut analyzer = Analyzer::new(kernels, &AnalyzerConfig::default());
        let mut meter = IntervalMeter::default();
        let mut run = |deviation: f64, resets: bool| {
            for part in 0..50 {
                let tone = |n: i32| {
                    let time = f64::from(n) / 300e3;
                    (deviation * (std::f64::consts::TAU * 1e3 * time).sin()) as f32
                };
                let mpx: Vec<f32> = (0..30_000).map(tone).collect();
                analyzer.process_mpx(&mpx);
                if resets && part == 25 {
                    analyzer.reset_statistics();
                }
                meter.update(&analyzer.report(), 0.1);
            }
            meter.take()
        };
        run(FULL_DEVIATION * 0.5, false);
        let high = run(80e3, false);
        assert!((high.seconds - 5.0).abs() < 1e-9);
        assert!((high.peak.unwrap().maximum - 80e3).abs() < 100.0);
        assert_eq!(high.overshoots, 100);
        // Part of a sine wave above 77 / 80 of its peak.
        let expected = 100.0 * (1.0 - (77f64 / 80.0).asin() / std::f64::consts::FRAC_PI_2);
        let percent = high.percent_above_limit;
        // One period has only 300 samples.
        assert!((percent - expected).abs() < 0.7, "{percent} {expected}");
        // The mean power of the first second is still that of the lower tone.
        let power = 20.0 * (80.0 / 19.0f64).log10();
        assert!((high.mean_power.unwrap() - power).abs() < 0.8);
        // A new start of the statistics must not cause a wrong number.
        run(80e3, false);
        assert!((95..=100).contains(&run(80e3, true).overshoots));
    }
}
