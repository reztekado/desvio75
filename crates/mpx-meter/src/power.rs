//! MPX power (modulation power) of ITU-R BS.412 and SM.1268.

use crate::BLOCKS_PER_SECOND;
use crate::window::Window;
use serde::Serialize;

/// Peak deviation of the reference sine wave: 0 dBr.
const REFERENCE: f64 = 19e3;
const WINDOW_SECONDS: usize = 60;

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct PowerReport {
    /// Mean power of the last second in dBr.
    pub one_second: Option<f64>,
    /// Mean power of the last 60 seconds in dBr. During the first 60 seconds, this is the mean
    /// power of the available time.
    pub sixty_seconds: Option<f64>,
    /// Time that `sixty_seconds` includes.
    pub window_seconds: usize,
    /// Highest value of all full 60 s windows since the last reset. The window moves in steps
    /// of one second.
    pub maximum: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct PowerMeter {
    /// Mean square of each block of the current second.
    current: Vec<f64>,
    seconds: Window<f64>,
    maximum: Option<f64>,
}

impl PowerMeter {
    pub fn new() -> Self {
        Self {
            current: Vec::with_capacity(BLOCKS_PER_SECOND),
            seconds: Window::new(WINDOW_SECONDS),
            maximum: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Adds the mean square of the deviation of one block.
    pub fn add_block(&mut self, mean_square: f64) {
        self.current.push(mean_square);
        if self.current.len() == BLOCKS_PER_SECOND {
            let sum: f64 = self.current.drain(..).sum();
            self.seconds.push(sum / BLOCKS_PER_SECOND as f64);
            if self.seconds.is_full() {
                let power = self.window_power();
                self.maximum = self.maximum.into_iter().chain(power).reduce(f64::max);
            }
        }
    }

    fn window_power(&self) -> Option<f64> {
        self.seconds.mean_of(|power| power)
    }

    pub fn report(&self) -> PowerReport {
        let dbr = |mean_square: f64| 10.0 * (2.0 * mean_square / REFERENCE.powi(2)).log10();
        PowerReport {
            one_second: self.seconds.iter().next_back().map(dbr),
            sixty_seconds: self.window_power().map(dbr),
            window_seconds: self.seconds.len(),
            maximum: self.maximum.map(dbr),
        }
    }
}
