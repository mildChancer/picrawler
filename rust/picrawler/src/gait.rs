//! Section 3: `Picrawler.MoveList`, the gait tables.
//!
//! Each Python `@property` is a method returning freshly built frames; the
//! decorators `check_stand` and `normal_action(mode)` are methods taking the
//! undecorated gait as a closure, applied in the same order as the Python
//! decorator stack. Values keep Python's int/float types (PLAN.md Q23).

use crate::py::math::{atan, cos, sin, sqrt, PI};
use crate::py::text::repr_str;
use crate::py::{n, Int, Num, PyErr, PyExc, PyResult, N};
use std::sync::OnceLock;

/// One frame: a coordinate per leg, `[leg0, leg1, leg2, leg3]`.
pub type Frame = Vec<[Num; 3]>;

pub const LENGTH_SIDE: Num = Int(77);
pub const X_DEFAULT: Num = Int(45);
pub const X_TURN: Num = Int(70);
pub const X_START: Num = Int(0);
pub const Y_DEFAULT: Num = Int(45);
pub const Y_TURN: Num = Int(130);
pub const Y_WAVE: Num = Int(120);
pub const Y_START: Num = Int(0);
pub const Z_DEFAULT: Num = Int(-50);
pub const Z_UP: Num = Int(-30);
pub const Z_WAVE: Num = Int(60);
pub const Z_TURN: Num = Int(-40);
pub const Z_PUSH: Num = Int(-76);

/// Class attributes Python computes when the class body runs.
#[derive(Clone, Copy, Debug)]
pub struct Derived {
    pub temp_a: Num,
    pub temp_b: Num,
    pub temp_c: Num,
    pub temp_alpha: Num,
    pub turn_x1: Num,
    pub turn_y1: Num,
    pub turn_x0: Num,
    pub turn_y0: Num,
}

fn compute_derived() -> PyResult<Derived> {
    // TEMP_A = math.sqrt(pow(2 * X_DEFAULT + LENGTH_SIDE, 2) + pow(Y_DEFAULT, 2))
    let temp_a = sqrt((n(2) * X_DEFAULT + LENGTH_SIDE).pow(2) + n(Y_DEFAULT).pow(2)).get()?;
    // TEMP_B = 2 * (Y_START + Y_DEFAULT) + LENGTH_SIDE
    let temp_b = (n(2) * (Y_START + Y_DEFAULT) + LENGTH_SIDE).get()?;
    // TEMP_C = math.sqrt(pow(2 * X_DEFAULT + LENGTH_SIDE, 2)
    //                    + pow(2 * Y_START + Y_DEFAULT + LENGTH_SIDE, 2))
    let temp_c = sqrt(
        (n(2) * X_DEFAULT + LENGTH_SIDE).pow(2) + (n(2) * Y_START + Y_DEFAULT + LENGTH_SIDE).pow(2),
    )
    .get()?;
    // TEMP_ALPHA = math.acos((pow(TEMP_A, 2) + pow(TEMP_B, 2) - pow(TEMP_C, 2))
    //                        / 2 / TEMP_A / TEMP_B)
    let temp_alpha =
        acos_n((n(temp_a).pow(2) + n(temp_b).pow(2) - n(temp_c).pow(2)) / 2 / temp_a / temp_b)
            .get()?;
    // TURN_X1 = (TEMP_A - LENGTH_SIDE) / 2
    let turn_x1 = ((temp_a - LENGTH_SIDE) / 2).get()?;
    // TURN_Y1 = Y_START + Y_DEFAULT / 2
    let turn_y1 = (Y_START + Y_DEFAULT / 2).get()?;
    // TURN_X0 = TURN_X1 - TEMP_B * math.cos(TEMP_ALPHA)
    let turn_x0 = (turn_x1 - temp_b * cos(temp_alpha)).get()?;
    // TURN_Y0 = TEMP_B * math.sin(TEMP_ALPHA) - TURN_Y1 - LENGTH_SIDE
    let turn_y0 = (temp_b * sin(temp_alpha) - turn_y1 - LENGTH_SIDE).get()?;
    Ok(Derived {
        temp_a,
        temp_b,
        temp_c,
        temp_alpha,
        turn_x1,
        turn_y1,
        turn_x0,
        turn_y0,
    })
}

