//! Section 4: the `Picrawler` controller (`picrawler/picrawler.py`).
//!
//! Every method is a statement-by-statement transcription. Leg lists are
//! [`LegCell`]s so that the Python aliasing between `current_coord`,
//! `coord_temp`, `step_list`, custom actions, caller lists and the mutable
//! default arguments is reproduced (PLAN.md Q6–Q8).

use crate::cell::{cells, default_do_single_leg, default_mix_step, LegCell, SharedList};
use crate::gait::MoveList;
use crate::hat;
use crate::kinematics::{self, limit_angle, polar2coord};
use crate::platform::{print, Platform};
use crate::py::{list_get, list_set, n, py_max2, py_min2, Float, Int, Num, PyErr, PyExc, PyResult};
use crate::robot::Robot;

/// `Picrawler.PIN_LIST`: PWM channel of each servo, leg by leg.
pub const PIN_LIST: [i64; 12] = [9, 10, 11, 3, 4, 5, 0, 1, 2, 6, 7, 8];

/// The servo directions `Picrawler.__init__` sets after `Robot.__init__`.
pub const DIRECTION: [i64; 12] = [1, 1, -1, 1, 1, 1, 1, 1, -1, 1, 1, 1];

/// The action names for which `do_action` alternates the supporting legs
/// (exact strings, PLAN.md Q2).
pub const TOGGLE_ACTIONS: [&str; 6] = [
    "forward",
    "backward",
    "turn left",
    "turn right",
    "turn left angle",
    "turn right angle",
];

/// One item of a step sequence (`do_step(_step)` / custom actions).
#[derive(Clone, Debug)]
pub enum StepArg {
    /// A `str`: a key of `step_list` (`"stand"`, `"sit"`).
    Name(String),
    /// A `list` of leg lists.
    Frame(Vec<LegCell>),
    /// Any other Python object (only its type matters: it is rejected).
    Other,
}

/// Fixes to the original Python behaviour (PLAN.md §6, phase 8). All are on
/// by default; [`Fixes::ORIGINAL`] turns them off, which is how the parity
/// tests compare against the original code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fixes {
    /// Save the offsets file through a temporary file and fix up ownership
    /// of that file only, without a shell (Q24, Q27). Python:
    /// `Picrawler.SAFE_OFFSET_FILE`.
    pub safe_offsets_file: bool,
}

impl Fixes {
    /// Every fix off: the original behaviour, quirks included.
    pub const ORIGINAL: Fixes = Fixes {
        safe_offsets_file: false,
    };
}

impl Default for Fixes {
    fn default() -> Self {
        Fixes {
            safe_offsets_file: true,
        }
    }
}

/// Construction options (`Picrawler(pin_list, init_angles)` plus the
/// offsets file, which Python takes from the class attribute
/// `OFFSET_FILE`, and the fixes).
#[derive(Clone, Debug)]
pub struct Options {
    pub pin_list: Vec<i64>,
    pub init_angles: Option<Vec<Num>>,
    /// `None` means `~/.config/.picrawler.config`.
    pub offset_file: Option<String>,
    pub fixes: Fixes,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            pin_list: PIN_LIST.to_vec(),
            init_angles: None,
            offset_file: None,
            fixes: Fixes::default(),
        }
    }
}

/// The `Picrawler` robot.
pub struct Picrawler {
    pub platform: Box<dyn Platform>,
    /// The `robot_hat.Robot` part of the object.
    pub robot: Robot,
    pub move_list: MoveList,
    /// Custom actions (`add_action`), in insertion order; `None` is the
    /// placeholder `'my action': None`.
    pub move_list_add: Vec<(String, Option<Vec<StepArg>>)>,
    /// The frames `do_step("stand"/"sit")` runs, built once at construction
    /// (PLAN.md Q3).
    pub step_list: Vec<(String, Vec<Vec<LegCell>>)>,
    pub stand_position: i64,
    pub current_coord: Vec<LegCell>,
    pub coord_temp: Vec<LegCell>,
}

