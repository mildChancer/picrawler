//! Python list identity.
//!
//! The Python code shares leg lists (`[x, y, z]`) between `current_coord`,
//! `coord_temp`, `step_list`, custom actions, caller lists and the mutable
//! default arguments, and mutates them in place (`cali_helper_web`). That
//! sharing is observable, so legs are shared cells here: cloning a
//! [`LegCell`] is the Rust spelling of "another reference to the same Python
//! list". Outer lists (frames, step lists) are plain `Vec`s because the
//! Python code always copies them before storing them (PLAN.md D7/D8).

use crate::py::{py_index, Num, PyErr, PyResult};
use std::sync::{Arc, Mutex, MutexGuard};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A shared, mutable Python list of three numbers (one leg's `[x, y, z]`).
#[derive(Clone, Debug)]
pub struct LegCell(Arc<Mutex<[Num; 3]>>);

impl LegCell {
    /// A new list object.
    pub fn new(v: [Num; 3]) -> LegCell {
        LegCell(Arc::new(Mutex::new(v)))
    }
    /// The current values.
    pub fn get(&self) -> [Num; 3] {
        *lock(&self.0)
    }
    /// Replace all three values in place.
    pub fn set(&self, v: [Num; 3]) {
        *lock(&self.0) = v;
    }
    /// `leg[i]`.
    pub fn item(&self, i: i64) -> PyResult<Num> {
        let j = py_index(3, i).ok_or_else(PyErr::list_index)?;
        Ok(lock(&self.0)[j])
    }
    /// `leg[i] = x`.
    pub fn set_item(&self, i: i64, x: Num) -> PyResult<()> {
        let j = py_index(3, i).ok_or_else(PyErr::list_assignment_index)?;
        lock(&self.0)[j] = x;
        Ok(())
    }
    /// `a is b`.
    pub fn is(&self, o: &LegCell) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
    /// An identity token (like `id()`), stable while the list is alive.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as *const u8 as usize
    }
}

/// A shared, mutable Python list of numbers of any length (servo positions).
#[derive(Clone, Debug)]
pub struct SharedList(Arc<Mutex<Vec<Num>>>);

impl SharedList {
    pub fn new(v: Vec<Num>) -> SharedList {
        SharedList(Arc::new(Mutex::new(v)))
    }
    pub fn get(&self) -> Vec<Num> {
        lock(&self.0).clone()
    }
    pub fn len(&self) -> usize {
        lock(&self.0).len()
    }
    pub fn is_empty(&self) -> bool {
        lock(&self.0).is_empty()
    }
    pub fn item(&self, i: i64) -> PyResult<Num> {
        let g = lock(&self.0);
        let j = py_index(g.len(), i).ok_or_else(PyErr::list_index)?;
        Ok(g[j])
    }
    pub fn set_item(&self, i: i64, x: Num) -> PyResult<()> {
        let mut g = lock(&self.0);
        let j = py_index(g.len(), i).ok_or_else(PyErr::list_assignment_index)?;
        g[j] = x;
        Ok(())
    }
    pub fn is(&self, o: &SharedList) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as *const u8 as usize
    }
}

/// Fresh leg cells for a frame of values (a new Python list per leg).
pub fn cells(frame: &[[Num; 3]]) -> Vec<LegCell> {
    frame.iter().map(|&v| LegCell::new(v)).collect()
}

/// The values of a frame of leg cells.
pub fn values(frame: &[LegCell]) -> Vec<[Num; 3]> {
    frame.iter().map(LegCell::get).collect()
}

struct MutableDefaults {
    do_single_leg: LegCell,
    mix_step: LegCell,
}

/// Python evaluates `coodinate=[50,50,-33]` once, when `def` runs, and every
/// call that omits the argument gets that same list (PLAN.md Q7).
static DEFAULTS: Mutex<Option<MutableDefaults>> = Mutex::new(None);

fn fresh_default() -> LegCell {
    LegCell::new([Num::Int(50), Num::Int(50), Num::Int(-33)])
}

fn with_defaults<R>(f: impl FnOnce(&MutableDefaults) -> R) -> R {
    let mut g = lock(&DEFAULTS);
    let d = g.get_or_insert_with(|| MutableDefaults {
        do_single_leg: fresh_default(),
        mix_step: fresh_default(),
    });
    f(d)
}

/// The process-wide default `coodinate` of `Picrawler.do_single_leg`.
pub fn default_do_single_leg() -> LegCell {
    with_defaults(|d| d.do_single_leg.clone())
}

/// The process-wide default `coodinate` of `Picrawler.mix_step`.
pub fn default_mix_step() -> LegCell {
    with_defaults(|d| d.mix_step.clone())
}

/// Start over with fresh default lists, as a new Python process would
/// (test isolation; PLAN.md D11).
pub fn reset_mutable_defaults() {
    *lock(&DEFAULTS) = None;
}
