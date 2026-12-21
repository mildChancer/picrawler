//! Section 5: `robot_hat.Robot`: servo setup, offsets, and the
//! interpolating `servo_move`.

use crate::cell::SharedList;
use crate::filedb::FileDb;
use crate::hat::Servo;
use crate::platform::Platform;
use crate::py::fmt::list_repr;
use crate::py::text::{float_from_str, strip, strip_chars};
use crate::py::{
    list_get, n, py_index, py_max, py_max2, py_min2, Float, Int, Num, PyErr, PyResult,
};

/// `Robot.max_dps`: degrees per second a servo can do at 4.8 V.
pub const MAX_DPS: i64 = 428;

/// `robot_hat.Robot`.
#[derive(Clone, Debug)]
pub struct Robot {
    pub servo_list: Vec<Servo>,
    pub pin_num: usize,
    pub name: String,
    pub offset_value_name: String,
    pub db: FileDb,
    pub offset: Vec<Num>,
    /// Shared because `calibration()` and `reset(list)` make it the same
    /// list as another one (PLAN.md Q19).
    pub servo_positions: SharedList,
    pub origin_positions: Vec<Num>,
    pub calibrate_position: SharedList,
    pub direction: Vec<Num>,
}

impl Robot {
    /// `Robot(pin_list, db, name, init_angles, init_order)`. `safe_file`
    /// builds the offsets file as picrawler's `SafeFileDB` instead of
    /// `fileDB` (PLAN.md Q24, Q27).
    pub fn new(
        p: &mut dyn Platform,
        pin_list: &[i64],
        db: &str,
        name: Option<&str>,
        init_angles: Option<&[Num]>,
        init_order: Option<&[i64]>,
        safe_file: bool,
    ) -> PyResult<Robot> {
        let pin_num = pin_list.len();
        let name = name.unwrap_or("other").to_string();
        let offset_value_name = format!("{}_servo_offset_list", name);
        let user = p.user_name()?;
        let db = FileDb::new(p, db, Some("774"), Some(&user), safe_file)?;
        let temp = db.get(&offset_value_name, &list_repr(&vec![Int(0); pin_num]))?;
        let mut offset = Vec::new();
        for i in strip_chars(&temp, "[]").split(',') {
            offset.push(Float(float_from_str(strip(i))?));
        }

        let servo_positions = SharedList::new(vec![Int(0); pin_num]);
        let origin_positions = vec![Int(0); pin_num];
        let calibrate_position = SharedList::new(vec![Int(0); pin_num]);
        let direction = vec![Int(1); pin_num];

        let init_angles: Vec<Num> = match init_angles {
            None => vec![Int(0); pin_num],
            Some(a) if a.len() != pin_num => {
                return Err(PyErr::value(
                    "init angels numbers do not match pin numbers ",
                ))
            }
            Some(a) => a.to_vec(),
        };
        let init_order: Vec<i64> = match init_order {
            None => (0..pin_num as i64).collect(),
            Some(o) => o.to_vec(),
        };

        let mut servo_list = Vec::with_capacity(pin_num);
        for (i, &pin) in pin_list.iter().enumerate() {
            servo_list.push(Servo::new(p, pin)?);
            servo_positions.set_item(i as i64, init_angles[i])?;
        }
        let mut robot = Robot {
            servo_list,
            pin_num,
            name,
            offset_value_name,
            db,
            offset,
            servo_positions,
            origin_positions,
            calibrate_position,
            direction,
        };
        for i in init_order {
            // self.servo_list[i].angle(self.offset[i] + self.servo_positions[i])
            let j = py_index(robot.servo_list.len(), i).ok_or_else(PyErr::list_index)?;
            let angle = (n(list_get(&robot.offset, i)?) + robot.servo_positions.item(i)?).get()?;
            robot.servo_list[j].angle(p, angle)?;
            p.sleep(Float(0.15))?;
        }
        let _last_move_time = p.time();
        Ok(robot)
    }

    /// `Robot.new_list(value)`.
    pub fn new_list(&self, value: Num) -> Vec<Num> {
        vec![value; self.pin_num]
    }

    /// `Robot.servo_write_raw(angles)`: angles straight to the servos.
    pub fn servo_write_raw(&mut self, p: &mut dyn Platform, angle_list: &[Num]) -> PyResult<()> {
        for i in 0..self.pin_num {
            let angle = list_get(angle_list, i as i64)?;
            self.servo_list[i].angle(p, angle)?;
        }
        Ok(())
    }

