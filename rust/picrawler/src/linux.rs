//! Section 6b (feature `linux`): the real [`Platform`] for a Raspberry Pi,
//! doing what `smbus2`, `robot_hat.utils` and the `time` module do.
//!
//! Compiled and reviewed, but **unproven until it runs on a PiCrawler**
//! (PLAN.md phase 6b): the parity tests use [`crate::platform::SimPlatform`].

use crate::platform::Platform;
use crate::py::text::strip;
use crate::py::{Float, Int, Num, PyErr, PyResult};
use std::ffi::{CString, OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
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

// The kernel's layouts on every target (32-bit ARM included): the union is
// 34 bytes (I2C_SMBUS_BLOCK_MAX + 2), and the ioctl struct is two bytes,
// two of padding, a u32 and a pointer.
const _: () = assert!(std::mem::size_of::<I2cSmbusData>() == 34);
const _: () = assert!(std::mem::align_of::<I2cSmbusData>() == 2);
const _: () = assert!(std::mem::offset_of!(I2cSmbusIoctlData, command) == 1);
const _: () = assert!(std::mem::offset_of!(I2cSmbusIoctlData, size) == 4);
const _: () = assert!(std::mem::offset_of!(I2cSmbusIoctlData, data) == 8);
const _: () =
    assert!(std::mem::size_of::<I2cSmbusIoctlData>() == 8 + std::mem::size_of::<*mut u8>());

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

/// `subprocess` and `os.popen` refuse a command holding a NUL byte with
/// `ValueError` before starting anything.
fn check_nul(cmd: &str) -> PyResult<()> {
    if cmd.contains('\0') {
        Err(PyErr::value("embedded null byte"))
    } else {
        Ok(())
    }
}

/// Run `cmd` with `/bin/sh -c` and return what it prints. With
/// `merge_stderr`, like `subprocess.Popen(cmd, shell=True, stdout=PIPE,
/// stderr=STDOUT)`; without, like `os.popen(cmd)`: only stdout is
/// captured and stderr stays on the terminal.
fn shell_output(cmd: &str, merge_stderr: bool) -> PyResult<Vec<u8>> {
    check_nul(cmd)?;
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
    let stderr = if merge_stderr {
        let writer2 = writer
            .try_clone()
            .map_err(|e| PyErr::os_error(e.raw_os_error().unwrap_or(libc::EIO), None))?;
        Stdio::from(writer2)
    } else {
        Stdio::inherit()
    };
    // The Command, and with it the parent's copies of the write end, is
    // dropped at the end of this statement, so read_to_end below sees EOF
    // once the shell (and anything it started) exits.
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::inherit())
        .stdout(Stdio::from(writer))
        .stderr(stderr)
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
            let arg = slave_arg(addr)?;
            // SAFETY: I2C_SLAVE takes the address as an integer argument;
            // fcntl.ioctl passes it as a C int, and so does this call.
            if unsafe { libc::ioctl(bus.fd, I2C_SLAVE as _, arg) } < 0 {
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
        check_nul(cmd)?;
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
        let found = command_path_in(OsStr::new(cmd), std::env::var_os("PATH"));
        String::from_utf8(found.into_vec()).map_err(|_| {
            PyErr::unsupported("command path is not UTF-8 (Python returns surrogates)")
        })
    }

    fn run_command(&mut self, cmd: &str) -> PyResult<String> {
        let out = shell_output(cmd, true)?;
        String::from_utf8(out).map_err(|_| {
            PyErr::unsupported("command output is not UTF-8 (Python raises UnicodeDecodeError)")
        })
    }

    fn fix_owner(
        &mut self,
        path: &str,
        mode: Option<&str>,
        owner: Option<&str>,
        created_dirs: &[String],
    ) -> PyResult<()> {
        crate::filedb::fix_owner_os(path, mode, owner, created_dirs);
        Ok(())
    }

    fn popen(&mut self, cmd: &str) -> PyResult<()> {
        check_nul(cmd)?;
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
        let ns = sleep_ns(secs)?;
        std::thread::sleep(Duration::from_nanos(ns));
        Ok(())
    }

    fn time(&mut self) -> f64 {
        let ns = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i64,
            Err(e) => -(e.duration().as_nanos() as i64),
        };
        seconds_from_ns(ns)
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
        let out = shell_output("echo ${SUDO_USER:-$LOGNAME}", false)?;
        let text = String::from_utf8(out).map_err(|_| {
            PyErr::unsupported("user name is not UTF-8 (Python raises UnicodeDecodeError)")
        })?;
        let user = strip(first_line(&text)).to_string();
        self.user = Some(user.clone());
        Ok(user)
    }
}

const SEC_TO_NS: i64 = 1_000_000_000;

