//! Picture of all sweeps of an oscilloscope, as the beam makes it on a phosphor screen.
//!
//! The beam gives energy to each point in proportion to the time that it stays there. Thus a slow part
//! of the signal is bright, and a fast one is dark. No part of the signal between two pictures is lost.
//! The web page adds the decay, the brightness and the colors.

use crate::display::{Frame, Stream};
use mpx_dsp::Kernels;
use mpx_dsp::fir::Interpolator;
use serde::{Deserialize, Serialize};

/// Without a trigger event, a sweep starts after this time in seconds.
const TRIGGER_TIME: f64 = 0.05;

/// Number of points of the picture. More points need more data for the connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resolution {
    Coarse,
    #[default]
    Normal,
    Fine,
}

impl Resolution {
    /// Columns and rows.
    fn size(self) -> (usize, usize) {
        match self {
            Self::Coarse => (320, 112),
            Self::Normal => (640, 224),
            Self::Fine => (960, 336),
        }
    }
}

/// Settings of the sweeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sweep {
    /// Duration in seconds.
    pub time: f64,
    /// Starts a sweep when the signal goes up through this value in Hz.
    pub trigger: Option<f64>,
    /// Highest value of the picture in Hz.
    pub range: f64,
    pub resolution: Resolution,
}

pub struct Phosphor {
    pub stream: Stream,
    kernels: Kernels,
    sweep: Option<(Sweep, f64)>,
    /// `None` if the signal has sufficient samples for the columns.
    interpolator: Option<Interpolator>,
    fine: Vec<f32>,
    columns: usize,
    rows: usize,
    /// Energy of each point since the last picture, line by line from the top.
    energy: Vec<f32>,
    /// Number of sweeps since the last picture.
    sweeps: f64,
    /// Columns for each sample.
    step: f64,
    /// Position of the beam in columns. `None` while it waits for the trigger.
    position: Option<f64>,
    /// Samples since the end of the last sweep.
    waiting: usize,
    longest_wait: usize,
    before: f32,
}

impl Phosphor {
    pub fn new(kernels: Kernels, stream: Stream) -> Self {
        Self {
            stream,
            kernels,
            sweep: None,
            interpolator: None,
            fine: Vec::new(),
            columns: 0,
            rows: 0,
            energy: Vec::new(),
            sweeps: 0.0,
            step: 0.0,
            position: None,
            waiting: 0,
            longest_wait: 0,
            before: 0.0,
        }
    }

    /// The next signal starts a new picture.
    pub fn clear(&mut self) {
        self.sweep = None;
    }

    fn start(&mut self, sweep: Sweep, rate: f64) {
        self.sweep = Some((sweep, rate));
        (self.columns, self.rows) = sweep.resolution.size();
        self.energy = vec![0.0; self.columns * self.rows];
        self.sweeps = 0.0;
        self.position = None;
        self.waiting = 0;
        // With few samples, straight lines between them are wrong.
        let is_coarse = sweep.time * rate < self.columns as f64 / 2.0;
        self.interpolator =
            is_coarse.then(|| Interpolator::for_band(self.kernels, rate, 0.4 * rate));
        let rate = if is_coarse {
            rate * Interpolator::FACTOR as f64
        } else {
            rate
        };
        self.step = self.columns as f64 / (sweep.time * rate);
        self.longest_wait = (TRIGGER_TIME.max(sweep.time) * rate) as usize;
    }

    /// Adds a part of the signal in Hz.
    pub fn add(&mut self, samples: &[f32], rate: f64, sweep: Sweep) {
        if self.sweep != Some((sweep, rate)) {
            self.start(sweep, rate);
        }
        let mut fine = std::mem::take(&mut self.fine);
        let samples = match &mut self.interpolator {
            Some(interpolator) => {
                interpolator.process(samples, &mut fine);
                &fine
            }
            None => samples,
        };
        let trigger = sweep.trigger.map(|level| level as f32);
        let scale = self.rows as f32 / (2.0 * sweep.range as f32);
        let center = self.rows as f32 / 2.0;
        for &x in samples {
            let before = std::mem::replace(&mut self.before, x);
            if let Some(position) = self.position {
                self.draw(position, center - before * scale, center - x * scale);
                let next = position + self.step;
                self.position = (next < self.columns as f64).then_some(next);
                continue;
            }
            self.waiting += 1;
            let start = match trigger {
                // The signal goes through the level between two samples.
                Some(level) if before < level && x >= level => Some((x - level) / (x - before)),
                Some(_) => (self.waiting > self.longest_wait).then_some(0.0),
                None => Some(0.0),
            };
            if let Some(part) = start {
                self.waiting = 0;
                self.position = Some(f64::from(part) * self.step);
            }
        }
        self.fine = fine;
    }

    /// Moves the beam through one step to the right. `from` and `to` are rows from the top.
    fn draw(&mut self, position: f64, from: f32, to: f32) {
        let end = (position + self.step).min(self.columns as f64);
        let width = (end - position) as f32;
        self.sweeps += f64::from(width) / self.columns as f64;
        // Each part of the line is shorter than one point.
        let parts = width.hypot(to - from).ceil().clamp(1.0, 4096.0);
        let energy = width / parts;
        for part in 0..parts as usize {
            let place = (part as f32 + 0.5) / parts;
            let column = (position as f32 + width * place) as usize;
            // The energy goes to the two nearest rows, thus the line has no steps.
            let row = from + (to - from) * place - 0.5;
            let first = row.floor();
            let share = row - first;
            for (row, part) in [(first, 1.0 - share), (first + 1.0, share)] {
                if row >= 0.0 && (row as usize) < self.rows {
                    let index = row as usize * self.columns + column.min(self.columns - 1);
                    self.energy[index] += part * energy;
                }
            }
        }
    }

