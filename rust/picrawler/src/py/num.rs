//! Python numbers: `int` and `float` with CPython's arithmetic rules.
//!
//! The port keeps Python's int/float distinction because it is observable
//! (`20` vs `20.0` in the offsets file, int-vs-float arithmetic). Every
//! operation follows the CPython implementation it mirrors. Ints are held in
//! `i128`; integer results that leave it return [`PyExc::Unsupported`]
//! instead of a wrong value (PLAN.md §7, D2).
//!
//! [`N`] wraps "a number or the exception raised computing it" so Python
//! expressions can be written with ordinary operators:
//! `(Num::Int(77) / 2 + 45) * sin(x)` evaluates like the Python expression,
//! left to right, with the first exception winning.

use super::err::{PyErr, PyExc, PyResult};
use super::math::float_pow;
use std::cmp::Ordering;
use std::ops::{Add, Div, Mul, Neg, Sub};

/// A Python `int` (within `i128`) or `float`.
#[derive(Clone, Copy, Debug)]
pub enum Num {
    Int(i128),
    Float(f64),
}

pub use Num::{Float, Int};

fn int_overflow() -> PyErr {
    PyErr::unsupported("integer result outside the 128-bit range (PLAN.md D2)")
}

/// 2**127 as a double.
const TWO127: f64 = 170_141_183_460_469_231_731_687_303_715_884_105_728.0;

/// `i` as a double if the conversion is exact.
fn exact_f64(i: i128) -> Option<f64> {
    let f = i as f64;
    // 2**127 is not an i128; `as` saturates, so check the range first.
    if f >= TWO127 {
        return None;
    }
    if f as i128 == i {
        Some(f)
    } else {
        None
    }
}

/// Exact comparison of an int with a float, as CPython does it.
pub fn cmp_int_float(i: i128, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f >= TWO127 {
        return Some(Ordering::Less);
    }
    if f < -TWO127 {
        return Some(Ordering::Greater);
    }
    let t = f.trunc();
    let ti = t as i128; // exact: |t| < 2**127 and integral
    match i.cmp(&ti) {
        Ordering::Equal => {
            let frac = f - t;
            if frac > 0.0 {
                Some(Ordering::Less)
            } else if frac < 0.0 {
                Some(Ordering::Greater)
            } else {
                Some(Ordering::Equal)
            }
        }
        o => Some(o),
    }
}

impl Num {
    pub fn is_int(self) -> bool {
        matches!(self, Int(_))
    }

    /// `float(x)` (and the implicit conversion CPython does for mixed
    /// arithmetic): ints convert with round-half-even, like `PyLong_AsDouble`.
    pub fn to_f64(self) -> f64 {
        match self {
            Int(i) => i as f64,
            Float(x) => x,
        }
    }

    /// Python's rich comparison; `None` when unordered (NaN involved).
    pub fn py_cmp(self, o: Num) -> Option<Ordering> {
        match (self, o) {
            (Int(a), Int(b)) => Some(a.cmp(&b)),
            (Float(a), Float(b)) => a.partial_cmp(&b),
            (Int(a), Float(b)) => cmp_int_float(a, b),
            (Float(a), Int(b)) => cmp_int_float(b, a).map(Ordering::reverse),
        }
    }
    pub fn py_eq(self, o: impl Into<Num>) -> bool {
        self.py_cmp(o.into()) == Some(Ordering::Equal)
    }
    pub fn py_ne(self, o: impl Into<Num>) -> bool {
        !self.py_eq(o)
    }
    pub fn py_lt(self, o: impl Into<Num>) -> bool {
        self.py_cmp(o.into()) == Some(Ordering::Less)
    }
    pub fn py_gt(self, o: impl Into<Num>) -> bool {
        self.py_cmp(o.into()) == Some(Ordering::Greater)
    }
    pub fn py_le(self, o: impl Into<Num>) -> bool {
        matches!(
            self.py_cmp(o.into()),
            Some(Ordering::Less | Ordering::Equal)
        )
    }
    pub fn py_ge(self, o: impl Into<Num>) -> bool {
        matches!(
            self.py_cmp(o.into()),
            Some(Ordering::Greater | Ordering::Equal)
        )
    }

    /// `bool(x)`.
    pub fn truthy(self) -> bool {
        match self {
            Int(i) => i != 0,
            Float(x) => x != 0.0, // NaN is truthy
        }
    }

