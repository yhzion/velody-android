//! A number as `numpy` 2 reckons with it. Where `float32` meets a Python `float`, that one is rounded first and the answer is
//! `float32`; where it meets `float64`, the answer is that.

use crate::py::num::to_f32;
use std::cmp::Ordering;
use std::ops::{Add, Div, Mul, Sub};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Python,
    Single,
    Double,
}

#[derive(Clone, Copy, Debug)]
pub struct N {
    value: f64,
    kind: Kind,
}

impl From<f64> for N {
    /// A Python `float`.
    fn from(value: f64) -> Self {
        Self { value, kind: Kind::Python }
    }
}

impl N {
    #[must_use]
    pub fn single(value: f64) -> Self {
        Self { value: f64::from(to_f32(value)), kind: Kind::Single }
    }

    #[must_use]
    pub fn double(value: f64) -> Self {
        Self { value, kind: Kind::Double }
    }

    /// `float(x)`.
    #[must_use]
    pub fn value(self) -> f64 {
        self.value
    }

    #[must_use]
    pub fn is_single(self) -> bool {
        self.kind == Kind::Single
    }

    /// Both in the precision in which they meet.
    fn met(self, other: Self) -> (f64, f64, Kind) {
        let kind = self.kind.max(other.kind);
        let cast = |x: f64| if kind == Kind::Single { f64::from(to_f32(x)) } else { x };
        (cast(self.value), cast(other.value), kind)
    }

    /// One operation of `float64` rounded to `float32` is that operation of `float32`.
    fn with(self, other: Self, of: impl Fn(f64, f64) -> f64) -> Self {
        let (a, b, kind) = self.met(other);
        let value = of(a, b);
        Self { value: if kind == Kind::Single { f64::from(to_f32(value)) } else { value }, kind }
    }

    /// Python's `max(self, other)`.
    #[must_use]
    pub fn max(self, other: impl Into<Self>) -> Self {
        let other = other.into();
        if other > self { other } else { self }
    }

    /// Python's `min(self, other)`.
    #[must_use]
    pub fn min(self, other: impl Into<Self>) -> Self {
        let other = other.into();
        if other < self { other } else { self }
    }

    #[must_use]
    pub fn abs(self) -> Self {
        Self { value: self.value.abs(), ..self }
    }

    #[must_use]
    pub fn sqrt(self) -> Self {
        self.with(self, |x, _| x.sqrt())
    }
}

impl PartialEq for N {
    fn eq(&self, other: &Self) -> bool {
        let (a, b, _) = self.met(*other);
        a == b
    }
}

impl PartialOrd for N {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        let (a, b, _) = self.met(*other);
        a.partial_cmp(&b)
    }
}

impl PartialEq<f64> for N {
    fn eq(&self, other: &f64) -> bool {
        *self == N::from(*other)
    }
}

impl PartialOrd<f64> for N {
    fn partial_cmp(&self, other: &f64) -> Option<Ordering> {
        self.partial_cmp(&N::from(*other))
    }
}

impl<T: Into<N>> Add<T> for N {
    type Output = N;
    fn add(self, other: T) -> N {
        self.with(other.into(), |a, b| a + b)
    }
}

impl<T: Into<N>> Sub<T> for N {
    type Output = N;
    fn sub(self, other: T) -> N {
        self.with(other.into(), |a, b| a - b)
    }
}

impl<T: Into<N>> Mul<T> for N {
    type Output = N;
    fn mul(self, other: T) -> N {
        self.with(other.into(), |a, b| a * b)
    }
}

impl<T: Into<N>> Div<T> for N {
    type Output = N;
    fn div(self, other: T) -> N {
        self.with(other.into(), |a, b| a / b)
    }
}
