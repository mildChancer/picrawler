//! Section 6b (feature `linux`): the real [`Platform`] for a Raspberry Pi,
//! doing what `smbus2`, `robot_hat.utils` and the `time` module do.
//!
//! Compiled and reviewed, but **unproven until it runs on a PiCrawler**
//! (PLAN.md phase 6b): the parity tests use [`crate::platform::SimPlatform`].

use crate::platform::Platform;
use crate::py::text::strip;
use crate::py::{Num, PyErr, PyExc, PyResult};
use std::ffi::CString;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const I2C_SLAVE: libc::c_ulong = 0x0703;
const I2C_FUNCS: libc::c_ulong = 0x0705;
const I2C_SMBUS: libc::c_ulong = 0x0720;
const I2C_SMBUS_WRITE: u8 = 0;
const I2C_SMBUS_WORD_DATA: u32 = 3;

/// `union i2c_smbus_data` from `<linux/i2c.h>`.
#[repr(C)]
#[allow(dead_code)]
union I2cSmbusData {
    byte: u8,
    word: u16,
    block: [u8; 34],
}

/// `struct i2c_smbus_ioctl_data` from `<linux/i2c-dev.h>`.
#[repr(C)]
struct I2cSmbusIoctlData {
    read_write: u8,
    command: u8,
    size: u32,
    data: *mut I2cSmbusData,
}

/// One `smbus2.SMBus` object.
struct Bus {
    fd: libc::c_int,
    /// The address set with `I2C_SLAVE` (smbus2 `_set_address` caches it).
    address: Option<i64>,
}

/// The Raspberry Pi platform.
#[derive(Default)]
pub struct LinuxPlatform {
    buses: Vec<Bus>,
    user: Option<String>,
}

impl LinuxPlatform {
    pub fn new() -> LinuxPlatform {
        LinuxPlatform::default()
    }
}

impl Drop for LinuxPlatform {
    fn drop(&mut self) {
        for bus in &self.buses {
            // SAFETY: fd was returned by open() and is closed once.
            unsafe {
                libc::close(bus.fd);
            }
        }
    }
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

/// Run `cmd` with `/bin/sh -c`, stdout and stderr merged, like
/// `subprocess.Popen(cmd, shell=True, stdout=PIPE, stderr=STDOUT)`.
fn shell_output(cmd: &str) -> PyResult<Vec<u8>> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: pipe() fills `fds` with two new descriptors.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(PyErr::os_error(last_errno(), None));
    }
    // SAFETY: the descriptors are fresh and owned by these Files.
    let (mut reader, writer) = unsafe {
        use std::os::fd::FromRawFd;
        (
            std::fs::File::from_raw_fd(fds[0]),
            std::fs::File::from_raw_fd(fds[1]),
        )
    };
    let writer2 = writer
        .try_clone()
        .map_err(|e| PyErr::os_error(e.raw_os_error().unwrap_or(libc::EIO), None))?;
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::inherit())
        .stdout(Stdio::from(writer))
        .stderr(Stdio::from(writer2))
        .spawn()
        .map_err(|e| PyErr::os_error(e.raw_os_error().unwrap_or(libc::EIO), Some("/bin/sh")))?;
    let mut out = Vec::new();
    let read = reader.read_to_end(&mut out);
    let _ = child.wait();
    read.map_err(|e| PyErr::os_error(e.raw_os_error().unwrap_or(libc::EIO), None))?;
    Ok(out)
}

