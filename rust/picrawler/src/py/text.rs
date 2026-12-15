//! Python `str` behaviour used by the ported code: whitespace, `strip`,
//! `repr`, `float(str)` and `int(str, 16)`.
//!
//! Non-ASCII text is handled exactly where CPython's behaviour does not need
//! the Unicode database (whitespace); anything else that would need it
//! returns [`PyExc::Unsupported`] (PLAN.md §7, D6).

use super::err::{PyErr, PyResult};

/// `str.isspace()` for one character (CPython's `_PyUnicode_IsWhitespace`).
pub fn is_space(c: char) -> bool {
    matches!(
        c as u32,
        0x09..=0x0D
            | 0x1C..=0x20
            | 0x85
            | 0xA0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
    )
}

/// C `Py_ISSPACE`: the six ASCII whitespace characters.
fn is_ascii_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// `s.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.strip(chars)`.
pub fn strip_chars<'a>(s: &'a str, chars: &str) -> &'a str {
    s.trim_matches(|c| chars.contains(c))
}

/// `repr(s)` for a `str`. Exact for ASCII and for the non-ASCII whitespace
/// characters (none of which is printable); other non-ASCII characters need
/// the Unicode database and return `Unsupported`.
pub fn repr_str(s: &str) -> PyResult<String> {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        let u = c as u32;
        match c {
            _ if c == quote || c == '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ if u < 0x20 || u == 0x7F => out.push_str(&format!("\\x{:02x}", u)),
            _ if u < 0x7F => out.push(c),
            _ if is_space(c) => {
                if u < 0x100 {
                    out.push_str(&format!("\\x{:02x}", u));
                } else {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            _ => {
                return Err(PyErr::unsupported(
                    "repr() of non-ASCII text needs the Unicode database (PLAN.md D6)",
                ))
            }
        }
    }
    out.push(quote);
    Ok(out)
}

/// `_PyUnicode_TransformDecimalAndSpaceToASCII`, limited to what needs no
/// Unicode database: non-ASCII whitespace becomes ' '. DEL (U+007F) is
/// neither a space nor a digit, so CPython ends the text there with `?`,
/// which no number parser accepts. Any other non-space character from
/// U+0080 up could be a Unicode decimal digit, so it is refused.
fn transform_to_ascii(s: &str) -> PyResult<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        let u = c as u32;
        if u < 127 {
            out.push(u as u8);
        } else if u == 127 {
            out.push(b'?');
            break;
        } else if is_space(c) {
            out.push(b' ');
        } else {
            return Err(PyErr::unsupported(
                "non-ASCII digits in a number need the Unicode database (PLAN.md D6)",
            ));
        }
    }
    Ok(out)
}