/// `time.sleep(secs)`'s conversion to nanoseconds (CPython
/// `pytime_from_object` with `_PyTime_ROUND_TIMEOUT`, then the sign check):
/// NaN is a `ValueError`, anything outside a signed 64-bit count of
/// nanoseconds an `OverflowError` (checked before the sign, so `-1e300`
/// overflows), and a negative length a `ValueError`.
fn sleep_ns(secs: Num) -> PyResult<u64> {
    let overflow = || PyErr::overflow("timestamp out of range for C PyTime_t");
    let ns = match secs {
        Float(v) => {
            if v.is_nan() {
                return Err(PyErr::value("Invalid value NaN (not a number)"));
            }
            let d = v * 1e9;
            // _PyTime_ROUND_UP: away from zero.
            let d = if d >= 0.0 { d.ceil() } else { d.floor() };
            if !((i64::MIN as f64) <= d && d < -(i64::MIN as f64)) {
                return Err(overflow());
            }
            d as i64
        }
        Int(v) => i64::try_from(v)
            .ok()
            .and_then(|s| s.checked_mul(SEC_TO_NS))
            .ok_or_else(overflow)?,
    };
    if ns < 0 {
        return Err(PyErr::value("sleep length must be non-negative"));
    }
    Ok(ns as u64)
}

/// `time.time()`'s nanoseconds-to-float step (CPython
/// `PyTime_AsSecondsDouble`): whole seconds divide as integers, the rest as
/// `(double)ns / 1e9`.
fn seconds_from_ns(ns: i64) -> f64 {
    if ns % SEC_TO_NS == 0 {
        (ns / SEC_TO_NS) as f64
    } else {
        ns as f64 / 1e9
    }
}

/// `readline()` on `os.popen`'s text stream: universal newlines, so the
/// line ends at the first `\n`, `\r` or `\r\n` (translated to `\n`, which
/// `strip()` then removes anyway).
fn first_line(text: &str) -> &str {
    match text.find(['\n', '\r']) {
        Some(i) => &text[..i],
        None => text,
    }
}

/// `fcntl.ioctl(fd, I2C_SLAVE, address)` parses the address as a C int.
fn slave_arg(addr: i64) -> PyResult<libc::c_int> {
    if addr > libc::c_int::MAX as i64 {
        Err(PyErr::overflow("signed integer is greater than maximum"))
    } else if addr < libc::c_int::MIN as i64 {
        Err(PyErr::overflow("signed integer is less than minimum"))
    } else {
        Ok(addr as libc::c_int)
    }
}

/// `os.confstr("CS_PATH")` on glibc and musl: `shutil.which`'s search path
/// when `PATH` is unset.
const CS_PATH: &[u8] = b"/bin:/usr/bin";

/// `robot_hat.utils.command_path(cmd)`: `shutil.which(cmd)`, then the sbin
/// directories (`os.path.isfile` and `os.access(X_OK)`); empty when not
/// found. `path_var` is the `PATH` environment variable.
fn command_path_in(cmd: &OsStr, path_var: Option<OsString>) -> OsString {
    if let Some(found) = shutil_which(cmd, path_var) {
        return found;
    }
    for d in ["/usr/sbin", "/sbin", "/usr/local/sbin"] {
        let name = join(d.as_bytes(), cmd.as_bytes());
        if is_file(&name) && x_ok(&name) {
            return OsString::from_vec(name);
        }
    }
    OsString::new()
}

/// CPython 3.13 `shutil.which(cmd)` on POSIX.
fn shutil_which(cmd: &OsStr, path_var: Option<OsString>) -> Option<OsString> {
    let (dirname, base) = path_split(cmd.as_bytes());
    let path: Vec<u8> = if !dirname.is_empty() {
        // A command with a directory part is only looked up there.
        let name = join(dirname, base);
        return which_access(&name).then(|| OsString::from_vec(name));
    } else {
        match path_var {
            Some(p) => p.into_vec(),
            None => CS_PATH.to_vec(),
        }
    };
    // PATH='' matches nothing (bpo-35755); PATH=':' means the current
    // directory.
    if path.is_empty() {
        return None;
    }
    let mut seen: Vec<&[u8]> = Vec::new();
    for dir in path.split(|&b| b == b':') {
        if seen.contains(&dir) {
            continue;
        }
        seen.push(dir);
        let name = join(dir, base);
        if which_access(&name) {
            return Some(OsString::from_vec(name));
        }
    }
    None
}

/// `os.path.split(p)` (posixpath).
fn path_split(p: &[u8]) -> (&[u8], &[u8]) {
    let i = p.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
    let (mut head, tail) = p.split_at(i);
    if !head.is_empty() && head.iter().any(|&b| b != b'/') {
        while head.last() == Some(&b'/') {
            head = &head[..head.len() - 1];
        }
    }
    (head, tail)
}

