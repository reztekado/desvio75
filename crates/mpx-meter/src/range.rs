//! Range and mean of the values of a measurement.

use serde::{Deserialize, Serialize};

/// Lowest, mean and highest value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Range {
    pub minimum: f64,
    pub mean: f64,
    pub maximum: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RangeMeter {
    pub range: Option<Range>,
    count: u32,
}

impl RangeMeter {
    /// Adds a value. No value, and a value that is not a number, have no effect.
    pub fn add(&mut self, value: impl Into<Option<f64>>) {
        let Some(value) = value.into().filter(|value| value.is_finite()) else {
            return;
        };
        self.count += 1;
        let range = self.range.get_or_insert(Range {
            minimum: value,
            mean: value,
            maximum: value,
        });
        range.minimum = range.minimum.min(value);
        range.maximum = range.maximum.max(value);
        range.mean += (value - range.mean) / f64::from(self.count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_of_a_range() {
        let mut meter = RangeMeter::default();
        for value in [Some(1.0), None, Some(f64::NAN), Some(4.0), Some(1.0)] {
            meter.add(value);
        }
        let range = meter.range.unwrap();
        assert_eq!((range.minimum, range.mean, range.maximum), (1.0, 2.0, 4.0));
    }
}