impl Platform for LinuxPlatform {
    fn smbus_open(&mut self, bus: i64) -> PyResult<usize> {
        let path = format!("/dev/i2c-{}", bus);
        let c = CString::new(path.clone()).map_err(|_| PyErr::unsupported("NUL in bus path"))?;
        // SAFETY: `c` is a valid NUL-terminated path.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(PyErr::os_error(last_errno(), Some(&path)));
        }
        // smbus2 reads the adapter's functionality right after opening.
        let mut funcs: libc::c_ulong = 0;
        // SAFETY: I2C_FUNCS writes one unsigned long into `funcs`.
        if unsafe { libc::ioctl(fd, I2C_FUNCS as _, &mut funcs) } < 0 {
            let errno = last_errno();
            // smbus2 leaks the descriptor here; closing it changes nothing
            // observable.
            unsafe { libc::close(fd) };
            return Err(PyErr::os_error(errno, None));
        }
        self.buses.push(Bus { fd, address: None });
        Ok(self.buses.len() - 1)
    }

    fn smbus_write_word_data(
        &mut self,
        handle: usize,
        addr: i64,
        reg: i64,
        value: i128,
    ) -> PyResult<()> {
        let bus = self
            .buses
            .get_mut(handle)
            .ok_or_else(|| PyErr::unsupported("unknown SMBus handle"))?;
        if bus.address != Some(addr) {
            // SAFETY: I2C_SLAVE takes the address as an integer argument.
            if unsafe { libc::ioctl(bus.fd, I2C_SLAVE as _, addr as libc::c_ulong) } < 0 {
                return Err(PyErr::os_error(last_errno(), None));
            }
            bus.address = Some(addr);
        }
        let mut data = I2cSmbusData { block: [0; 34] };
        data.word = (value & 0xFFFF) as u16;
        let mut msg = I2cSmbusIoctlData {
            read_write: I2C_SMBUS_WRITE,
            command: (reg & 0xFF) as u8,
            size: I2C_SMBUS_WORD_DATA,
            data: &mut data,
        };
        // SAFETY: `msg` points at `data`; both live across the call.
        if unsafe { libc::ioctl(bus.fd, I2C_SMBUS as _, &mut msg) } < 0 {
            return Err(PyErr::os_error(last_errno(), None));
        }
        Ok(())
    }

    fn command_exists(&mut self, cmd: &str) -> PyResult<bool> {
        // subprocess.check_output(['which', cmd]): CalledProcessError → False
        let status = Command::new("which")
            .arg(cmd)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| {
                PyErr::os_error(e.raw_os_error().unwrap_or(libc::ENOENT), Some("which"))
            })?;
        Ok(status.success())
    }

    fn command_path(&mut self, cmd: &str) -> PyResult<String> {
        // shutil.which(cmd): PATH (default: confstr CS_PATH), first entry
        // that exists, is executable and is not a directory.
        let path_var = std::env::var("PATH").unwrap_or_else(|_| "/bin:/usr/bin".to_string());
        if !path_var.is_empty() {
            let mut seen: Vec<&str> = Vec::new();
            for d in path_var.split(':') {
                if seen.contains(&d) {
                    continue;
                }
                seen.push(d);
                let name = join(d, cmd);
                if which_access(&name) {
                    return Ok(name);
                }
            }
        }
        // then the sbin directories: isfile() and access(X_OK)
        for d in ["/usr/sbin", "/sbin", "/usr/local/sbin"] {
            let name = join(d, cmd);
            if std::fs::metadata(&name)
                .map(|m| m.is_file())
                .unwrap_or(false)
                && x_ok(&name)
            {
                return Ok(name);
            }
        }
        Ok(String::new())
    }

    fn run_command(&mut self, cmd: &str) -> PyResult<String> {
        let out = shell_output(cmd)?;
        String::from_utf8(out).map_err(|_| {
            PyErr::unsupported("command output is not UTF-8 (Python raises UnicodeDecodeError)")
        })
    }

    fn popen(&mut self, cmd: &str) -> PyResult<()> {
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(cmd)
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| PyErr::os_error(e.raw_os_error().unwrap_or(libc::EIO), Some("/bin/sh")))?;
        // Not waited for, like os.popen() whose result is dropped; reap it
        // in the background so it does not linger as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    fn sleep(&mut self, secs: Num) -> PyResult<()> {
        let s = secs.to_f64();
        if s.is_nan() {
            return Err(PyErr::value("Invalid value NaN (not a number)"));
        }
        if s < 0.0 {
            return Err(PyErr::value("sleep length must be non-negative"));
        }
        let d = Duration::try_from_secs_f64(s).map_err(|_| {
            PyErr::new(
                PyExc::OverflowError,
                "timestamp too large to convert to C PyTime_t",
            )
        })?;
        std::thread::sleep(d);
        Ok(())
    }

    fn time(&mut self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn stdout(&mut self, text: &str) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }

    fn user_name(&mut self) -> PyResult<String> {
        if let Some(u) = &self.user {
            return Ok(u.clone());
        }
        // os.popen('echo ${SUDO_USER:-$LOGNAME}').readline().strip()
        let out = shell_output("echo ${SUDO_USER:-$LOGNAME}")?;
        let text = String::from_utf8_lossy(&out);
        let first = match text.find('\n') {
            Some(i) => &text[..=i],
            None => &text[..],
        };
        let user = strip(first).to_string();
        self.user = Some(user.clone());
        Ok(user)
    }
}

/// `os.path.join(dir, name)` for a plain name.
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir.ends_with('/') {
        format!("{}{}", dir, name)
    } else {
        format!("{}/{}", dir, name)
    }
}

/// `os.access(path, os.X_OK)`.
fn x_ok(path: &str) -> bool {
    match CString::new(path) {
        // SAFETY: `c` is a valid NUL-terminated path.
        Ok(c) => unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 },
        Err(_) => false,
    }
}

/// `shutil._access_check`: exists, executable, not a directory.
fn which_access(path: &str) -> bool {
    match std::fs::metadata(path) {
        Ok(m) => !m.is_dir() && x_ok(path),
        Err(_) => false,
    }
}
