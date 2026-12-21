//! Section 4: the `Picrawler` controller (`picrawler/picrawler.py`).
//!
//! Every method is a statement-by-statement transcription. Leg lists are
//! [`LegCell`]s so that the Python aliasing between `current_coord`,
//! `coord_temp`, `step_list`, custom actions, caller lists and the mutable
//! default arguments is reproduced (PLAN.md Q6–Q8).

use crate::cell::{cells, default_do_single_leg, default_mix_step, LegCell, SharedList};
use crate::filedb::{home_of, migrate_offsets};
use crate::gait::{is_gait, MoveList, Z_DEFAULT, Z_UP};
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
/// (exact strings in the original, PLAN.md Q2; `_` for a space too with
/// [`Fixes::library_fixes`]).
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
    /// The fixes picrawler's own `picrawler.py` has over the original
    /// (`rust/parity/reference/picrawler.py`), as one switch because Python
    /// has them as one version, which the parity tests compare with:
    ///
    /// - `turn_right` puts leg 4 where it belongs (Q1);
    /// - action names with `_` alternate the legs too (Q2), and every name
    ///   that is no gait or custom action prints `No such action` (Q22, D3);
    /// - `do_step` returns the servo angles, and `"stand"`/`"sit"` follow
    ///   and update the tracked pose (Q3);
    /// - `cali_helper_web` works and adds to the saved offset (Q5);
    /// - leg lists are copied, not shared (Q6-Q8);
    /// - the default offsets file is in the home of the user who ran `sudo`,
    ///   and an older one in root's home is copied there.
    pub library_fixes: bool,
}

impl Fixes {
    /// Every fix off: the original behaviour, quirks included.
    pub const ORIGINAL: Fixes = Fixes {
        safe_offsets_file: false,
        library_fixes: false,
    };
}

