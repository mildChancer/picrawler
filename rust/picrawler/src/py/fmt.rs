//! `repr()` of numbers and lists of numbers, as CPython writes them.

use super::num::{Float, Int, Num};

/// `repr(x)` for a float: shortest round-trip digits, exponent form when the
/// decimal point position is <= -4 or > 16 (`format_float_short`, mode 'r').
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    // _Py_dg_dtoa mode 0: the fewest digits that round-trip, the last one
    // correctly rounded (ties to even). Rust's `{:e}` gives the fewest
    // digits but may round a tie the other way, so it only supplies the
    // digit count; `{:.*e}` is exact and rounds ties to even, and the
    // closest string of that length round-trips whenever any does.
    let shortest = format!("{:e}", x);
    let n = shortest
        .split_once('e')
        .map(|(m, _)| m.chars().filter(|c| c.is_ascii_digit()).count())
        .expect("LowerExp output has an exponent");
    let s = format!("{:.*e}", n - 1, x);
    let (mant, exp) = s.split_once('e').expect("LowerExp output has an exponent");
    let exp: i32 = exp.parse().expect("LowerExp exponent is an integer");
    let (neg, mant) = match mant.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, mant),
    };
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let decpt = exp + 1;
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    let nd = digits.len() as i32;
    if decpt <= -4 || decpt > 16 {
        out.push_str(&digits[..1]);
        if nd > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let e = decpt - 1;
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", e.unsigned_abs()));
    } else if decpt <= 0 {
        out.push_str("0.");
        for _ in 0..(-decpt) {
            out.push('0');
        }
        out.push_str(&digits);
    } else if decpt < nd {
        out.push_str(&digits[..decpt as usize]);
        out.push('.');
        out.push_str(&digits[decpt as usize..]);
    } else {
        out.push_str(&digits);
        for _ in 0..(decpt - nd) {
            out.push('0');
        }
        out.push_str(".0");
    }
    out
}

/// `repr(x)` for an int or float.
pub fn num_repr(x: Num) -> String {
    match x {
        Int(i) => i.to_string(),
        Float(f) => float_repr(f),
    }
}

/// `str(list)` / `repr(list)` for a flat list of numbers.
pub fn list_repr(v: &[Num]) -> String {
    let parts: Vec<String> = v.iter().map(|&x| num_repr(x)).collect();
    format!("[{}]", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reprs() {
        let cases: &[(f64, &str)] = &[
            // exactly -1911547784184383.25: a tie at 17 digits, rounded to even
            (f64::from_bits(0xc31b_2a2b_9a97_08fd), "-1911547784184383.2"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (0.1, "0.1"),
            (1e-5, "1e-05"),
            (1e-4, "0.0001"),
            (123.456, "123.456"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1234567890123456.0, "1234567890123456.0"),
            (12345678901234567.0, "1.2345678901234568e+16"),
            (1.5e300, "1.5e+300"),
            (5e-324, "5e-324"),
            (f64::MAX, "1.7976931348623157e+308"),
            (-2.5, "-2.5"),
            (f64::NAN, "nan"),
            (f64::NEG_INFINITY, "-inf"),
        ];
        for &(x, want) in cases {
            assert_eq!(float_repr(x), want, "repr({:e})", x);
        }
        assert_eq!(
            list_repr(&[Int(0), Float(20.0), Int(-20)]),
            "[0, 20.0, -20]"
        );
    }
}
