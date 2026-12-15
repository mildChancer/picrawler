//! Section 2: leg kinematics (`Picrawler.coord2polar`, `polar2coord`,
//! `limit`, `limit_angle`), transcribed statement by statement.

use crate::cell::LegCell;
use crate::py::math::{acos, atan2, cos, mpow, sin, sqrt, PI};
use crate::py::{n, py_max2, py_min2, Float, Int, Num, PyResult};

/// Leg segment lengths in mm (`Picrawler.A`, `B`, `C`).
pub const A: i64 = 48;
pub const B: i64 = 78;
pub const C: i64 = 33;

/// `Picrawler.coord2polar(coord)`: leg-tip coordinate to `[alpha, beta,
/// gamma]` (rounded to 4 decimals). Like Python, it appends the (possibly
/// rescaled) coordinate to `coord_temp` as a new list (PLAN.md Q9).
pub fn coord2polar(coord: [Num; 3], coord_temp: &mut Vec<LegCell>) -> PyResult<[Num; 3]> {
    let [mut x, mut y, mut z] = coord;

    // L = math.sqrt(x**2+y**2+z**2)
    let mut l = sqrt(n(x).pow2() + n(y).pow2() + n(z).pow2()).get()?;
    if l.py_eq(Int(0)) {
        l = Float(0.1);
    }
    if l.py_lt(Int(C as i128)) {
        let temp = (n(C) / l).get()?;
        x = (temp * x).get()?;
        y = (temp * y).get()?;
        z = (temp * z).get()?;
    } else if l.py_gt((n(A) + B + C).get()?) {
        let temp = ((n(A) + B + C) / l).get()?;
        x = (temp * x).get()?;
        y = (temp * y).get()?;
        z = (temp * z).get()?;
    }

    coord_temp.push(LegCell::new([x, y, z]));

    let w = sqrt(mpow(x, 2) + mpow(y, 2)).get()?;
    let v = (w - C).get()?;
    let u = sqrt(mpow(z, 2) + mpow(v, 2)).get()?;
    let u = py_max2(Int(30), py_min2(Float(91.58), u));
    let cos_angle1 = ((n(B).pow2() + n(A).pow2() - n(u).pow2()) / (n(2) * B * A)).get()?;
    let beta = acos(cos_angle1).get()?;

    let angle1 = atan2(z, v).get()?;
    let angle2 = acos((n(A).pow2() + n(u).pow2() - n(B).pow2()) / (n(2) * A * u)).get()?;
    let alpha = (angle2 + angle1).get()?;

    let gamma = atan2(y, x).get()?;

    let alpha = (90 - alpha / PI * 180).get()?;
    let beta = (beta / PI * 180 - 90).get()?;
    let gamma = (-(gamma / PI * 180 - 45)).get()?;

    Ok([
        alpha.round_nd(4)?,
        beta.round_nd(4)?,
        gamma.round_nd(4)?,
    ])
}

/// `Picrawler.polar2coord(angles)`: servo angles back to a leg-tip
/// coordinate (rounded to 4 decimals).
pub fn polar2coord(angles: [Num; 3]) -> PyResult<[Num; 3]> {
    let [alpha, beta, gamma] = angles;

    let l1 =
        sqrt(n(A).pow2() + n(B).pow2() - n(2) * A * B * cos((90 + alpha) / 180 * PI)).get()?;
    let angle = (acos((n(A).pow2() + n(l1).pow2() - n(B).pow2()) / (n(2) * A * l1)) * 180 / PI)
        .get()?;
    let angle = (90 - beta - angle).get()?;
    let l = (l1 * cos(angle * PI / 180) + C).get()?;

    let x = (l * sin((45 + gamma) * PI / 180)).get()?;
    let y = (l * cos((45 + gamma) * PI / 180)).get()?;
    let z = (l1 * sin(angle * PI / 180)).get()?;

    Ok([x.round_nd(4)?, y.round_nd(4)?, z.round_nd(4)?])
}

/// `Picrawler.limit(min, max, x)`.
pub fn limit(min: Num, max: Num, x: Num) -> Num {
    if x.py_gt(max) {
        max
    } else if x.py_lt(min) {
        min
    } else {
        x
    }
}

/// `Picrawler.limit_angle(angles)`: clamp to the servo ranges; the flag says
/// whether anything was clamped (NaN counts as clamped, PLAN.md Q11).
pub fn limit_angle(angles: [Num; 3]) -> (bool, [Num; 3]) {
    let [mut alpha, mut beta, mut gamma] = angles;
    let mut limit_flag = false;
    let temp = limit(Int(-90), Int(90), alpha);
    if temp.py_ne(alpha) {
        alpha = temp;
        limit_flag = true;
    }
    let temp = limit(Int(-10), Int(90), beta);
    if temp.py_ne(beta) {
        beta = temp;
        limit_flag = true;
    }
    let temp = limit(Int(-60), Int(60), gamma);
    if temp.py_ne(gamma) {
        gamma = temp;
        limit_flag = true;
    }
    (limit_flag, [alpha, beta, gamma])
}