impl Default for Fixes {
    fn default() -> Self {
        Fixes {
            safe_offsets_file: true,
            library_fixes: true,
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
    /// `None` means [`default_offset_file`].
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

/// The line of the offsets file that holds the calibration.
const OFFSET_KEY: &str = "picrawler_servo_offset_list";

/// Where the offsets file is without [`Options::offset_file`]:
/// `~/.config/.picrawler.config`, with `library_fixes` in the home of the
/// user who ran `sudo`.
pub fn default_offset_file(library_fixes: bool) -> PyResult<String> {
    if library_fixes {
        user_offset_file(sudo_user()?.as_deref())
    } else {
        home_offset_file()
    }
}

/// `os.environ.get('SUDO_USER')`.
fn sudo_user() -> PyResult<Option<String>> {
    std::env::var_os("SUDO_USER")
        .map(|u| u.into_string())
        .transpose()
        .map_err(|_| PyErr::unsupported("SUDO_USER is not valid UTF-8"))
}

/// `os.path.join(_user_home(), '.config', '.picrawler.config')`.
fn user_offset_file(sudo_user: Option<&str>) -> PyResult<String> {
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    if let Some(user) = sudo_user.filter(|u| root && !u.is_empty()) {
        if let Some(home) = home_of(user)? {
            let sep = if home.is_empty() || home.ends_with('/') {
                ""
            } else {
                "/"
            };
            return Ok(format!("{}{}.config/.picrawler.config", home, sep));
        }
    }
    home_offset_file()
}

/// The offsets file to use. With `library_fixes`, if that is the default
/// one, a calibration that older versions run with `sudo` saved in root's
/// home (`legacy`) is copied over first.
fn prepare_offset_file(
    p: &mut dyn Platform,
    chosen: Option<String>,
    default: String,
    legacy: &str,
    owner: Option<&str>,
) -> PyResult<String> {
    let file = chosen.unwrap_or_else(|| default.clone());
    if file == default {
        migrate_offsets(p, legacy, &file, OFFSET_KEY, owner)?;
    }
    Ok(file)
}

/// `os.path.expanduser('~/.config/.picrawler.config')`.
fn home_offset_file() -> PyResult<String> {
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
        let library_fixes = opts.fixes.library_fixes;
        let db = if library_fixes {
            let user = sudo_user()?;
            prepare_offset_file(
                p,
                opts.offset_file,
                user_offset_file(user.as_deref())?,
                &home_offset_file()?,
                user.as_deref(),
            )?
        } else {
            match opts.offset_file {
                Some(f) => f,
                None => home_offset_file()?,
            }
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

        let mut move_list = MoveList::new(library_fixes);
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

    /// [`Fixes::library_fixes`].
    fn library_fixes(&self) -> bool {
        self.move_list.library_fixes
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
        if self.library_fixes() {
            return self.run_action(motion_name, step, speed);
        }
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

    /// `do_action` with the library's fixes: a gait, else a custom action,
    /// else `No such action`.
    fn run_action(&mut self, motion_name: &str, step: i64, speed: Num) -> PyResult<()> {
        let toggles = TOGGLE_ACTIONS.contains(&motion_name.replace('_', " ").as_str());
        for _ in 0..step.max(0) {
            self.move_list.stand_position = Int(self.stand_position as i128);
            if toggles {
                self.stand_position = ((self.stand_position as i128 + 1) & 1) as i64;
            }
            let action: Option<Vec<StepArg>> = if is_gait(motion_name) {
                let frames = self.move_list.get(motion_name)?;
                Some(frames.iter().map(|f| StepArg::Frame(cells(f))).collect())
            } else {
                self.move_list_add
                    .iter()
                    .find(|(k, _)| k == motion_name)
                    .and_then(|(_, a)| a.clone())
            };
            let Some(action) = action else {
                self.print("No such action");
                return Ok(());
            };
            for item in &action {
                self.do_step(item, speed, false)?;
            }
        }
        Ok(())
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
            self.current_coord = self.stored(&self.coord_temp);
        }

        self.robot
            .servo_move(&mut *self.platform, &translate_list, speed, None)?;
        Ok(translate_list)
    }

    /// `list.copy(frame)`, which shares the legs (PLAN.md Q6, Q8); with the
    /// library's fixes `[list(coord) for coord in frame]`, which does not.
    fn stored(&self, frame: &[LegCell]) -> Vec<LegCell> {
        if self.library_fixes() {
            frame.iter().map(|leg| LegCell::new(leg.get())).collect()
        } else {
            frame.to_vec()
        }
    }

    /// `Picrawler.do_step(_step, speed, israise)`. With the library's fixes
    /// it returns the servo angles of the last frame; `None` if `step` is no
    /// valid step, and always in the original.
    pub fn do_step(
        &mut self,
        step: &StepArg,
        speed: Num,
        israise: bool,
    ) -> PyResult<Option<Vec<Num>>> {
        let fixed = self.library_fixes();
        match step {
            StepArg::Name(name) => {
                let mut frames = match self.step_list.iter().find(|(k, _)| k == name) {
                    Some((_, frames)) => frames.clone(),
                    None => {
                        self.print("The name of gait is not in the default gait dictionary");
                        return Ok(None);
                    }
                };
                if fixed && matches!(name.as_str(), "stand" | "sit") {
                    // Keep the gait state in line with the pose
                    if self.stand_position == 1 {
                        for f in &mut frames {
                            // [f[1], f[0], f[3], f[2]]
                            let mut swapped = Vec::with_capacity(4);
                            for k in [1, 0, 3, 2] {
                                swapped.push(list_get(f, k)?);
                            }
                            *f = swapped;
                        }
                    }
                    self.move_list.z_current = if name == "stand" { Z_DEFAULT } else { Z_UP };
                }
                let mut result = None;
                for one_step in &frames {
                    result = Some(self.step_frame(one_step, speed, israise)?);
                }
                Ok(result.filter(|_| fixed))
            }
            StepArg::Frame(frame) => {
                let angles = self.step_frame(frame, speed, israise)?;
                Ok(fixed.then_some(angles))
            }
            StepArg::Other => {
                self.print("The \"_step\" parameter is wrong.");
                Ok(None)
            }
        }
    }

    /// One frame of `do_step`: inverse kinematics for each leg, then
    /// `set_angle`. `coord_temp` becomes a copy of the frame.
    fn step_frame(&mut self, frame: &[LegCell], speed: Num, israise: bool) -> PyResult<Vec<Num>> {
        let mut angles_temp = Vec::with_capacity(frame.len());
        for coord in frame {
            let [alpha, beta, gamma] = kinematics::coord2polar(coord.get(), &mut self.coord_temp)?;
            angles_temp.push([beta, alpha, gamma]);
        }
        self.coord_temp = self.stored(frame);
        self.set_angle(&angles_temp, speed, israise)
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
    /// 0.2 mm, clamp every leg in place, step twice; `enter == 1` then adds
    /// the leg's distance from its calibration pose to its saved offset. The
    /// original fails before that on `list.copy(None)`, every time (PLAN.md
    /// Q5, Q6).
    pub fn cali_helper_web(&mut self, leg: i64, pos: &str, enter: i64) -> PyResult<()> {
        let fixed = self.library_fixes();
        let step = Float(0.2);
        let mut cali_position: Vec<Num> = Vec::with_capacity(12);
        for _ in 0..4 {
            let [alpha, beta, gamma] =
                kinematics::coord2polar([Int(60), Int(0), Int(-30)], &mut self.coord_temp)?;
            cali_position.extend_from_slice(&[beta, alpha, gamma]);
        }
        // [cali_position[i] + self.offset[i] for i in range(12)] (unused
        // afterwards, but it can raise); gone from the fixed library
        if !fixed {
            for i in 0..12 {
                (n(list_get(&cali_position, i)?) + list_get(&self.robot.offset, i)?).get()?;
            }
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
        let Some(current) = self.do_step(&StepArg::Frame(frame), Int(100), false)? else {
            // current_position = list.copy(self.do_step(...)), which is None
            return Err(PyErr::type_error(
                "descriptor 'copy' for 'list' objects doesn't apply to a 'NoneType' object",
            ));
        };
        if enter == 1 {
            let mut offset = self.robot.offset.clone();
            // [current[i] - cali_position[i] + offset[i] for i in ...]
            let mut tmp = Vec::with_capacity(current.len());
            for (i, &angle) in current.iter().enumerate() {
                let i = i as i64;
                tmp.push((n(angle) - list_get(&cali_position, i)? + list_get(&offset, i)?).get()?);
            }
            // offset[leg*3:(leg+1)*3] = tmp[leg*3:(leg+1)*3]
            let from = slice_range(tmp.len(), leg, 3);
            let to = slice_range(offset.len(), leg, 3);
            offset.splice(to, tmp[from].iter().copied());
            list_set(&mut self.current_coord, leg, leg60())?;
            self.set_offset(&offset)?;
            let frame = self.current_coord.clone();
            self.do_step(&StepArg::Frame(frame), Int(100), false)?;
        }
        Ok(())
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
        self.do_step(&StepArg::Frame(target_coord), speed, false)?;
        Ok(())
    }

    /// `Picrawler.current_step_leg_value(leg)`: a copy of one leg.
    pub fn current_step_leg_value(&self, leg: i64) -> PyResult<[Num; 3]> {
        Ok(list_get(&self.current_coord, leg)?.get())
    }

    /// `Picrawler.current_step_all_leg_value()`: a new list holding the same
    /// leg lists (PLAN.md Q8), or copies of them with the library's fixes.
    pub fn current_step_all_leg_value(&self) -> Vec<LegCell> {
        self.stored(&self.current_coord)
    }

    /// `Picrawler.mix_step(basic_step, leg, coodinate)`.
    pub fn mix_step(
        &self,
        basic_step: &[LegCell],
        leg: i64,
        coordinate: Option<LegCell>,
    ) -> PyResult<Vec<LegCell>> {
        let coordinate = coordinate.unwrap_or_else(default_mix_step);
        let mut new_step = self.stored(basic_step);
        let coordinate = if self.library_fixes() {
            LegCell::new(coordinate.get())
        } else {
            coordinate
        };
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

/// The items `list[k*size:(k+1)*size]` covers in a list of `len` items, for
/// reading and for slice assignment (which inserts at `start` when the slice
/// is empty). `k` is a leg index that was used on a list just before.
fn slice_range(len: usize, k: i64, size: i64) -> std::ops::Range<usize> {
    let clamp = |i: i64| {
        let i = if i < 0 {
            i.saturating_add(len as i64)
        } else {
            i
        };
        i.clamp(0, len as i64) as usize
    };
    let start = clamp(k.saturating_mul(size));
    let stop = clamp(k.saturating_add(1).saturating_mul(size));
    start..stop.max(start)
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

    use crate::platform::{Event, SimConfig, SimPlatform};
    use std::fs;

    #[test]
    fn sudo_users_home_is_used_only_as_root() {
        // SAFETY: geteuid has no preconditions.
        let root = unsafe { libc::geteuid() } == 0;
        let mine = home_offset_file().unwrap();
        for user in [None, Some(""), Some("no-such-user-here")] {
            assert_eq!(user_offset_file(user).unwrap(), mine);
        }
        // "daemon" is in every Linux password file and is not this user
        let daemon = home_of("daemon").unwrap().expect("a daemon user");
        let got = user_offset_file(Some("daemon")).unwrap();
        if root {
            assert_eq!(got, format!("{}/.config/.picrawler.config", daemon));
        } else {
            assert_eq!(got, mine);
        }
    }

    #[test]
    fn old_calibration_is_copied_to_the_default_file_only() {
        let dir = std::env::temp_dir().join(format!("picrawler-legacy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let line = "picrawler_servo_offset_list = [7]\n\n";
        fs::write(at("legacy"), line).unwrap();
        let sim = SimPlatform::new(SimConfig::default());
        let prepare = |chosen: Option<String>| {
            let (default, legacy) = (at("home/x"), at("legacy"));
            prepare_offset_file(&mut sim.clone(), chosen, default, &legacy, Some("pi")).unwrap()
        };
        // a file of the caller's own is left alone
        assert_eq!(prepare(Some(at("own"))), at("own"));
        assert!(!dir.join("own").exists() && !dir.join("home").exists());
        // the default one, by default or by name, gets the old calibration
        assert_eq!(prepare(None), at("home/x"));
        assert_eq!(fs::read_to_string(at("home/x")).unwrap(), line);
        fs::remove_file(at("home/x")).unwrap();
        assert_eq!(prepare(Some(at("home/x"))), at("home/x"));
        assert_eq!(fs::read_to_string(at("home/x")).unwrap(), line);
        // the user gets the file and the folder made for it
        let first = sim.take_events().into_iter().next();
        let Some(Event::FixOwner { owner, dirs, .. }) = first else {
            panic!("no ownership fix-up first");
        };
        assert_eq!((owner.as_deref(), dirs), (Some("pi"), vec![at("home")]));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slices_like_python() {
        // range(*slice(k*3, (k+1)*3).indices(len)) in CPython; an empty one
        // starts where a slice assignment inserts
        for (len, k, want) in [
            (12, 0, 0..3),
            (12, 3, 9..12),
            (12, -2, 6..9),
            (12, -1, 9..9),
            (12, -4, 0..3),
            (12, -5, 0..0),
            (12, 4, 12..12),
            (14, 4, 12..14),
            (14, -5, 0..2),
        ] {
            assert_eq!(slice_range(len, k, 3), want, "{} {}", len, k);
        }
    }

    #[test]
    fn passwd_lookup_grows_its_buffer() {
        // pwd.getpwuid(os.getuid()).pw_dir, which retries on ERANGE
        let home = passwd_home_from(16384).unwrap();
        assert!(home.is_some());
        assert_eq!(passwd_home_from(1).unwrap(), home);
    }
}