/// `os.path.expanduser('~/.config/.picrawler.config')`.
pub fn default_offset_file() -> PyResult<String> {
    let home = match std::env::var_os("HOME") {
        Some(h) => h
            .into_string()
            .map_err(|_| PyErr::unsupported("HOME is not valid UTF-8"))?,
        None => match passwd_home()? {
            Some(h) => h,
            None => return Ok("~/.config/.picrawler.config".to_string()),
        },
    };
    Ok(format!(
        "{}/.config/.picrawler.config",
        home.trim_end_matches('/')
    ))
}

/// The current user's home directory from the password database, like
/// `pwd.getpwuid(os.getuid()).pw_dir`: the buffer starts at
/// `sysconf(_SC_GETPW_R_SIZE_MAX)` (else 1024) and doubles while
/// `getpwuid_r` answers `ERANGE`. Not found is `None` (Python: `KeyError`,
/// which `expanduser` turns into the unchanged path).
fn passwd_home() -> PyResult<Option<String>> {
    // SAFETY: sysconf has no preconditions.
    let size = match unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) } {
        n if n > 0 => n as usize,
        _ => 1024,
    };
    passwd_home_from(size)
}

/// [`passwd_home`] starting from a `size`-byte buffer.
fn passwd_home_from(mut size: usize) -> PyResult<Option<String>> {
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        // SAFETY: getpwuid_r writes into `pwd` and `buf`, both owned here,
        // and sets `result` to null or to `&pwd`.
        unsafe {
            let mut pwd: libc::passwd = std::mem::zeroed();
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let rc = libc::getpwuid_r(
                libc::getuid(),
                &mut pwd,
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            );
            if rc == libc::ERANGE && result.is_null() {
                size = size
                    .checked_mul(2)
                    .filter(|&n| n <= isize::MAX as usize)
                    .ok_or_else(|| PyErr::unsupported("password entry too large (MemoryError)"))?;
                continue;
            }
            if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
                return Ok(None);
            }
            let dir = std::ffi::CStr::from_ptr(pwd.pw_dir);
            return dir
                .to_str()
                .map(|s| Some(s.to_string()))
                .map_err(|_| PyErr::unsupported("home directory is not valid UTF-8"));
        }
    }
}

fn leg60() -> LegCell {
    LegCell::new([Int(60), Int(0), Int(-30)])
}

impl Picrawler {
    /// `Picrawler(pin_list, init_angles)`: reset the MCU, set up the servos
    /// and the offsets file, then the gait state.
    pub fn new(mut platform: Box<dyn Platform>, opts: Options) -> PyResult<Picrawler> {
        let p = &mut *platform;
        hat::reset_mcu(p)?;
        p.sleep(Float(0.2))?;
        let db = match opts.offset_file {
            Some(f) => f,
            None => default_offset_file()?,
        };
        let mut robot = Robot::new(
            p,
            &opts.pin_list,
            &db,
            Some("picrawler"),
            opts.init_angles.as_deref(),
            None,
            opts.fixes.safe_offsets_file,
        )?;

        let mut move_list = MoveList::new();
        let move_list_add = vec![("my action".to_string(), None)];
        // {"stand": self.move_list['stand'], "sit": self.move_list['sit']}
        let stand = move_list.get("stand")?;
        let sit = move_list.get("sit")?;
        let step_list = vec![
            (
                "stand".to_string(),
                stand.iter().map(|f| cells(f)).collect(),
            ),
            ("sit".to_string(), sit.iter().map(|f| cells(f)).collect()),
        ];
        robot.direction = DIRECTION.iter().map(|&d| Int(d as i128)).collect();
        Ok(Picrawler {
            platform,
            robot,
            move_list,
            move_list_add,
            step_list,
            stand_position: 0,
            current_coord: (0..4).map(|_| leg60()).collect(),
            coord_temp: (0..4).map(|_| leg60()).collect(),
        })
    }

    fn print(&mut self, text: &str) {
        print(&mut *self.platform, text);
    }

    /// `Picrawler.coord2polar(coord)` (appends to `coord_temp`, PLAN.md Q9).
    pub fn coord2polar(&mut self, coord: [Num; 3]) -> PyResult<[Num; 3]> {
        kinematics::coord2polar(coord, &mut self.coord_temp)
    }

