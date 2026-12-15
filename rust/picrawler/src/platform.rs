//! Everything the ported code does to the outside world goes through
//! [`Platform`]: the I2C bus, shell commands, the clock and stdout. The
//! simulation ([`SimPlatform`]) records each call as an [`Event`], so the
//! parity harness can compare the exact hardware traffic with Python's.
//! The offsets file is the one exception: both sides use the real file
//! system (PLAN.md §4).

use crate::py::{Num, PyErr, PyResult};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};

/// The operating-system calls `robot_hat` makes, at the level the Python
/// parity oracle fakes them.
pub trait Platform: Send {
    /// `smbus2.SMBus(bus)`: open `/dev/i2c-<bus>`. Returns a handle for
    /// [`Platform::smbus_write_word_data`].
    fn smbus_open(&mut self, bus: i64) -> PyResult<usize>;
    /// `SMBus.write_word_data(addr, reg, value)`. An `Err` is an `OSError`.
    fn smbus_write_word_data(
        &mut self,
        handle: usize,
        addr: i64,
        reg: i64,
        value: i128,
    ) -> PyResult<()>;
    /// `robot_hat.utils.command_exists(cmd)` (runs `which cmd`).
    fn command_exists(&mut self, cmd: &str) -> PyResult<bool>;
    /// `robot_hat.utils.command_path(cmd)`: full path, or `""`.
    fn command_path(&mut self, cmd: &str) -> PyResult<String>;
    /// `robot_hat.utils.run_command(cmd)`: the command's combined output.
    fn run_command(&mut self, cmd: &str) -> PyResult<String>;
    /// `os.popen(cmd)`, not waited for.
    fn popen(&mut self, cmd: &str) -> PyResult<()>;
    /// `time.sleep(secs)`.
    fn sleep(&mut self, secs: Num) -> PyResult<()>;
    /// `time.time()`.
    fn time(&mut self) -> f64;
    /// `sys.stdout.write(text)`.
    fn stdout(&mut self, text: &str);
    /// `robot_hat.robot.User`: `echo ${SUDO_USER:-$LOGNAME}`, first line,
    /// stripped. Python evaluates it once, when `robot_hat` is imported.
    fn user_name(&mut self) -> PyResult<String>;
    /// The safe offsets file's ownership fix-up (`offsets_file.fix_owner`
    /// in Python, PLAN.md Q24): `mode` and `owner` for the file itself and
    /// `owner` for the folders it has just created. Never fails.
    fn fix_owner(
        &mut self,
        path: &str,
        mode: Option<&str>,
        owner: Option<&str>,
        created_dirs: &[String],
    ) -> PyResult<()>;
}

/// One recorded platform call.
#[derive(Clone, Debug)]
pub enum Event {
    /// `SMBus(bus)`; `h` numbers bus objects in creation order.
    Open { bus: i64, h: usize, fail: bool },
    /// `write_word_data` on bus object `h`; `fail` when it raised `OSError`.
    WriteWord {
        h: usize,
        addr: i64,
        reg: i64,
        value: i128,
        fail: bool,
    },
    /// `command_exists(cmd)`.
    Which { cmd: String, found: bool },
    /// `command_path(cmd)`.
    Path { cmd: String, path: String },
    /// `run_command(cmd)`.
    Run { cmd: String },
    /// `os.popen(cmd)`.
    Popen { cmd: String },
    /// [`Platform::fix_owner`].
    FixOwner {
        path: String,
        mode: Option<String>,
        owner: Option<String>,
        dirs: Vec<String>,
    },
    /// `time.sleep(secs)`, with the argument's Python type.
    Sleep { secs: Num },
    /// Text written to stdout; consecutive writes are merged into one event.
    Print { text: String },
}

/// What the simulated machine looks like.
#[derive(Clone, Debug)]
pub struct SimConfig {
    /// Commands `which` finds (`command_exists`).
    pub which_found: Vec<String>,
    /// `command_path` results; unlisted commands give `""`.
    pub command_paths: Vec<(String, String)>,
    /// Outputs of the `i2cdetect` commands, in call order; the last one
    /// repeats. Other commands print nothing.
    pub scan_outputs: Vec<String>,
    /// Indices (in call order, from 0) of `SMBus(bus)` calls that fail with
    /// `FileNotFoundError`.
    pub fail_opens: BTreeSet<u64>,
    /// Indices (in call order, from 0, counting every attempt) of
    /// `write_word_data` calls that raise `OSError`.
    pub fail_writes: BTreeSet<u64>,
    /// `robot_hat.robot.User`.
    pub user: String,
    /// The clock's start value (`time.time()`).
    pub time0: f64,
}