/// Length of the longest prefix of `b` that `_Py_dg_strtod` accepts:
/// `[+-]? (digits [. digits*] | . digits) ([eE] [+-]? digits)?`.
fn decimal_prefix_len(b: &[u8]) -> usize {
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        frac_digits = j - (i + 1);
        if int_digits > 0 || frac_digits > 0 {
            i = j;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return 0;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    i
}

fn eq_ignore_case(b: &[u8], i: usize, word: &[u8]) -> bool {
    b.len() >= i + word.len() && b[i..i + word.len()].eq_ignore_ascii_case(word)
}

/// `_Py_parse_inf_or_nan`: returns (value, consumed) or None.
fn parse_inf_or_nan(b: &[u8]) -> Option<(f64, usize)> {
    let mut i = 0;
    let mut negate = false;
    if i < b.len() && b[i] == b'-' {
        negate = true;
        i += 1;
    } else if i < b.len() && b[i] == b'+' {
        i += 1;
    }
    if eq_ignore_case(b, i, b"inf") {
        i += 3;
        if eq_ignore_case(b, i, b"inity") {
            i += 5;
        }
        Some((
            if negate {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            },
            i,
        ))
    } else if eq_ignore_case(b, i, b"nan") {
        i += 3;
        Some((if negate { -f64::NAN } else { f64::NAN }, i))
    } else {
        None
    }
}

/// `float_from_string_inner` + `PyOS_string_to_double` on ASCII bytes;
/// `None` means "could not convert".
fn float_inner(s: &[u8]) -> Option<f64> {
    let mut start = 0;
    let mut last = s.len();
    while start < last && is_ascii_c_space(s[start]) {
        start += 1;
    }
    if start == last {
        return None;
    }
    while start < last - 1 && is_ascii_c_space(s[last - 1]) {
        last -= 1;
    }
    let body = &s[start..last];
    let n = decimal_prefix_len(body);
    let (x, end) = if n > 0 {
        let text = std::str::from_utf8(&body[..n]).ok()?;
        // Rust's parser is correctly rounded (like _Py_dg_strtod) and
        // accepts this grammar; overflow gives inf, underflow 0.
        (text.parse::<f64>().ok()?, n)
    } else {
        parse_inf_or_nan(body)?
    };
    if end != body.len() {
        return None;
    }
    Some(x)
}

/// `float(s)` for a `str`.
pub fn float_from_str(s: &str) -> PyResult<f64> {
    let err = || -> PyErr {
        match repr_str(s) {
            Ok(r) => PyErr::value(format!("could not convert string to float: {}", r)),
            Err(e) => e,
        }
    };
    let bytes = transform_to_ascii(s)?;
    // _Py_string_to_number_with_underscores
    let cleaned: Vec<u8> = if bytes.contains(&b'_') {
        let mut out = Vec::with_capacity(bytes.len());
        let mut prev = 0u8;
        for &c in &bytes {
            if c == 0 {
                // strchr/for loops stop at an embedded NUL: "p != last" error
                return Err(err());
            }
            if c == b'_' {
                if !prev.is_ascii_digit() {
                    return Err(err());
                }
            } else {
                out.push(c);
                if prev == b'_' && !c.is_ascii_digit() {
                    return Err(err());
                }
            }
            prev = c;
        }
        if prev == b'_' {
            return Err(err());
        }
        out
    } else {
        bytes
    };
    float_inner(&cleaned).ok_or_else(err)
}

/// `int(s, 16)`; `Ok(None)` stands for the `ValueError` CPython raises.
pub fn int_from_str_base16(s: &str) -> PyResult<Option<i64>> {
    let b = transform_to_ascii(s)?;
    let mut i = 0;
    while i < b.len() && is_ascii_c_space(b[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && b[i] == b'+' {
        i += 1;
    } else if i < b.len() && b[i] == b'-' {
        neg = true;
        i += 1;
    }
    if i + 1 < b.len() && b[i] == b'0' && (b[i + 1] == b'x' || b[i + 1] == b'X') {
        i += 2;
        if i < b.len() && b[i] == b'_' {
            i += 1;
        }
    }
    if i < b.len() && b[i] == b'_' {
        return Ok(None);
    }
    // The text is checked to the end before the value's size matters: a
    // string CPython rejects is a ValueError, however many digits it has.
    let mut value: i128 = 0;
    let mut too_big = false;
    let mut digits = 0usize;
    let mut prev = 0u8;
    while i < b.len() && (b[i].is_ascii_hexdigit() || b[i] == b'_') {
        if b[i] == b'_' {
            if prev == b'_' {
                return Ok(None);
            }
        } else {
            digits += 1;
            if !too_big {
                let d = (b[i] as char).to_digit(16).unwrap_or(0) as i128;
                value = value * 16 + d;
                too_big = value > i64::MAX as i128 + 1;
            }
        }
        prev = b[i];
        i += 1;
    }
    if prev == b'_' || digits == 0 {
        return Ok(None);
    }
    while i < b.len() && is_ascii_c_space(b[i]) {
        i += 1;
    }
    if i != b.len() {
        return Ok(None);
    }
    if too_big {
        return Err(PyErr::unsupported(
            "integer beyond the 64-bit range (PLAN.md D2)",
        ));
    }
    let v = if neg { -value } else { value };
    i64::try_from(v)
        .map(Some)
        .map_err(|_| PyErr::unsupported("integer beyond the 64-bit range (PLAN.md D2)"))
}

/// `s.split(sep)` with an explicit separator.
pub fn split<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    s.split(sep).collect()
}

/// Lines as Python's universal-newline text reading returns them
/// (`readlines()` on a file opened with `newline=None`): `\r\n` and `\r`
/// become `\n`; each line keeps its terminator.
pub fn readlines_universal(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                cur.push('\n');
                lines.push(std::mem::take(&mut cur));
            }
            '\n' => {
                cur.push('\n');
                lines.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats() {
        assert_eq!(float_from_str(" 1e5 ").unwrap(), 100000.0);
        assert_eq!(float_from_str("1_000").unwrap(), 1000.0);
        assert!(float_from_str("1__0").is_err());
        assert!(float_from_str("1e").is_err());
        assert!(float_from_str("_1").is_err());
        assert!(float_from_str("1_").is_err());
        assert!(float_from_str("1_.5").is_err());
        assert_eq!(float_from_str("-0").unwrap().to_bits(), (-0.0f64).to_bits());
        assert_eq!(float_from_str("InFiNiTy").unwrap(), f64::INFINITY);
        assert!(float_from_str("-nan").unwrap().is_nan());
        assert!(float_from_str("infin").is_err());
        assert_eq!(float_from_str(".5").unwrap(), 0.5);
        assert_eq!(float_from_str("5.").unwrap(), 5.0);
        assert!(float_from_str(".").is_err());
        assert!(float_from_str("").is_err());
        assert_eq!(float_from_str("1e999").unwrap(), f64::INFINITY);
        assert_eq!(
            float_from_str("abc").unwrap_err().msg,
            "could not convert string to float: 'abc'"
        );
        assert_eq!(float_from_str("\u{3000}2\u{a0}").unwrap(), 2.0);
        assert_eq!(
            float_from_str("1_\x7f").unwrap_err().msg,
            "could not convert string to float: '1_\\x7f'"
        );
        assert_eq!(
            float_from_str("\x7f").unwrap_err().msg,
            "could not convert string to float: '\\x7f'"
        );
    }

    #[test]
    fn hex_ints() {
        assert_eq!(int_from_str_base16("14").unwrap(), Some(0x14));
        assert_eq!(int_from_str_base16("0x14").unwrap(), Some(0x14));
        assert_eq!(int_from_str_base16("-0X_1_4").unwrap(), Some(-0x14));
        assert_eq!(int_from_str_base16("--").unwrap(), None);
        assert_eq!(int_from_str_base16("").unwrap(), None);
        assert_eq!(int_from_str_base16("1__4").unwrap(), None);
        assert_eq!(int_from_str_base16("0x").unwrap(), None);
        assert_eq!(int_from_str_base16(" 1f\t").unwrap(), Some(0x1f));
        // ValueError in CPython, however long: checked before the size
        assert_eq!(int_from_str_base16("ffffffffffffffffffff_").unwrap(), None);
        assert_eq!(int_from_str_base16("ffffffffffffffffffffg").unwrap(), None);
        assert!(int_from_str_base16("ffffffffffffffffffff").is_err());
        assert_eq!(
            int_from_str_base16("-0x8000000000000000").unwrap(),
            Some(i64::MIN)
        );
        assert!(int_from_str_base16("0x8000000000000000").is_err());
        // DEL ends the text (CPython writes '?'), even before a non-ASCII char
        assert_eq!(int_from_str_base16("1\x7f").unwrap(), None);
        assert_eq!(int_from_str_base16("1\x7f\u{661}").unwrap(), None);
    }

    #[test]
    fn reprs() {
        assert_eq!(repr_str("a'b").unwrap(), "\"a'b\"");
        assert_eq!(repr_str("a'\"b").unwrap(), "'a\\'\"b'");
        assert_eq!(
            repr_str("\t\x01\u{a0}\u{3000}").unwrap(),
            "'\\t\\x01\\xa0\\u3000'"
        );
    }

    #[test]
    fn universal_newlines() {
        assert_eq!(
            readlines_universal("a\r\nb\rc\nd"),
            vec!["a\n", "b\n", "c\n", "d"]
        );
        assert_eq!(readlines_universal(""), Vec::<String>::new());
    }
}