    /// `Picrawler.polar2coord(angles)`.
    pub fn polar2coord(&self, angles: [Num; 3]) -> PyResult<[Num; 3]> {
        polar2coord(angles)
    }

    /// `Picrawler.limit(min, max, x)`.
    pub fn limit(&self, min: Num, max: Num, x: Num) -> Num {
        kinematics::limit(min, max, x)
    }

    /// `Picrawler.limit_angle(angles)`.
    pub fn limit_angle(&self, angles: [Num; 3]) -> (bool, [Num; 3]) {
        limit_angle(angles)
    }

    /// `Picrawler.do_action(motion_name, step, speed)`: run a gait (or a
    /// custom action) `step` times.
    pub fn do_action(&mut self, motion_name: &str, step: i64, speed: Num) -> PyResult<()> {
        match self.run_gait_action(motion_name, step, speed) {
            Err(e) if e.exc == PyExc::AttributeError => {}
            other => return other,
        }
        match self.run_custom_action(motion_name, step, speed) {
            Err(e) if e.exc == PyExc::KeyError => {
                self.print("No such action");
                Ok(())
            }
            other => other,
        }
    }

    /// The `try` body of `do_action`.
    fn run_gait_action(&mut self, motion_name: &str, step: i64, speed: Num) -> PyResult<()> {
        for _ in 0..step.max(0) {
            self.move_list.stand_position = Int(self.stand_position as i128);
            if TOGGLE_ACTIONS.contains(&motion_name) {
                // self.stand_position + 1 & 1
                self.stand_position = ((self.stand_position as i128 + 1) & 1) as i64;
            }
            let action = self.move_list.get(motion_name)?;
            for frame in &action {
                self.do_step(&StepArg::Frame(cells(frame)), speed, false)?;
            }
        }
        Ok(())
    }

    /// The `except AttributeError:` body of `do_action`.
    fn run_custom_action(&mut self, motion_name: &str, step: i64, speed: Num) -> PyResult<()> {
        for _ in 0..step.max(0) {
            let action_add = match self.move_list_add.iter().find(|(k, _)| k == motion_name) {
                Some((_, a)) => a.clone(),
                None => return Err(PyErr::new(PyExc::KeyError, format!("{:?}", motion_name))),
            };
            let Some(action_add) = action_add else {
                return Err(PyErr::type_error("'NoneType' object is not iterable"));
            };
            for item in &action_add {
                self.do_step(item, speed, false)?;
            }
        }
        Ok(())
    }

    /// `Picrawler.set_angle(angles_list, speed, israise)`: clamp, update
    /// `current_coord`, move the servos; returns the 12 angles.
    pub fn set_angle(
        &mut self,
        angles_list: &[[Num; 3]],
        speed: Num,
        israise: bool,
    ) -> PyResult<Vec<Num>> {
        let mut translate_list: Vec<Num> = Vec::with_capacity(angles_list.len() * 3);
        let mut results = Vec::with_capacity(angles_list.len());
        for &angles in angles_list {
            let (result, angles) = limit_angle(angles);
            translate_list.extend_from_slice(&angles);
            results.push(result);
        }

        if results.contains(&true) {
            if israise {
                return Err(PyErr::value(
                    "\x1b[1;35mCoordinates out of controllable range.\x1b[0m",
                ));
            }
            match clamped_coords(&translate_list) {
                Ok(coords) => self.current_coord = coords,
                Err(e) if e.exc.is_python() => self.print(&format!("re : {}", e.msg)),
                Err(e) => return Err(e),
            }
        } else {
            self.current_coord = self.coord_temp.clone();
        }

        self.robot
            .servo_move(&mut *self.platform, &translate_list, speed, None)?;
        Ok(translate_list)
    }

    /// `Picrawler.do_step(_step, speed, israise)`.
    pub fn do_step(&mut self, step: &StepArg, speed: Num, israise: bool) -> PyResult<()> {
        match step {
            StepArg::Name(name) => {
                let frames = match self.step_list.iter().find(|(k, _)| k == name) {
                    Some((_, frames)) => frames.clone(),
                    None => {
                        self.print("The name of gait is not in the default gait dictionary");
                        return Ok(());
                    }
                };
                for one_step in &frames {
                    self.step_frame(one_step, speed, israise)?;
                }
                Ok(())
            }
            StepArg::Frame(frame) => self.step_frame(frame, speed, israise),
            StepArg::Other => {
                self.print("The \"_step\" parameter is wrong.");
                Ok(())
            }
        }
    }