fn acos_n(x: N) -> N {
    crate::py::math::acos(x)
}

/// The derived class attributes (computed once, with the run-time libm).
pub fn derived() -> &'static Derived {
    static D: OnceLock<Derived> = OnceLock::new();
    D.get_or_init(|| compute_derived().expect("MoveList class attributes are finite"))
}

/// `[x, y, z]`, evaluated left to right like a Python list display.
fn leg(x: impl Into<N>, y: impl Into<N>, z: impl Into<N>) -> PyResult<[Num; 3]> {
    let x = x.into().get()?;
    let y = y.into().get()?;
    let z = z.into().get()?;
    Ok([x, y, z])
}

/// The 16 gait properties `MoveList[name]` can return.
pub const GAITS: [&str; 16] = [
    "sit",
    "stand",
    "ready",
    "forward",
    "backward",
    "turn_left",
    "turn_right",
    "push_up",
    "wave",
    "look_left",
    "look_right",
    "turn_left_angle",
    "turn_right_angle",
    "look_up",
    "look_down",
    "dance",
];

/// Whether `move_list[item]` is a gait (`' '` and `'_'` are the same).
pub fn is_gait(item: &str) -> bool {
    GAITS.contains(&item.replace(' ', "_").as_str())
}

/// Every other attribute a `MoveList` instance has (`dir(MoveList())` on
/// CPython 3.13). `MoveList[name]` would return these objects, which the
/// port does not model (PLAN.md D3).
const OTHER_ATTRS: &[&str] = &[
    "LENGTH_SIDE",
    "TEMP_A",
    "TEMP_ALPHA",
    "TEMP_B",
    "TEMP_C",
    "TURN_X0",
    "TURN_X1",
    "TURN_Y0",
    "TURN_Y1",
    "X_DEFAULT",
    "X_START",
    "X_TURN",
    "Y_DEFAULT",
    "Y_START",
    "Y_TURN",
    "Y_WAVE",
    "Z_DEFAULT",
    "Z_PUSH",
    "Z_TURN",
    "Z_UP",
    "Z_WAVE",
    "__class__",
    "__class_getitem__",
    "__contains__",
    "__delattr__",
    "__delitem__",
    "__dict__",
    "__dir__",
    "__doc__",
    "__eq__",
    "__firstlineno__",
    "__format__",
    "__ge__",
    "__getattribute__",
    "__getitem__",
    "__getstate__",
    "__gt__",
    "__hash__",
    "__init__",
    "__init_subclass__",
    "__ior__",
    "__iter__",
    "__le__",
    "__len__",
    "__lt__",
    "__module__",
    "__ne__",
    "__new__",
    "__or__",
    "__reduce__",
    "__reduce_ex__",
    "__repr__",
    "__reversed__",
    "__ror__",
    "__setattr__",
    "__setitem__",
    "__sizeof__",
    "__static_attributes__",
    "__str__",
    "__subclasshook__",
    "__weakref__",
    "angle",
    "check_stand",
    "clear",
    "copy",
    "fromkeys",
    "get",
    "is_sit",
    "is_stand",
    "items",
    "keys",
    "move_body_absolute",
    "normal_action",
    "pop",
    "popitem",
    "ready_state",
    "recovery_step",
    "rotate_body_absolute_x",
    "rotate_body_absolute_y",
    "setdefault",
    "stand_position",
    "to_rad",
    "turn_angle_coord",
    "update",
    "values",
    "z_current",
];

/// Python's hard keywords: `self.<keyword>` is a syntax error.
const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

fn is_plain_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `Picrawler.MoveList`: gait tables plus the state they depend on.
#[derive(Clone, Debug)]
pub struct MoveList {
    pub z_current: Num,
    pub stand_position: Num,
    pub ready_state: Num,
    pub angle: Num,
    /// [`crate::crawler::Fixes::library_fixes`]: the `turn_right` leg (Q1)
    /// and the lookup of unknown names (D3).
    pub library_fixes: bool,
}

impl Default for MoveList {
    fn default() -> Self {
        MoveList::new(true)
    }
}

