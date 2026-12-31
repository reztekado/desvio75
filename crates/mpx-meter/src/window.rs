//! The last values of a measurement.

use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct Window<T> {
    values: VecDeque<T>,
    capacity: usize,
}

impl<T: Copy> Window<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            values: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    /// Adds a value. If the window is full, this removes the oldest value.
    pub fn push(&mut self, value: T) {
        if self.is_full() {
            self.values.pop_front();
        }
        self.values.push_back(value);
    }

    pub fn clear(&mut self) {
        self.values.clear();
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.values.len() == self.capacity
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = T> {
        self.values.iter().copied()
    }

    pub fn sum_of(&self, value: impl Fn(T) -> f64) -> f64 {
        self.iter().map(value).sum()
    }

    /// Mean value, or `None` if the window is empty.
    pub fn mean_of(&self, value: impl Fn(T) -> f64) -> Option<f64> {
        (!self.is_empty()).then(|| self.sum_of(value) / self.len() as f64)
    }

    pub fn max_of(&self, value: impl Fn(T) -> f64) -> Option<f64> {
        self.iter().map(value).reduce(f64::max)
    }
}