    /// One frame of `do_step`: inverse kinematics for each leg, then
    /// `set_angle`. `coord_temp` becomes a copy of the frame (same legs).
    fn step_frame(&mut self, frame: &[LegCell], speed: Num, israise: bool) -> PyResult<()> {
        let mut angles_temp = Vec::with_capacity(frame.len());
        for coord in frame {
            let [alpha, beta, gamma] = kinematics::coord2polar(coord.get(), &mut self.coord_temp)?;
            angles_temp.push([beta, alpha, gamma]);
        }
        self.coord_temp = frame.to_vec();
        self.set_angle(&angles_temp, speed, israise)?;
        Ok(())
    }

    /// `Picrawler.current_step_all_leg_angle()`: a copy of the servo angles.
    pub fn current_step_all_leg_angle(&self) -> Vec<Num> {
        self.robot.servo_positions.get()
    }

    /// `Picrawler.add_action(name, action_list)`.
    pub fn add_action(&mut self, action_name: &str, action_list: Option<Vec<StepArg>>) {
        match self
            .move_list_add
            .iter_mut()
            .find(|(k, _)| k == action_name)
        {
            Some(slot) => slot.1 = action_list,
            None => self
                .move_list_add
                .push((action_name.to_string(), action_list)),
        }
    }

    /// `Picrawler.cali_helper_web(leg, pos, enter)`: nudge one leg by
    /// 0.2 mm, clamp every leg in place, step twice. Python then fails on
    /// `list.copy(None)`, every time (PLAN.md Q5, Q6).
    pub fn cali_helper_web(&mut self, leg: i64, pos: &str, _enter: i64) -> PyResult<()> {
        let step = Float(0.2);
        let mut cali_position: Vec<Num> = Vec::with_capacity(12);
        for _ in 0..4 {
            let [alpha, beta, gamma] =
                kinematics::coord2polar([Int(60), Int(0), Int(-30)], &mut self.coord_temp)?;
            cali_position.extend_from_slice(&[beta, alpha, gamma]);
        }
        // [cali_position[i] + self.offset[i] for i in range(12)] (unused
        // afterwards, but it can raise)
        for i in 0..12 {
            (n(list_get(&cali_position, i)?) + list_get(&self.robot.offset, i)?).get()?;
        }
        let positive_list: [[i64; 6]; 4] = [
            [1, -1, -1, 1, 1, -1],
            [1, -1, 1, -1, 1, -1],
            [-1, 1, 1, -1, 1, -1],
            [-1, 1, -1, 1, 1, -1],
        ];
        let leg = leg
            .checked_sub(1)
            .ok_or_else(|| PyErr::unsupported("leg index out of range (PLAN.md D2)"))?;
        // (coordinate index, positive_list column) for each direction
        let target = match pos {
            "up" => Some((1, 0)),
            "down" => Some((1, 1)),
            "left" => Some((0, 2)),
            "right" => Some((0, 3)),
            "high" => Some((2, 4)),
            "low" => Some((2, 5)),
            _ => None,
        };
        if let Some((k, col)) = target {
            // self.current_coord[leg][k] += step * positive_list[leg][col]
            let coord = list_get(&self.current_coord, leg)?;
            let cur = coord.item(k)?;
            let sign = list_get(&positive_list, leg)?[col];
            let inc = (n(step) * sign).get()?;
            coord.set_item(k, (n(cur) + inc).get()?)?;
        }
        for coord in &self.current_coord {
            coord.set_item(0, py_max2(Int(40), py_min2(Int(80), coord.item(0)?)))?;
            coord.set_item(1, py_max2(Int(-20), py_min2(Int(20), coord.item(1)?)))?;
            coord.set_item(2, py_max2(Int(-50), py_min2(Int(-10), coord.item(2)?)))?;
        }
        let frame = self.current_coord.clone();
        self.do_step(&StepArg::Frame(frame), Int(100), false)?;
        let frame = self.current_coord.clone();
        self.do_step(&StepArg::Frame(frame), Int(100), false)?;
        // current_position = list.copy(self.do_step(...)): do_step returns None
        Err(PyErr::type_error(
            "descriptor 'copy' for 'list' objects doesn't apply to a 'NoneType' object",
        ))
    }