impl MoveList {
    pub fn new(library_fixes: bool) -> MoveList {
        MoveList {
            z_current: Z_UP,
            stand_position: Int(0),
            ready_state: Int(0),
            angle: Int(30),
            library_fixes,
        }
    }

    /// `move_list[item]`.
    ///
    /// Gait names return their frames. With `library_fixes` any other name
    /// is a `KeyError`. The original is `eval("self.%s" % item.replace(" ",
    /// "_"))`: other plain names raise `AttributeError`, and names that
    /// Python would resolve to another attribute or evaluate as an
    /// expression are `Unsupported`.
    pub fn get(&mut self, item: &str) -> PyResult<Vec<Frame>> {
        let key = item.replace(' ', "_");
        match key.as_str() {
            "sit" => self.sit(),
            "stand" => self.stand(),
            "ready" => self.ready(),
            "forward" => self.forward(),
            "backward" => self.backward(),
            "turn_left" => self.turn_left(),
            "turn_right" => self.turn_right(),
            "push_up" => self.push_up(),
            "wave" => self.wave(),
            "look_left" => self.look_left(),
            "look_right" => self.look_right(),
            "turn_left_angle" => self.turn_left_angle(),
            "turn_right_angle" => self.turn_right_angle(),
            "look_up" => self.look_up(),
            "look_down" => self.look_down(),
            "dance" => self.dance(),
            _ if self.library_fixes => Err(PyErr::new(PyExc::KeyError, repr_str(item)?)),
            _ => {
                if is_plain_identifier(&key)
                    && !KEYWORDS.contains(&key.as_str())
                    && !OTHER_ATTRS.contains(&key.as_str())
                {
                    Err(PyErr::new(
                        PyExc::AttributeError,
                        format!("'MoveList' object has no attribute '{}'", key),
                    ))
                } else {
                    Err(PyErr::unsupported(format!(
                        "MoveList[{:?}] is neither a gait nor an unknown plain name (PLAN.md D3)",
                        item
                    )))
                }
            }
        }
    }

    pub fn is_sit(&self) -> bool {
        self.z_current.py_eq(Z_UP)
    }

    pub fn is_stand(&self) -> bool {
        self.z_current.py_eq(Z_DEFAULT)
    }

    /// The `check_stand` decorator.
    fn check_stand(
        &mut self,
        func: impl FnOnce(&mut Self) -> PyResult<Vec<Frame>>,
    ) -> PyResult<Vec<Frame>> {
        let mut action = Vec::new();
        if !self.is_stand() {
            action.extend(self.stand()?);
        }
        action.extend(func(self)?);
        Ok(action)
    }

    /// The `normal_action(mode)` decorator: when `stand_position != 0`, swap
    /// legs `[1,0,3,2]` (mode 0) or `[2,3,0,1]` (mode 1) in every frame.
    fn normal_action(
        &mut self,
        mode: u8,
        func: impl FnOnce(&mut Self) -> PyResult<Vec<Frame>>,
    ) -> PyResult<Vec<Frame>> {
        if self.stand_position.py_eq(Int(0)) {
            return func(self);
        }
        let temp = func(self)?;
        let mut action = Vec::with_capacity(temp.len());
        for step in temp {
            let new_step = if mode == 0 {
                vec![step[1], step[0], step[3], step[2]]
            } else {
                vec![step[2], step[3], step[0], step[1]]
            };
            action.push(new_step);
        }
        Ok(action)
    }

    pub fn sit(&mut self) -> PyResult<Vec<Frame>> {
        self.normal_action(0, |s| {
            s.z_current = Z_UP;
            let zc = s.z_current;
            Ok(vec![vec![
                leg(X_DEFAULT, Y_DEFAULT, zc)?,
                leg(X_TURN, Y_START, zc)?,
                leg(X_TURN, Y_START, zc)?,
                leg(X_DEFAULT, Y_DEFAULT, zc)?,
            ]])
        })
    }

