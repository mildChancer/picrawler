//! Python's `math` functions and float `**`, bit-for-bit.
//!
//! Each function reproduces CPython 3.13's wrapper (special cases, `errno`
//! handling, exception messages) around the same C library call. The libm
//! functions are called through opaque function pointers with opaque
//! arguments so the compiler can neither constant-fold them (which would use
//! a different implementation) nor rewrite them (for example `pow(x, 2.0)`
//! into `x * x`): results then match CPython running on the same libm.

use super::err::{PyErr, PyExc, PyResult};
use super::num::{Float, Num, N};
use std::hint::black_box;

mod libm {
    extern "C" {
        pub fn sqrt(x: f64) -> f64;
        pub fn acos(x: f64) -> f64;
        pub fn sin(x: f64) -> f64;
        pub fn cos(x: f64) -> f64;
        pub fn atan(x: f64) -> f64;
        pub fn atan2(y: f64, x: f64) -> f64;
        pub fn pow(x: f64, y: f64) -> f64;
        pub fn fmod(x: f64, y: f64) -> f64;
        pub fn floor(x: f64) -> f64;
    }
}

type F1 = unsafe extern "C" fn(f64) -> f64;
type F2 = unsafe extern "C" fn(f64, f64) -> f64;

fn call1(f: F1, x: f64) -> f64 {
    let f = black_box(f);
    // SAFETY: plain C math functions, no pointers involved.
    unsafe { f(black_box(x)) }
}

fn call2(f: F2, x: f64, y: f64) -> f64 {
    let f = black_box(f);
    // SAFETY: plain C math functions, no pointers involved.
    unsafe { f(black_box(x), black_box(y)) }
}

fn set_errno(v: i32) {
    // SAFETY: __errno_location returns this thread's errno slot.
    unsafe { *libc::__errno_location() = v }
}

fn errno() -> i32 {
    // SAFETY: as above.
    unsafe { *libc::__errno_location() }
}

/// `math.pi`.
pub const PI: Num = Float(std::f64::consts::PI);

fn domain_error() -> PyErr {
    PyErr::value("math domain error")
}

fn range_error() -> PyErr {
    PyErr::overflow("math range error")
}

/// CPython's `is_error(x)`: called when errno is set after a libm call.
fn is_error(r: f64, e: i32) -> Option<PyErr> {
    if e == libc::EDOM {
        Some(domain_error())
    } else if e == libc::ERANGE {
        if r.abs() < 1.5 {
            None // underflow is not an error
        } else {
            Some(range_error())
        }
    } else {
        Some(PyErr::from_errno_tuple(PyExc::ValueError, e))
    }
}

/// CPython's `math_1` wrapper.
fn math_1(x: f64, f: F1, can_overflow: bool) -> PyResult<f64> {
    set_errno(0);
    let r = call1(f, x);
    let e = errno();
    if r.is_nan() && !x.is_nan() {
        return Err(domain_error());
    }
    if r.is_infinite() && x.is_finite() {
        return Err(if can_overflow {
            range_error()
        } else {
            domain_error()
        });
    }
    if r.is_finite() && e != 0 {
        if let Some(err) = is_error(r, e) {
            return Err(err);
        }
    }
    Ok(r)
}

fn lift1(x: impl Into<N>, f: fn(f64) -> PyResult<f64>) -> N {
    N(x.into().0.and_then(|v| f(v.to_f64()).map(Float)))
}

/// `math.sqrt(x)`.
pub fn sqrt(x: impl Into<N>) -> N {
    lift1(x, |v| math_1(v, libm::sqrt, false))
}
/// `math.acos(x)`.
pub fn acos(x: impl Into<N>) -> N {
    lift1(x, |v| math_1(v, libm::acos, false))
}
/// `math.sin(x)`.
pub fn sin(x: impl Into<N>) -> N {
    lift1(x, |v| math_1(v, libm::sin, false))
}
/// `math.cos(x)`.
pub fn cos(x: impl Into<N>) -> N {
    lift1(x, |v| math_1(v, libm::cos, false))
}
/// `math.atan(x)`.
pub fn atan(x: impl Into<N>) -> N {
    lift1(x, |v| math_1(v, libm::atan, false))
}

/// CPython's `m_atan2`: IEEE special cases first, then libm.
fn m_atan2(y: f64, x: f64) -> f64 {
    const PI_F: f64 = std::f64::consts::PI;
    if x.is_nan() || y.is_nan() {
        return f64::NAN;
    }
    if y.is_infinite() {
        if x.is_infinite() {
            if 1f64.copysign(x) == 1.0 {
                return (0.25 * PI_F).copysign(y);
            } else {
                return (0.75 * PI_F).copysign(y);
            }
        }
        return (0.5 * PI_F).copysign(y);
    }
    if x.is_infinite() || y == 0.0 {
        if 1f64.copysign(x) == 1.0 {
            return 0f64.copysign(y);
        } else {
            return PI_F.copysign(y);
        }
    }
    call2(libm::atan2, y, x)
}