/// `i2cdetect -y 1` output with only the Robot HAT MCU (0x14) present.
pub const I2CDETECT_HAT: &str = "     0  1  2  3  4  5  6  7  8  9  a  b  c  d  e  f\n\
00:                         -- -- -- -- -- -- -- -- \n\
10: -- -- -- -- 14 -- -- -- -- -- -- -- -- -- -- -- \n\
20: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n\
30: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n\
40: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n\
50: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n\
60: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n\
70: -- -- -- -- -- -- -- --                         \n";

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig {
            which_found: vec!["pinctrl".to_string()],
            command_paths: vec![("i2cdetect".to_string(), "/usr/sbin/i2cdetect".to_string())],
            scan_outputs: vec![I2CDETECT_HAT.to_string()],
            fail_opens: BTreeSet::new(),
            fail_writes: BTreeSet::new(),
            user: "pi".to_string(),
            time0: 1000.0,
        }
    }
}

#[derive(Debug)]
struct SimState {
    config: SimConfig,
    clock: f64,
    opens: u64,
    writes: u64,
    scans: usize,
    events: Vec<Event>,
}

/// A recording, deterministic [`Platform`] for tests. Clones share state, so
/// a test keeps one handle while the robot owns another.
#[derive(Clone, Debug)]
pub struct SimPlatform(Arc<Mutex<SimState>>);

impl SimPlatform {
    pub fn new(config: SimConfig) -> SimPlatform {
        let clock = config.time0;
        SimPlatform(Arc::new(Mutex::new(SimState {
            config,
            clock,
            opens: 0,
            writes: 0,
            scans: 0,
            events: Vec::new(),
        })))
    }

    fn state(&self) -> MutexGuard<'_, SimState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Remove and return the events recorded so far.
    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut self.state().events)
    }

    /// The simulated clock.
    pub fn clock(&self) -> f64 {
        self.state().clock
    }
}

impl Platform for SimPlatform {
    fn smbus_open(&mut self, bus: i64) -> PyResult<usize> {
        let mut s = self.state();
        let h = s.opens as usize;
        let fail = s.config.fail_opens.contains(&s.opens);
        s.opens += 1;
        s.events.push(Event::Open { bus, h, fail });
        if fail {
            return Err(PyErr::os_error(
                libc::ENOENT,
                Some(&format!("/dev/i2c-{}", bus)),
            ));
        }
        Ok(h)
    }

    fn smbus_write_word_data(
        &mut self,
        handle: usize,
        addr: i64,
        reg: i64,
        value: i128,
    ) -> PyResult<()> {
        let mut s = self.state();
        let fail = s.config.fail_writes.contains(&s.writes);
        s.writes += 1;
        s.events.push(Event::WriteWord {
            h: handle,
            addr,
            reg,
            value,
            fail,
        });
        if fail {
            return Err(PyErr::os_error(libc::EREMOTEIO, None));
        }
        Ok(())
    }

    fn command_exists(&mut self, cmd: &str) -> PyResult<bool> {
        let mut s = self.state();
        let found = s.config.which_found.iter().any(|c| c == cmd);
        s.events.push(Event::Which {
            cmd: cmd.to_string(),
            found,
        });
        Ok(found)
    }

    fn command_path(&mut self, cmd: &str) -> PyResult<String> {
        let mut s = self.state();
        let path = s
            .config
            .command_paths
            .iter()
            .find(|(c, _)| c == cmd)
            .map(|(_, p)| p.clone())
            .unwrap_or_default();
        s.events.push(Event::Path {
            cmd: cmd.to_string(),
            path: path.clone(),
        });
        Ok(path)
    }

    fn run_command(&mut self, cmd: &str) -> PyResult<String> {
        let mut s = self.state();
        s.events.push(Event::Run {
            cmd: cmd.to_string(),
        });
        if !cmd.contains("i2cdetect") {
            return Ok(String::new());
        }
        let k = s.scans;
        s.scans += 1;
        let outs = &s.config.scan_outputs;
        Ok(match outs.len() {
            0 => String::new(),
            len => outs[k.min(len - 1)].clone(),
        })
    }

    fn popen(&mut self, cmd: &str) -> PyResult<()> {
        self.state().events.push(Event::Popen {
            cmd: cmd.to_string(),
        });
        Ok(())
    }

    fn fix_owner(
        &mut self,
        path: &str,
        mode: Option<&str>,
        owner: Option<&str>,
        created_dirs: &[String],
    ) -> PyResult<()> {
        self.state().events.push(Event::FixOwner {
            path: path.to_string(),
            mode: mode.map(str::to_string),
            owner: owner.map(str::to_string),
            dirs: created_dirs.to_vec(),
        });
        Ok(())
    }

    fn sleep(&mut self, secs: Num) -> PyResult<()> {
        let mut s = self.state();
        s.clock += secs.to_f64();
        s.events.push(Event::Sleep { secs });
        Ok(())
    }

    fn time(&mut self) -> f64 {
        self.state().clock
    }

    fn stdout(&mut self, text: &str) {
        let mut s = self.state();
        if let Some(Event::Print { text: t }) = s.events.last_mut() {
            t.push_str(text);
        } else {
            s.events.push(Event::Print {
                text: text.to_string(),
            });
        }
    }

    fn user_name(&mut self) -> PyResult<String> {
        Ok(self.state().config.user.clone())
    }
}

/// `print(text)`.
pub fn print(p: &mut dyn Platform, text: &str) {
    p.stdout(text);
    p.stdout("\n");
}
