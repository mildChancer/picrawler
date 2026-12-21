//! Section 1: the CPython semantics the ported code depends on.
//!
//! Everything above this layer is written as a line-by-line transcription of
//! the Python source using these types, so int/float behaviour, rounding,
//! special values and exception messages match CPython 3.13.

pub mod err;
pub mod fmt;
pub mod math;
pub mod num;
pub mod text;

pub use err::{PyErr, PyExc, PyResult};
pub use num::{
    list_get, list_set, n, py_index, py_max, py_max2, py_min, py_min2, Float, Int, Num, N,
};