    /// `Picrawler.do_single_leg(leg, coodinate, speed)`: replace one leg of
    /// the current pose and step. The default coordinate is the shared
    /// mutable default list (PLAN.md Q7).
    pub fn do_single_leg(
        &mut self,
        leg: i64,
        coordinate: Option<LegCell>,
        speed: Num,
    ) -> PyResult<()> {
        let coordinate = coordinate.unwrap_or_else(default_do_single_leg);
        let mut target_coord = self.current_step_all_leg_value();
        list_set(&mut target_coord, leg, coordinate)?;
        self.do_step(&StepArg::Frame(target_coord), speed, false)
    }

    /// `Picrawler.current_step_leg_value(leg)`: a copy of one leg.
    pub fn current_step_leg_value(&self, leg: i64) -> PyResult<[Num; 3]> {
        Ok(list_get(&self.current_coord, leg)?.get())
    }

    /// `Picrawler.current_step_all_leg_value()`: a new list holding the same
    /// leg lists (PLAN.md Q8).
    pub fn current_step_all_leg_value(&self) -> Vec<LegCell> {
        self.current_coord.clone()
    }

    /// `Picrawler.mix_step(basic_step, leg, coodinate)`.
    pub fn mix_step(
        &self,
        basic_step: &[LegCell],
        leg: i64,
        coordinate: Option<LegCell>,
    ) -> PyResult<Vec<LegCell>> {
        let coordinate = coordinate.unwrap_or_else(default_mix_step);
        let mut new_step = basic_step.to_vec();
        list_set(&mut new_step, leg, coordinate)?;
        Ok(new_step)
    }

    /// `Robot.servo_move(targets, speed, bpm)`.
    pub fn servo_move(&mut self, targets: &[Num], speed: Num, bpm: Option<Num>) -> PyResult<()> {
        self.robot
            .servo_move(&mut *self.platform, targets, speed, bpm)
    }

    /// `Robot.servo_write_all(angles)`.
    pub fn servo_write_all(&mut self, angles: &[Num]) -> PyResult<()> {
        self.robot.servo_write_all(&mut *self.platform, angles)
    }

    /// `Robot.servo_write_raw(angles)`.
    pub fn servo_write_raw(&mut self, angles: &[Num]) -> PyResult<()> {
        self.robot.servo_write_raw(&mut *self.platform, angles)
    }

    /// `Robot.set_offset(offsets)`.
    pub fn set_offset(&mut self, offset_list: &[Num]) -> PyResult<()> {
        self.robot.set_offset(offset_list)
    }

    /// `Robot.calibration()`.
    pub fn calibration(&mut self) -> PyResult<()> {
        self.robot.calibration(&mut *self.platform)
    }

    /// `Robot.reset(list)`.
    pub fn reset(&mut self, list: Option<SharedList>) -> PyResult<()> {
        self.robot.reset(&mut *self.platform, list)
    }

    /// `Robot.soft_reset()`.
    pub fn soft_reset(&mut self) -> PyResult<()> {
        self.robot.soft_reset(&mut *self.platform)
    }
}

/// The `try` body of `set_angle`'s clamped branch: new leg lists from the
/// clamped angles.
fn clamped_coords(translate_list: &[Num]) -> PyResult<Vec<LegCell>> {
    let mut coords = Vec::with_capacity(4);
    for i in 0..4i64 {
        let a = list_get(translate_list, i * 3)?;
        let b = list_get(translate_list, i * 3 + 1)?;
        let c = list_get(translate_list, i * 3 + 2)?;
        coords.push(LegCell::new(polar2coord([a, b, c])?));
    }
    Ok(coords)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwd_lookup_grows_its_buffer() {
        // pwd.getpwuid(os.getuid()).pw_dir, which retries on ERANGE
        let home = passwd_home_from(16384).unwrap();
        assert!(home.is_some());
        assert_eq!(passwd_home_from(1).unwrap(), home);
    }
}