    pub fn stand(&mut self) -> PyResult<Vec<Frame>> {
        self.normal_action(0, |s| {
            let mut stand = Vec::new();
            if s.ready_state.py_eq(Int(0)) {
                stand.extend(s.ready()?);
            }
            s.z_current = Z_DEFAULT;
            let zc = s.z_current;
            for k in [0.35, 0.55, 0.75, 0.9] {
                stand.push(vec![
                    leg(X_DEFAULT, Y_DEFAULT, zc * k)?,
                    leg(X_DEFAULT, Y_START, zc * k)?,
                    leg(X_DEFAULT, Y_START, zc * k)?,
                    leg(X_DEFAULT, Y_DEFAULT, zc * k)?,
                ]);
            }
            stand.push(vec![
                leg(X_DEFAULT, Y_DEFAULT, zc)?,
                leg(X_DEFAULT, Y_START, zc)?,
                leg(X_DEFAULT, Y_START, zc)?,
                leg(X_DEFAULT, Y_DEFAULT, zc)?,
            ]);
            Ok(stand)
        })
    }

    pub fn ready(&mut self) -> PyResult<Vec<Frame>> {
        let zc = self.z_current;
        let ready = vec![vec![
            leg(X_DEFAULT, Y_DEFAULT, zc)?,
            leg(X_TURN, Y_START, zc)?,
            leg(X_TURN, Y_START, zc)?,
            leg(X_DEFAULT, Y_DEFAULT, zc)?,
        ]];
        self.ready_state = Int(1);
        Ok(ready)
    }