    /// Picture of all sweeps since the last call.
    ///
    /// The values are the time of one column in ms, the number of columns and rows, the highest
    /// value of the picture in kHz, the number of sweeps, and the energy for the byte 255. After
    /// them, there is one byte for each point. It is the square root of the energy, thus also
    /// points with little energy have an exact value.
    pub fn take_frame(&mut self) -> Option<Frame> {
        let (sweep, _) = self.sweep?;
        if self.sweeps == 0.0 {
            return None;
        }
        let highest = self.energy.iter().copied().fold(1e-9, f32::max);
        let header = [
            (sweep.time * 1e3 / self.columns as f64) as f32,
            self.columns as f32,
            self.rows as f32,
            (sweep.range / 1e3) as f32,
            std::mem::take(&mut self.sweeps) as f32,
            highest,
        ];
        let mut frame = Frame::new(self.stream, header);
        let points = self.energy.iter();
        frame
            .bytes
            .extend(points.map(|energy| ((energy / highest).sqrt() * 255.0).ceil() as u8));
        self.energy.fill(0.0);
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpx_dsp::SimdLevel;
    use std::f64::consts::TAU;

    const RATE: f64 = 300e3;

    struct Picture {
        columns: usize,
        rows: usize,
        sweeps: f32,
        energy: Vec<f32>,
    }

    impl Picture {
        fn column(&self, column: usize) -> Vec<f32> {
            let rows = 0..self.rows;
            rows.map(|row| self.energy[row * self.columns + column])
                .collect()
        }

        /// Mean value of a column in Hz.
        fn value(&self, column: usize) -> f64 {
            let column = self.column(column);
            let sum: f32 = column.iter().sum();
            let rows = column.iter().enumerate();
            let row: f32 = rows.map(|(n, e)| (n as f32 + 0.5) * e / sum).sum();
            f64::from(1.0 - 2.0 * row / self.rows as f32) * 100e3
        }
    }

    fn draw(signal: impl Fn(f64) -> f64, seconds: f64, time: f64, trigger: Option<f64>) -> Picture {
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let mut phosphor = Phosphor::new(kernels, Stream::Phosphor);
        let sweep = Sweep {
            time,
            trigger,
            range: 100e3,
            resolution: Resolution::Normal,
        };
        let samples: Vec<f32> = (0..(seconds * RATE) as usize)
            .map(|n| signal(n as f64 / RATE) as f32)
            .collect();
        for block in samples.chunks(15_000) {
            phosphor.add(block, RATE, sweep);
        }
        let bytes = phosphor.take_frame().unwrap().bytes;
        assert!(phosphor.take_frame().is_none());
        let (header, points) = bytes.split_at(28);
        let header: Vec<f32> = header
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        let value = |&byte: &u8| (f32::from(byte) / 255.0).powi(2) * header[6];
        Picture {
            columns: header[2] as usize,
            rows: header[3] as usize,
            sweeps: header[5],
            energy: points.iter().map(value).collect(),
        }
    }

    #[test]
    fn trigger_keeps_a_sine_wave_at_its_place() {
        for time in [2e-3, 0.2e-3] {
            let frequency = 2.0 / time;
            let sine = |t: f64| 60e3 * (TAU * frequency * t).sin();
            let picture = draw(sine, 0.5, time, Some(0.0));
            assert_eq!(picture.energy.len(), picture.columns * picture.rows);
            for column in [80, 200, 400, 560] {
                let expected = 60e3 * (TAU * 2.0 * column as f64 / 640.0).sin();
                let value = picture.value(column);
                assert!((value - expected).abs() < 2e3, "{value} {expected}");
            }
        }
    }

    #[test]
    fn slow_parts_are_brighter() {
        let sine = |t: f64| 60e3 * (TAU * 5e3 * t).sin();
        let picture = draw(sine, 0.5, 2e-3, None);
        let total: Vec<f32> = (0..picture.rows)
            .map(|row| picture.energy[row * 640..][..640].iter().sum())
            .collect();
        // At the peak, the beam moves slowly.
        let row = |hertz: f64| ((1.0 - hertz / 100e3) * 112.0) as usize;
        assert!(total[row(59.5e3)] > 4.0 * total[row(0.0)]);
        assert_eq!(total[row(70e3)], 0.0);
        // Each sweep has the energy of all columns.
        let sum: f32 = total.iter().sum();
        assert!((sum / 640.0 / picture.sweeps - 1.0).abs() < 0.05);
        assert!((picture.sweeps - 250.0).abs() < 2.0);
    }

    #[test]
    fn one_short_peak_is_visible() {
        let peak = |t: f64| {
            if (0.2503..0.25032).contains(&t) {
                90e3
            } else {
                0.0
            }
        };
        let picture = draw(peak, 0.5, 2e-3, None);
        let above: f32 = picture.energy[..picture.rows / 2 * 640 / 4].iter().sum();
        assert!(above > 0.0);
        // Without a trigger event, the sweeps start by themselves.
        assert!(draw(|_| 10e3, 0.5, 2e-3, Some(50e3)).sweeps >= 8.0);
    }
}