/// `math.atan2(y, x)` (CPython's `math_2` around `m_atan2`).
pub fn atan2(y: impl Into<N>, x: impl Into<N>) -> N {
    let (y, x) = (y.into(), x.into());
    let (y, x) = match (y.0, x.0) {
        (Err(e), _) | (Ok(_), Err(e)) => return N(Err(e)),
        (Ok(y), Ok(x)) => (y.to_f64(), x.to_f64()),
    };
    set_errno(0);
    let r = m_atan2(y, x);
    let mut e = errno();
    if r.is_nan() {
        e = if !x.is_nan() && !y.is_nan() {
            libc::EDOM
        } else {
            0
        };
    } else if r.is_infinite() {
        e = if x.is_finite() && y.is_finite() {
            libc::ERANGE
        } else {
            0
        };
    }
    if e != 0 {
        if let Some(err) = is_error(r, e) {
            return N(Err(err));
        }
    }
    N(Ok(Float(r)))
}

fn fmod(x: f64, y: f64) -> f64 {
    call2(libm::fmod, x, y)
}

/// `math.pow(x, y)` (`math_pow_impl`).
pub fn mpow(x: impl Into<N>, y: impl Into<N>) -> N {
    let (x, y) = (x.into(), y.into());
    let (x, y) = match (x.0, y.0) {
        (Err(e), _) | (Ok(_), Err(e)) => return N(Err(e)),
        (Ok(x), Ok(y)) => (x.to_f64(), y.to_f64()),
    };
    let r;
    let e;
    if !x.is_finite() || !y.is_finite() {
        e = 0;
        if x.is_nan() {
            r = if y == 0.0 { 1.0 } else { x };
        } else if y.is_nan() {
            r = if x == 1.0 { 1.0 } else { y };
        } else if x.is_infinite() {
            let odd_y = y.is_finite() && fmod(y.abs(), 2.0) == 1.0;
            r = if y > 0.0 {
                if odd_y {
                    x
                } else {
                    x.abs()
                }
            } else if y == 0.0 {
                1.0
            } else if odd_y {
                0f64.copysign(x)
            } else {
                0.0
            };
        } else {
            // y is infinite
            r = if x.abs() == 1.0 {
                1.0
            } else if y > 0.0 && x.abs() > 1.0 {
                y
            } else if y < 0.0 && x.abs() < 1.0 {
                -y
            } else {
                0.0
            };
        }
    } else {
        set_errno(0);
        r = call2(libm::pow, x, y);
        let mut ee = errno();
        if !r.is_finite() {
            if r.is_nan() {
                ee = libc::EDOM;
            } else if r.is_infinite() {
                ee = if x == 0.0 { libc::EDOM } else { libc::ERANGE };
            }
        }
        e = ee;
    }
    if e != 0 {
        if let Some(err) = is_error(r, e) {
            return N(Err(err));
        }
    }
    N(Ok(Float(r)))
}

fn is_odd_integer(x: f64) -> bool {
    // DOUBLE_IS_ODD_INTEGER(x): fmod(fabs(x), 2.0) == 1.0
    fmod(x.abs(), 2.0) == 1.0
}

/// `float ** float` (`float_pow` in CPython), for the real-valued cases.
pub fn float_pow(iv: f64, iw: f64) -> PyResult<f64> {
    if iw == 0.0 {
        return Ok(1.0);
    }
    if iv.is_nan() {
        return Ok(iv);
    }
    if iw.is_nan() {
        return Ok(if iv == 1.0 { 1.0 } else { iw });
    }
    if iw.is_infinite() {
        let a = iv.abs();
        if a == 1.0 {
            return Ok(1.0);
        } else if (iw > 0.0) == (a > 1.0) {
            return Ok(iw.abs());
        } else {
            return Ok(0.0);
        }
    }
    if iv.is_infinite() {
        let odd = is_odd_integer(iw);
        if iw > 0.0 {
            return Ok(if odd { iv } else { iv.abs() });
        } else {
            return Ok(if odd { 0f64.copysign(iv) } else { 0.0 });
        }
    }
    if iv == 0.0 {
        let odd = is_odd_integer(iw);
        if iw < 0.0 {
            return Err(PyErr::zero_division(
                "0.0 cannot be raised to a negative power",
            ));
        }
        return Ok(if odd { iv } else { 0.0 });
    }
    let mut iv = iv;
    let mut negate = false;
    if iv < 0.0 {
        if iw != call1(libm::floor, iw) {
            return Err(PyErr::unsupported(
                "negative float raised to a fractional power (complex result)",
            ));
        }
        iv = -iv;
        negate = is_odd_integer(iw);
    }
    if iv == 1.0 {
        return Ok(if negate { -1.0 } else { 1.0 });
    }
    set_errno(0);
    let mut ix = call2(libm::pow, iv, iw);
    // _Py_ADJUST_ERANGE1
    let mut e = errno();
    if e == 0 {
        if ix.is_infinite() {
            e = libc::ERANGE;
        }
    } else if e == libc::ERANGE && ix == 0.0 {
        e = 0;
    }
    if negate {
        ix = -ix;
    }
    if e != 0 {
        let exc = if e == libc::ERANGE {
            PyExc::OverflowError
        } else {
            PyExc::ValueError
        };
        return Err(PyErr::from_errno_tuple(exc, e));
    }
    Ok(ix)
}