    pub fn forward(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(0, |s| {
                let zc = s.z_current;
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, yd * 2, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, yd * 2, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd * 2, zc)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd * 2, zu)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                ])
            })
        })
    }

    pub fn backward(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(0, |s| {
                let zc = s.z_current;
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd * 2, zu)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd * 2, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd * 2, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                    vec![
                        leg(xd, yd * 2, zu)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                    vec![
                        leg(xt, ys, zu)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                ])
            })
        })
    }

    pub fn turn_left(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(1, |s| {
                let zc = s.z_current;
                let d = derived();
                let (x1, y1, x0, y0) = (d.turn_x1, d.turn_y1, d.turn_x0, d.turn_y0);
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x1, y1, zc)?,
                        leg(x0, y0, zu)?,
                        leg(x0, y0, zc)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x1, y1, zc)?,
                        leg(x0, y0, zc)?,
                        leg(x0, y0, zc)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x1, y1, zc)?,
                        leg(x0, y0, zc)?,
                        leg(x0, y0, zu)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                ])
            })
        })
    }

    pub fn turn_right(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(1, |s| {
                let zc = s.z_current;
                let d = derived();
                let (x1, y1, x0, y0) = (d.turn_x1, d.turn_y1, d.turn_x0, d.turn_y0);
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                // The original uses TURN_X1 as leg 4's y coordinate in frames 2-4
                // (PLAN.md Q1).
                let leg4_y = if s.library_fixes { y1 } else { x1 };
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(x0, y0, zc)?,
                        leg(x0, y0, zu)?,
                        leg(x1, y1, zc)?,
                        leg(x1, leg4_y, zc)?,
                    ],
                    vec![
                        leg(x0, y0, zc)?,
                        leg(x0, y0, zc)?,
                        leg(x1, y1, zc)?,
                        leg(x1, leg4_y, zc)?,
                    ],
                    vec![
                        leg(x0, y0, zu)?,
                        leg(x0, y0, zc)?,
                        leg(x1, y1, zc)?,
                        leg(x1, leg4_y, zc)?,
                    ],
                    vec![
                        leg(xt, ys, zu)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                ])
            })
        })
    }

    pub fn push_up(&mut self) -> PyResult<Vec<Frame>> {
        let mut push_up = Vec::new();
        if !self.is_sit() {
            push_up.extend(self.sit()?);
        }
        let (xt, ys, zt, xs, yt, zp) = (X_TURN, Y_START, Z_TURN, X_START, Y_TURN, Z_PUSH);
        push_up.extend([
            vec![
                leg(xt, ys, zt)?,
                leg(xt, ys, zt)?,
                leg(xs, yt, zt)?,
                leg(xs, yt, zt)?,
            ],
            vec![
                leg(xt, ys, zp)?,
                leg(xt, ys, zp)?,
                leg(xs, yt, zt)?,
                leg(xs, yt, zt)?,
            ],
            vec![
                leg(xt, ys, zt)?,
                leg(xt, ys, zt)?,
                leg(xs, yt, zt)?,
                leg(xs, yt, zt)?,
            ],
            vec![
                leg(xt, ys, zp)?,
                leg(xt, ys, zp)?,
                leg(xs, yt, zt)?,
                leg(xs, yt, zt)?,
            ],
            vec![
                leg(xt, ys, zt)?,
                leg(xt, ys, zt)?,
                leg(xs, yt, zt)?,
                leg(xs, yt, zt)?,
            ],
            vec![
                leg(xt, ys, zp)?,
                leg(xt, ys, zp)?,
                leg(xs, yt, zt)?,
                leg(xs, yt, zt)?,
            ],
            vec![
                leg(xt, ys, zt)?,
                leg(xt, ys, zt)?,
                leg(xs, yt, zt)?,
                leg(xs, yt, zt)?,
            ],
        ]);
        let zc = self.z_current;
        let (xd, yd) = (X_DEFAULT, Y_DEFAULT);
        if self.stand_position.py_eq(Int(0)) {
            push_up.push(vec![
                leg(xd, yd, zc)?,
                leg(xt, ys, zc)?,
                leg(xt, ys, zc)?,
                leg(xd, yd, zc)?,
            ]);
        } else {
            push_up.push(vec![
                leg(xt, ys, zc)?,
                leg(xd, yd, zc)?,
                leg(xd, yd, zc)?,
                leg(xt, ys, zc)?,
            ]);
        }
        Ok(push_up)
    }

    pub fn wave(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(0, |s| {
                let zc = s.z_current;
                let (xd, xt, xs, yd, ys, yw, zu, zw) = (
                    X_DEFAULT, X_TURN, X_START, Y_DEFAULT, Y_START, Y_WAVE, Z_UP, Z_WAVE,
                );
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xs, yw, zw)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xs, yw, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xs, yw, zw)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xs, yw, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xs, yw, zw)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xs, yw, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                ])
            })
        })
    }

    pub fn look_left(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(1, |s| {
                let li = s.turn_angle_coord(s.angle)?;
                let zc = s.z_current;
                let temp_x1 = [li[0], li[1], zc];
                let temp_x2 = [li[2], li[3], zc];
                let temp_x3 = [li[4], li[5], zc];
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![temp_x1, temp_x2, leg(xt, ys, zu)?, temp_x3],
                ])
            })
        })
    }

    pub fn look_right(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(1, |s| {
                let li = s.turn_angle_coord(s.angle)?;
                let zc = s.z_current;
                let temp_x1 = [li[0], li[1], zc];
                let temp_x2 = [li[2], li[3], zc];
                let temp_x3 = [li[4], li[5], zc];
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![temp_x3, leg(xt, ys, zu)?, temp_x2, temp_x1],
                ])
            })
        })
    }

    pub fn turn_left_angle(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(1, |s| {
                let [x1, y1, x2, y2, x3, y3] = s.turn_angle_coord(s.angle)?;
                let zc = s.z_current;
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xd, ys, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x2, y2, zc)?,
                        leg(xt, ys, zu)?,
                        leg(x3, y3, zc)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x2, y2, zc)?,
                        leg(xd, yd, zc)?,
                        leg(x3, y3, zc)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x2, y2, zc)?,
                        leg(xd, yd, zc)?,
                        leg(x3, y3, zu)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x2, y2, zc)?,
                        leg(xt, yd, zc)?,
                        leg(xt, ys, zu)?,
                    ],
                    vec![
                        leg(x1, y1, zc)?,
                        leg(x2, y2, zc)?,
                        leg(xt, yd, zc)?,
                        leg(xd, ys, zc)?,
                    ],
                ])
            })
        })
    }

    pub fn turn_right_angle(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(1, |s| {
                let [x1, y1, x2, y2, x3, y3] = s.turn_angle_coord(s.angle)?;
                let zc = s.z_current;
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![
                    vec![
                        leg(xd, yd, zc)?,
                        leg(xt, ys, zu)?,
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                    ],
                    vec![
                        leg(x3, y3, zc)?,
                        leg(xt, ys, zu)?,
                        leg(x2, y2, zc)?,
                        leg(x1, y1, zc)?,
                    ],
                    vec![
                        leg(x3, y3, zc)?,
                        leg(xd, yd, zc)?,
                        leg(x2, y2, zc)?,
                        leg(x1, y1, zc)?,
                    ],
                    vec![
                        leg(x3, y3, zu)?,
                        leg(xd, yd, zc)?,
                        leg(x2, y2, zc)?,
                        leg(x1, y1, zc)?,
                    ],
                    vec![
                        leg(xt, ys, zu)?,
                        leg(xd, yd, zc)?,
                        leg(x2, y2, zc)?,
                        leg(x1, y1, zc)?,
                    ],
                    vec![
                        leg(xd, ys, zc)?,
                        leg(xd, yd, zc)?,
                        leg(x2, y2, zc)?,
                        leg(x1, y1, zc)?,
                    ],
                ])
            })
        })
    }

    pub fn look_up(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(0, |_| {
                let (xd, xt, yd, ys, zd, zu) =
                    (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_DEFAULT, Z_UP);
                Ok(vec![vec![
                    leg(xd, yd, zd)?,
                    leg(xd, ys, zd)?,
                    leg(xt, ys, zu)?,
                    leg(xd, yd, zu)?,
                ]])
            })
        })
    }

    pub fn look_down(&mut self) -> PyResult<Vec<Frame>> {
        self.check_stand(|s| {
            s.normal_action(0, |s| {
                let zc = s.z_current;
                let (xd, xt, yd, ys, zu) = (X_DEFAULT, X_TURN, Y_DEFAULT, Y_START, Z_UP);
                Ok(vec![vec![
                    leg(xd, yd, zu)?,
                    leg(xt, ys, zu)?,
                    leg(xd, ys, zc)?,
                    leg(xd, yd, zc)?,
                ]])
            })
        })
    }

    /// `MoveList.turn_angle_coord(angle)` -> `[x1, y1, x2, y2, x3, y3]`.
    pub fn turn_angle_coord(&self, angle: Num) -> PyResult<[Num; 6]> {
        let half = || LENGTH_SIDE / 2;
        let a = atan(Y_DEFAULT / (X_DEFAULT + half())).get()?;
        let angle1 = (a / PI * 180).get()?;
        let r1 = sqrt(n(Y_DEFAULT).pow(2) + (X_DEFAULT + half()).pow(2)).get()?;
        let x1 = (r1 * cos((angle1 - angle) * PI / 180) - half()).get()?;
        let y1 = (r1 * sin((angle1 - angle) * PI / 180)).get()?;

        let x2 = ((X_DEFAULT + half()) * cos(angle * PI / 180) - half()).get()?;
        let y2 = ((X_DEFAULT + half()) * sin(angle * PI / 180)).get()?;

        let b = atan((X_DEFAULT + half()) / (Y_DEFAULT + LENGTH_SIDE)).get()?;
        let angle2 = (b / PI * 180).get()?;
        let r2 = sqrt((X_DEFAULT + half()).pow(2) + (Y_DEFAULT + LENGTH_SIDE).pow(2)).get()?;
        let x3 = (r2 * sin((angle2 - angle) * PI / 180) - half()).get()?;
        let y3 = (r2 * cos((angle2 - angle) * PI / 180) - LENGTH_SIDE).get()?;

        let x3 = (x3 + 10).get()?;
        Ok([x1, y1, x2, y2, x3, y3])
    }

    /// `MoveList.rotate_body_absolute_x(degree_x)`.
    pub fn rotate_body_absolute_x(&self, degree_x: Num) -> PyResult<Frame> {
        let degree_x = (degree_x * PI / 180).get()?;
        let dz = ((LENGTH_SIDE / 2 + Y_DEFAULT) * sin(degree_x)).get()?;
        let dy = ((LENGTH_SIDE / 2 + Y_DEFAULT) * (1 - cos(degree_x))).get()?;
        let (xd, yd, zd) = (X_DEFAULT, Y_DEFAULT, Z_DEFAULT);
        Ok(vec![
            leg(xd, yd - dy, zd + dz)?,
            leg(xd, yd - dy, zd - dz)?,
            leg(xd, yd - dy, zd - dz)?,
            leg(xd, yd - dy, zd + dz)?,
        ])
    }

    /// `MoveList.rotate_body_absolute_y(degree_y)`.
    pub fn rotate_body_absolute_y(&self, degree_y: Num) -> PyResult<Frame> {
        let degree_y = (degree_y * PI / 180).get()?;
        let dz = ((LENGTH_SIDE / 2 + X_DEFAULT) * sin(degree_y)).get()?;
        let dx = ((LENGTH_SIDE / 2 + X_DEFAULT) * (1 - cos(degree_y))).get()?;
        let (xd, yd, zd) = (X_DEFAULT, Y_DEFAULT, Z_DEFAULT);
        Ok(vec![
            leg(xd - dx, yd, zd + dz)?,
            leg(xd - dx, yd, zd + dz)?,
            leg(xd - dx, yd, zd - dz)?,
            leg(xd - dx, yd, zd - dz)?,
        ])
    }

    /// `MoveList.move_body_absolute(x, y, z)`.
    pub fn move_body_absolute(&self, x: Num, y: Num, z: Num) -> PyResult<Frame> {
        let (xd, yd, zt) = (X_DEFAULT, Y_DEFAULT, Z_TURN);
        Ok(vec![
            leg(xd - x, yd - y, zt - z)?,
            leg(xd + x, yd - y, zt - z)?,
            leg(xd + x, yd + y, zt - z)?,
            leg(xd - x, yd + y, zt - z)?,
        ])
    }

    /// `MoveList.to_rad(deg)`.
    pub fn to_rad(&self, deg: Num) -> PyResult<Num> {
        (deg * PI / 180).get()
    }

    fn circle(&self, i: i64) -> PyResult<(Num, Num)> {
        // 40 * math.sin(self.to_rad(i)), 40 * math.cos(self.to_rad(i))
        let s = (40 * sin(self.to_rad(Int(i as i128))?)).get()?;
        let c = (40 * cos(self.to_rad(Int(i as i128))?)).get()?;
        Ok((s, c))
    }

    pub fn dance(&mut self) -> PyResult<Vec<Frame>> {
        let mut dance = Vec::new();
        if !self.is_sit() {
            dance.extend(self.sit()?);
        }
        let zc = self.z_current;
        let (xd, yd) = (X_DEFAULT, Y_DEFAULT);
        dance.push(vec![
            leg(xd, yd, zc)?,
            leg(xd, yd, zc)?,
            leg(xd, yd, zc)?,
            leg(xd, yd, zc)?,
        ]);
        for i in (0..360).step_by(5) {
            let (s, c) = self.circle(i)?;
            dance.push(self.move_body_absolute(s, c, Int(0))?);
        }
        for i in (1..=360).rev().step_by(5) {
            let (s, c) = self.circle(i)?;
            dance.push(self.move_body_absolute(s, c, Int(0))?);
        }
        dance.push(self.rotate_body_absolute_x(Int(-20))?);
        dance.push(self.rotate_body_absolute_x(Int(20))?);
        dance.push(self.move_body_absolute(Int(0), Int(0), Int(0))?);
        dance.push(self.rotate_body_absolute_y(Int(-20))?);
        dance.push(self.rotate_body_absolute_y(Int(20))?);
        for j in 0..3i64 {
            for i in (0..360).step_by(3) {
                let (s, c) = self.circle(i)?;
                let z = ((n(i) / 360.0 + j) * 15).get()?;
                dance.push(self.move_body_absolute(s, c, z)?);
            }
        }
        for j in (1..=3i64).rev() {
            for i in (0..360).step_by(3) {
                let (s, c) = self.circle(i)?;
                let z = ((n(360 - i) / 360.0 + j - 1) * 15).get()?;
                dance.push(self.move_body_absolute(s, c, z)?);
            }
        }
        dance.push(self.move_body_absolute(Int(0), Int(0), Int(0))?);
        Ok(dance)
    }
}