/// `os.path.join(a, b)` (posixpath, two parts).
fn join(a: &[u8], b: &[u8]) -> Vec<u8> {
    if b.first() == Some(&b'/') || a.is_empty() {
        b.to_vec()
    } else if a.last() == Some(&b'/') {
        [a, b].concat()
    } else {
        [a, b"/", b].concat()
    }
}

/// `os.path.isfile(path)`: follows symlinks; any error is `False`.
fn is_file(path: &[u8]) -> bool {
    std::fs::metadata(OsStr::from_bytes(path))
        .map(|m| m.is_file())
        .unwrap_or(false)
}

/// `os.access(path, os.X_OK)`; a path with a NUL byte is `False`.
fn x_ok(path: &[u8]) -> bool {
    match CString::new(path) {
        // SAFETY: `c` is a valid NUL-terminated path.
        Ok(c) => unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 },
        Err(_) => false,
    }
}

/// `shutil._access_check`: exists, executable, not a directory.
fn which_access(path: &[u8]) -> bool {
    match std::fs::metadata(OsStr::from_bytes(path)) {
        Ok(m) => !m.is_dir() && x_ok(path),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    //! Expected values come from CPython 3.13 and robot_hat 2.5 (see each
    //! test). Run with `cargo test -p picrawler --features linux`.
    use super::*;
    use crate::py::PyExc;
    use std::os::unix::fs::PermissionsExt;

    fn err(r: PyResult<impl std::fmt::Debug>) -> (PyExc, String) {
        let e = r.expect_err("expected an error");
        (e.exc, e.msg)
    }

    const OVERFLOW: &str = "timestamp out of range for C PyTime_t";

    #[test]
    fn sleep_lengths_match_python() {
        // math.ceil(v * 1e9) in Python
        for (v, ns) in [
            (0.01, 10_000_000u64),
            (0.001, 1_000_000),
            (0.15, 150_000_000),
            (1e-10, 1),
            (2.5, 2_500_000_000),
            (0.0, 0),
            (-0.0, 0),
            (9223372036.0, 9_223_372_036_000_000_000),
            (9223372036.854775, 9_223_372_036_854_774_784),
        ] {
            assert_eq!(sleep_ns(Float(v)), Ok(ns), "{v}");
        }
        assert_eq!(sleep_ns(Int(0)), Ok(0));
        assert_eq!(sleep_ns(Int(9_223_372_036)), Ok(9_223_372_036_000_000_000));
    }

    #[test]
    fn sleep_errors_match_python() {
        // time.sleep(v) in Python 3.13: overflow is checked before the sign.
        for v in [
            -1e300,
            1e10,
            9223372036.854776,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            assert_eq!(
                err(sleep_ns(Float(v))),
                (PyExc::OverflowError, OVERFLOW.into()),
                "{v}"
            );
        }
        for v in [1i128 << 63, 10_000_000_000, -10_000_000_000, 9_223_372_037] {
            assert_eq!(
                err(sleep_ns(Int(v))),
                (PyExc::OverflowError, OVERFLOW.into()),
                "{v}"
            );
        }
        let negative = (
            PyExc::ValueError,
            "sleep length must be non-negative".into(),
        );
        assert_eq!(err(sleep_ns(Float(-1e-10))), negative);
        assert_eq!(err(sleep_ns(Int(-1))), negative);
        assert_eq!(
            err(sleep_ns(Float(f64::NAN))),
            (PyExc::ValueError, "Invalid value NaN (not a number)".into())
        );
    }

    #[test]
    fn time_conversion_matches_python() {
        // ns / 1e9 (or float(ns // 10**9) for whole seconds) in Python. The
        // first value is one where secs + nanos / 1e9 is one bit off.
        for (ns, secs) in [
            (1_636_378_608_205_740_996i64, 1636378608.2057412),
            (1_700_000_000_123_456_789, 1700000000.1234567),
            (1_765_000_000_000_000_000, 1765000000.0),
            (-1_500_000_000, -1.5),
            (999_999_999, 0.999999999),
            (-7, -7e-09),
        ] {
            assert_eq!(seconds_from_ns(ns), secs, "{ns}");
        }
        assert_ne!(1636378608.0 + 205740996.0 / 1e9, 1636378608.2057412);
    }

    #[test]
    fn first_line_uses_universal_newlines() {
        assert_eq!(first_line("pi\n"), "pi");
        assert_eq!(first_line("pi\r\nroot\n"), "pi");
        assert_eq!(first_line("pi\rroot"), "pi");
        assert_eq!(first_line("pi"), "pi");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn slave_address_is_a_c_int() {
        // fcntl.ioctl(fd, I2C_SLAVE, addr) in Python
        assert_eq!(slave_arg(0x14), Ok(0x14));
        assert_eq!(slave_arg(-1), Ok(-1));
        assert_eq!(
            err(slave_arg(1 << 31)),
            (
                PyExc::OverflowError,
                "signed integer is greater than maximum".into()
            )
        );
        assert_eq!(
            err(slave_arg(-(1 << 31) - 1)),
            (
                PyExc::OverflowError,
                "signed integer is less than minimum".into()
            )
        );
    }

    #[test]
    fn nul_bytes_are_value_errors() {
        // subprocess.Popen / check_output / os.popen("a\0b") in Python
        let e = (PyExc::ValueError, "embedded null byte".to_string());
        let mut p = LinuxPlatform::new();
        assert_eq!(err(p.run_command("a\0b")), e);
        assert_eq!(err(p.command_exists("a\0b")), e);
        assert_eq!(err(p.popen("a\0b")), e);
        // shutil.which and os.path.isfile swallow it: not found
        assert_eq!(p.command_path("a\0b"), Ok(String::new()));
    }

    #[test]
    fn path_split_and_join_match_posixpath() {
        // os.path.split / os.path.join in Python
        let split = |p: &str| {
            let (h, t) = path_split(p.as_bytes());
            (
                String::from_utf8(h.to_vec()).unwrap(),
                String::from_utf8(t.to_vec()).unwrap(),
            )
        };
        assert_eq!(split("i2cdetect"), ("".into(), "i2cdetect".into()));
        assert_eq!(
            split("/usr/sbin/i2cdetect"),
            ("/usr/sbin".into(), "i2cdetect".into())
        );
        assert_eq!(split("a//b"), ("a".into(), "b".into()));
        assert_eq!(split("//b"), ("//".into(), "b".into()));
        assert_eq!(split("a/"), ("a".into(), "".into()));
        let join = |a: &str, b: &str| String::from_utf8(join(a.as_bytes(), b.as_bytes())).unwrap();
        assert_eq!(join("/usr/sbin", "x"), "/usr/sbin/x");
        assert_eq!(join("/usr/sbin/", "x"), "/usr/sbin/x");
        assert_eq!(join("", "x"), "x");
        assert_eq!(join("/usr/sbin", "/bin/x"), "/bin/x");
    }

    /// A fresh directory with an executable `tool`, a non-executable `data`
    /// and a directory `folder` (made executable).
    fn tool_dir(tag: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("picrawler-which-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("folder")).unwrap();
        for (name, mode) in [("tool", 0o755), ("data", 0o644)] {
            let f = d.join(name);
            std::fs::write(&f, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        d
    }

    #[test]
    fn command_path_matches_robot_hat() {
        // robot_hat.utils.command_path(cmd) with os.environ["PATH"] set as
        // below, checked in Python on this layout.
        let d = tool_dir("cp");
        let ds = d.to_str().unwrap().to_string();
        let find = |cmd: &str, path: Option<&str>| {
            command_path_in(OsStr::new(cmd), path.map(OsString::from))
                .into_string()
                .unwrap()
        };
        let tool = format!("{ds}/tool");
        assert_eq!(find("tool", Some(&ds)), tool);
        assert_eq!(find("tool", Some(&format!("/nonexistent:{ds}:{ds}"))), tool);
        assert_eq!(find("data", Some(&ds)), "");
        assert_eq!(find("folder", Some(&ds)), "");
        assert_eq!(find("tool", Some("")), "");
        assert_eq!(find("tool", None), "");
        assert_eq!(find(&tool, Some("")), tool);
        assert_eq!(find(&format!("{ds}/data"), Some(&ds)), "");
        // an executable directory is not a command, in PATH or in sbin
        assert_eq!(find(&format!("{ds}/folder"), Some("")), "");
        // a relative command with a directory part is returned as given
        // (the sbin fallback would give "/usr/sbin/../..")
        let cwd = std::env::current_dir().unwrap();
        let ups = "../".repeat(cwd.components().count() - 1);
        let rel = format!("{ups}{}/tool", ds.trim_start_matches('/'));
        assert_eq!(find(&rel, Some("")), rel);
        // sh is in /bin or /usr/bin; with PATH unset, CS_PATH finds it
        assert!(["/bin/sh", "/usr/bin/sh"].contains(&find("sh", None).as_str()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn shell_output_merges_stderr_only_when_asked() {
        let both = shell_output("echo out; echo err >&2; exit 3", true).unwrap();
        assert_eq!(both, b"out\nerr\n");
        let only = shell_output("echo out; echo err >&2", false).unwrap();
        assert_eq!(only, b"out\n");
        let mut p = LinuxPlatform::new();
        assert_eq!(p.run_command("printf 'a\\nb'"), Ok("a\nb".to_string()));
        assert_eq!(p.command_exists("sh"), Ok(true));
        assert_eq!(p.command_exists("picrawler-no-such-command"), Ok(false));
    }
}