    /// `Robot.servo_write_all(angles)`: apply origin, offset and direction.
    pub fn servo_write_all(&mut self, p: &mut dyn Platform, angles: &[Num]) -> PyResult<()> {
        let mut rel_angles = Vec::with_capacity(self.pin_num);
        for i in 0..self.pin_num as i64 {
            // direction[i] * (origin_positions[i] + angles[i] + offset[i])
            let d = list_get(&self.direction, i)?;
            let o = list_get(&self.origin_positions, i)?;
            let a = list_get(angles, i)?;
            let s = (n(o) + a).get()?;
            let off = list_get(&self.offset, i)?;
            let s = (n(s) + off).get()?;
            rel_angles.push((n(d) * s).get()?);
        }
        self.servo_write_raw(p, &rel_angles)
    }

    /// `Robot.servo_move(targets, speed, bpm)`: move all servos together in
    /// 10 ms steps, at most `MAX_DPS` degrees per second.
    pub fn servo_move(
        &mut self,
        p: &mut dyn Platform,
        targets: &[Num],
        speed: Num,
        bpm: Option<Num>,
    ) -> PyResult<()> {
        let speed = py_max2(Int(0), speed);
        let speed = py_min2(Int(100), speed);
        let step_time = Int(10);
        let mut delta = Vec::with_capacity(self.pin_num);
        let mut absdelta = Vec::with_capacity(self.pin_num);
        for i in 0..self.pin_num as i64 {
            let value = (n(list_get(targets, i)?) - self.servo_positions.item(i)?).get()?;
            delta.push(value);
            absdelta.push(value.abs()?);
        }

        let max_delta = py_max(&absdelta)?.to_int()?;
        if max_delta == 0 {
            p.sleep((n(step_time) / 1000).get()?)?;
            return Ok(());
        }

        let mut total_time = match bpm {
            Some(bpm) if bpm.truthy() => (n(60) / bpm * 1000).get()?,
            _ => (n(-9.9) * speed + 1000).get()?,
        };
        let current_max_dps = (n(Int(max_delta)) / total_time * 1000).get()?;
        if current_max_dps.py_gt(Int(MAX_DPS as i128)) {
            total_time = (n(Int(max_delta)) / MAX_DPS * 1000).get()?;
        }
        let max_step = (n(total_time) / step_time).get()?.to_int()?;

        let mut steps = Vec::with_capacity(self.pin_num);
        for d in &delta {
            // float(delta[i]) / max_step
            steps.push((n(Float(d.to_f64())) / Int(max_step)).get()?);
        }

        let mut k: i128 = 0;
        while k < max_step {
            k += 1;
            let start_timer = p.time();
            let delay = (n(step_time) / 1000).get()?;
            for (j, &step) in steps.iter().enumerate() {
                let j = j as i64;
                let v = (n(self.servo_positions.item(j)?) + step).get()?;
                self.servo_positions.set_item(j, v)?;
            }
            let positions = self.servo_positions.get();
            self.servo_write_all(p, &positions)?;
            let servo_move_time = p.time() - start_timer;
            let delay = (n(delay) - Float(servo_move_time)).get()?;
            let delay = py_max2(Int(0), delay);
            p.sleep(delay)?;
        }
        Ok(())
    }

    /// `Robot.set_offset(offsets)`: clamp to ±20 (ints, PLAN.md Q17), save,
    /// then use them.
    pub fn set_offset(&mut self, offset_list: &[Num]) -> PyResult<()> {
        let offset_list: Vec<Num> = offset_list
            .iter()
            .map(|&o| py_min2(py_max2(o, Int(-20)), Int(20)))
            .collect();
        let temp = list_repr(&offset_list);
        self.db.set(&self.offset_value_name, &temp)?;
        self.offset = offset_list;
        Ok(())
    }

    /// `Robot.calibration()`: `servo_positions` becomes the calibration list
    /// itself (PLAN.md Q19), then all servos are written.
    pub fn calibration(&mut self, p: &mut dyn Platform) -> PyResult<()> {
        self.servo_positions = self.calibrate_position.clone();
        let positions = self.servo_positions.get();
        self.servo_write_all(p, &positions)
    }

    /// `Robot.reset(list)`: adopt `list` (or a new zero list) as
    /// `servo_positions` and write it.
    pub fn reset(&mut self, p: &mut dyn Platform, list: Option<SharedList>) -> PyResult<()> {
        self.servo_positions = match list {
            None => SharedList::new(self.new_list(Int(0))),
            Some(l) => l,
        };
        let positions = self.servo_positions.get();
        self.servo_write_all(p, &positions)
    }

    /// `Robot.soft_reset()`: write zero angles without remembering them.
    pub fn soft_reset(&mut self, p: &mut dyn Platform) -> PyResult<()> {
        let temp = self.new_list(Int(0));
        self.servo_write_all(p, &temp)
    }
}