    /// Same Python type and same value bits (NaN payloads ignored).
    pub fn identical(self, o: Num) -> bool {
        match (self, o) {
            (Int(a), Int(b)) => a == b,
            (Float(a), Float(b)) => (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits(),
            _ => false,
        }
    }

    pub fn py_add(self, o: Num) -> PyResult<Num> {
        match (self, o) {
            (Int(a), Int(b)) => a.checked_add(b).map(Int).ok_or_else(int_overflow),
            (a, b) => Ok(Float(a.to_f64() + b.to_f64())),
        }
    }
    pub fn py_sub(self, o: Num) -> PyResult<Num> {
        match (self, o) {
            (Int(a), Int(b)) => a.checked_sub(b).map(Int).ok_or_else(int_overflow),
            (a, b) => Ok(Float(a.to_f64() - b.to_f64())),
        }
    }
    pub fn py_mul(self, o: Num) -> PyResult<Num> {
        match (self, o) {
            (Int(a), Int(b)) => a.checked_mul(b).map(Int).ok_or_else(int_overflow),
            (a, b) => Ok(Float(a.to_f64() * b.to_f64())),
        }
    }
    /// True division `/`.
    pub fn truediv(self, o: Num) -> PyResult<Num> {
        match (self, o) {
            (Int(a), Int(b)) => {
                if b == 0 {
                    return Err(PyErr::zero_division("division by zero"));
                }
                // CPython divides exactly representable operands as doubles
                // (correctly rounded); other ints need its exact algorithm.
                match (exact_f64(a), exact_f64(b)) {
                    (Some(x), Some(y)) => Ok(Float(x / y)),
                    _ => Err(PyErr::unsupported(
                        "true division of integers beyond 2**53 (PLAN.md D2)",
                    )),
                }
            }
            (a, b) => {
                let y = b.to_f64();
                if y == 0.0 {
                    return Err(PyErr::zero_division("float division by zero"));
                }
                Ok(Float(a.to_f64() / y))
            }
        }
    }
    pub fn py_neg(self) -> PyResult<Num> {
        match self {
            Int(a) => a.checked_neg().map(Int).ok_or_else(int_overflow),
            Float(x) => Ok(Float(-x)),
        }
    }
    /// `abs(x)`.
    pub fn abs(self) -> PyResult<Num> {
        match self {
            Int(a) => a.checked_abs().map(Int).ok_or_else(int_overflow),
            Float(x) => Ok(Float(x.abs())),
        }
    }
    /// `x ** y` (and the builtin `pow(x, y)`).
    pub fn pow(self, o: Num) -> PyResult<Num> {
        match (self, o) {
            (Int(a), Int(b)) if b >= 0 => {
                let e = u32::try_from(b).map_err(|_| int_overflow())?;
                a.checked_pow(e).map(Int).ok_or_else(int_overflow)
            }
            // int ** negative int and anything with a float go through
            // float_pow on the converted operands.
            (a, b) => float_pow(a.to_f64(), b.to_f64()).map(Float),
        }
    }
    /// `x ** 2`.
    pub fn pow2(self) -> PyResult<Num> {
        self.pow(Int(2))
    }

    /// `int(x)`.
    pub fn to_int(self) -> PyResult<i128> {
        match self {
            Int(i) => Ok(i),
            Float(x) => float_to_int(x),
        }
    }

    /// `round(x)` (no ndigits): an int, ties to even.
    pub fn round0(self) -> PyResult<i128> {
        match self {
            Int(i) => Ok(i),
            Float(x) => {
                let mut r = x.round();
                if (x - r).abs() == 0.5 {
                    r = 2.0 * (x / 2.0).round();
                }
                float_to_int(r)
            }
        }
    }

    /// `round(x, ndigits)` for `ndigits >= 0`.
    pub fn round_nd(self, ndigits: i64) -> PyResult<Num> {
        match self {
            Int(i) => {
                if ndigits >= 0 {
                    Ok(Int(i))
                } else {
                    Err(PyErr::unsupported("round(int, negative ndigits)"))
                }
            }
            Float(x) => float_round_nd(x, ndigits).map(Float),
        }
    }
}

/// `int(float)`: truncation, with CPython's errors for NaN and infinities.
pub fn float_to_int(x: f64) -> PyResult<i128> {
    if x.is_nan() {
        return Err(PyErr::value("cannot convert float NaN to integer"));
    }
    if x.is_infinite() {
        return Err(PyErr::overflow("cannot convert float infinity to integer"));
    }
    let t = x.trunc();
    if !(-TWO127..TWO127).contains(&t) {
        return Err(int_overflow());
    }
    Ok(t as i128)
}

/// `float.__round__(ndigits)` (`double_round` in CPython): correctly rounded
/// to `ndigits` decimals, ties to even on the exact binary value.
pub fn float_round_nd(x: f64, ndigits: i64) -> PyResult<f64> {
    // NDIGITS_MAX = (int)((DBL_MANT_DIG - DBL_MIN_EXP) * 0.30103) = 323
    // NDIGITS_MIN = -(int)((DBL_MAX_EXP + 1) * 0.30103) = -308
    if !x.is_finite() {
        return Ok(x);
    }
    if ndigits > 323 {
        return Ok(x);
    }
    if ndigits < -308 {
        return Ok(0.0 * x);
    }
    if ndigits < 0 {
        return Err(PyErr::unsupported("round(float, negative ndigits)"));
    }
    // Rust's fixed-precision formatting is exact (round-half-even on the
    // binary value), and parsing is correctly rounded: together they equal
    // CPython's _Py_dg_dtoa(mode 3) + _Py_dg_strtod round trip.
    let s = format!("{:.*}", ndigits as usize, x);
    let r: f64 = s
        .parse()
        .map_err(|_| PyErr::unsupported("internal: unparsable rounded float"))?;
    if r.is_infinite() {
        return Err(PyErr::overflow("rounded value too large to represent"));
    }
    Ok(r)
}

/// Python's `min(a, b)`: keeps the first argument unless the second is
/// strictly smaller (so NaN and ties keep the first).
pub fn py_min2(a: Num, b: Num) -> Num {
    if b.py_lt(a) {
        b
    } else {
        a
    }
}

/// Python's `max(a, b)`: keeps the first argument unless the second is
/// strictly larger.
pub fn py_max2(a: Num, b: Num) -> Num {
    if b.py_gt(a) {
        b
    } else {
        a
    }
}

/// `max(iterable)`.
pub fn py_max(items: &[Num]) -> PyResult<Num> {
    let mut it = items.iter();
    let mut cur = *it
        .next()
        .ok_or_else(|| PyErr::value("max() iterable argument is empty"))?;
    for &x in it {
        if x.py_gt(cur) {
            cur = x;
        }
    }
    Ok(cur)
}

/// `min(iterable)`.
pub fn py_min(items: &[Num]) -> PyResult<Num> {
    let mut it = items.iter();
    let mut cur = *it
        .next()
        .ok_or_else(|| PyErr::value("min() iterable argument is empty"))?;
    for &x in it {
        if x.py_lt(cur) {
            cur = x;
        }
    }
    Ok(cur)
}

impl From<i64> for Num {
    fn from(i: i64) -> Num {
        Int(i as i128)
    }
}
impl From<i128> for Num {
    fn from(i: i128) -> Num {
        Int(i)
    }
}
impl From<f64> for Num {
    fn from(x: f64) -> Num {
        Float(x)
    }
}

/// A Python number or the exception raised while computing it.
#[derive(Clone, Debug)]
pub struct N(pub PyResult<Num>);

impl N {
    pub fn get(self) -> PyResult<Num> {
        self.0
    }
    fn bin(self, rhs: N, f: fn(Num, Num) -> PyResult<Num>) -> N {
        match (self.0, rhs.0) {
            (Err(e), _) => N(Err(e)),
            (Ok(_), Err(e)) => N(Err(e)),
            (Ok(a), Ok(b)) => N(f(a, b)),
        }
    }
    fn un(self, f: fn(Num) -> PyResult<Num>) -> N {
        N(self.0.and_then(f))
    }
    /// `x ** 2`.
    pub fn pow2(self) -> N {
        self.un(Num::pow2)
    }
    /// `x ** y`.
    pub fn pow(self, y: impl Into<N>) -> N {
        self.bin(y.into(), Num::pow)
    }
    /// `abs(x)`.
    pub fn abs(self) -> N {
        self.un(Num::abs)
    }
    /// `round(x, nd)`.
    pub fn round_nd(self, nd: i64) -> N {
        N(self.0.and_then(|x| x.round_nd(nd)))
    }
}

impl From<Num> for N {
    fn from(x: Num) -> N {
        N(Ok(x))
    }
}
impl From<i64> for N {
    fn from(i: i64) -> N {
        N(Ok(Int(i as i128)))
    }
}
impl From<f64> for N {
    fn from(x: f64) -> N {
        N(Ok(Float(x)))
    }
}
impl From<PyResult<Num>> for N {
    fn from(r: PyResult<Num>) -> N {
        N(r)
    }
}

/// Shorthand: lift anything number-like into an expression.
pub fn n(x: impl Into<N>) -> N {
    x.into()
}

macro_rules! binop {
    ($Tr:ident, $m:ident, $f:path) => {
        impl $Tr<N> for N {
            type Output = N;
            fn $m(self, r: N) -> N {
                self.bin(r, $f)
            }
        }
        impl $Tr<Num> for N {
            type Output = N;
            fn $m(self, r: Num) -> N {
                self.bin(N::from(r), $f)
            }
        }
        impl $Tr<i64> for N {
            type Output = N;
            fn $m(self, r: i64) -> N {
                self.bin(N::from(r), $f)
            }
        }
        impl $Tr<f64> for N {
            type Output = N;
            fn $m(self, r: f64) -> N {
                self.bin(N::from(r), $f)
            }
        }
        impl $Tr<N> for Num {
            type Output = N;
            fn $m(self, r: N) -> N {
                N::from(self).bin(r, $f)
            }
        }
        impl $Tr<Num> for Num {
            type Output = N;
            fn $m(self, r: Num) -> N {
                N::from(self).bin(N::from(r), $f)
            }
        }
        impl $Tr<i64> for Num {
            type Output = N;
            fn $m(self, r: i64) -> N {
                N::from(self).bin(N::from(r), $f)
            }
        }
        impl $Tr<f64> for Num {
            type Output = N;
            fn $m(self, r: f64) -> N {
                N::from(self).bin(N::from(r), $f)
            }
        }
        impl $Tr<N> for i64 {
            type Output = N;
            fn $m(self, r: N) -> N {
                N::from(self).bin(r, $f)
            }
        }
        impl $Tr<Num> for i64 {
            type Output = N;
            fn $m(self, r: Num) -> N {
                N::from(self).bin(N::from(r), $f)
            }
        }
        impl $Tr<N> for f64 {
            type Output = N;
            fn $m(self, r: N) -> N {
                N::from(self).bin(r, $f)
            }
        }
        impl $Tr<Num> for f64 {
            type Output = N;
            fn $m(self, r: Num) -> N {
                N::from(self).bin(N::from(r), $f)
            }
        }
    };
}

binop!(Add, add, Num::py_add);
binop!(Sub, sub, Num::py_sub);
binop!(Mul, mul, Num::py_mul);
binop!(Div, div, Num::truediv);

impl Neg for N {
    type Output = N;
    fn neg(self) -> N {
        self.un(Num::py_neg)
    }
}
impl Neg for Num {
    type Output = N;
    fn neg(self) -> N {
        N::from(self).un(Num::py_neg)
    }
}

/// Python list indexing: negative indices count from the end.
pub fn py_index(len: usize, i: i64) -> Option<usize> {
    let len_i = i64::try_from(len).ok()?;
    let j = if i < 0 { i.checked_add(len_i)? } else { i };
    if (0..len_i).contains(&j) {
        Some(j as usize)
    } else {
        None
    }
}

/// `seq[i]` for reading.
pub fn list_get<T: Clone>(v: &[T], i: i64) -> PyResult<T> {
    py_index(v.len(), i)
        .map(|j| v[j].clone())
        .ok_or_else(PyErr::list_index)
}

/// `seq[i] = x`.
pub fn list_set<T>(v: &mut [T], i: i64, x: T) -> PyResult<()> {
    let j = py_index(v.len(), i).ok_or_else(PyErr::list_assignment_index)?;
    v[j] = x;
    Ok(())
}

/// Whether an exception kind is caught by a Python `except E:` clause for
/// the given class (exact class or `OSError` family).
pub fn catches(handler: PyExc, raised: PyExc) -> bool {
    if raised == PyExc::Unsupported {
        return false;
    }
    handler == raised || (handler == PyExc::OSError && raised.is_os_error())
}
