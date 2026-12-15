//! Section 5: `robot_hat.fileDB`, the `name = value` file that stores the
//! servo offsets. Works on the real file system, like Python, with the same
//! line handling (universal newlines, the skipped last line, PLAN.md
//! Q15–Q16) and the same `OSError` messages.

use crate::platform::{print, Platform};
use crate::py::text::{readlines_universal, strip};
use crate::py::{Float, PyErr, PyExc, PyResult};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;

/// The header `fileDB` writes into a new file.
pub const HEADER: &str = "# robot-hat config and calibration value of robots\n\n";

/// `robot_hat.fileDB`.
#[derive(Clone, Debug)]
pub struct FileDb {
    pub db: String,
}

fn errno_of(e: &std::io::Error) -> PyResult<i32> {
    e.raw_os_error()
        .ok_or_else(|| PyErr::unsupported(format!("I/O error without errno: {}", e)))
}

/// An `OSError` for a failed call on `path`, as CPython reports it.
fn os_err(e: &std::io::Error, path: &str) -> PyErr {
    match errno_of(e) {
        Ok(errno) => PyErr::os_error(errno, Some(path)),
        Err(u) => u,
    }
}

/// `os.path.exists` (follows symlinks; any error means `False`).
fn exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

fn isfile(path: &str) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

fn isdir(path: &str) -> bool {
    fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false)
}

/// `posixpath.split(p)`.
fn posix_split(p: &str) -> (&str, &str) {
    let i = p.rfind('/').map(|i| i + 1).unwrap_or(0);
    let (head, tail) = p.split_at(i);
    if !head.is_empty() && head.chars().any(|c| c != '/') {
        (head.trim_end_matches('/'), tail)
    } else {
        (head, tail)
    }
}

/// `os.mkdir(name, mode)`.
fn mkdir(name: &str, mode: u32) -> PyResult<()> {
    fs::DirBuilder::new()
        .mode(mode)
        .create(name)
        .map_err(|e| os_err(&e, name))
}

/// `os.makedirs(name, mode)` (`exist_ok=False`): parents get the default
/// mode `0o777`, only the leaf gets `mode`.
fn makedirs(name: &str, mode: u32) -> PyResult<()> {
    let (mut head, mut tail) = posix_split(name);
    if tail.is_empty() {
        (head, tail) = posix_split(head);
    }
    if !head.is_empty() && !tail.is_empty() && !exists(head) {
        match makedirs(head, 0o777) {
            Ok(()) => {}
            Err(e) if e.exc == PyExc::FileExistsError => {}
            Err(e) => return Err(e),
        }
        if tail == "." {
            return Ok(());
        }
    }
    mkdir(name, mode)
}

/// An `OSError` raised after a successful `open`: CPython gives it no
/// file name (`[Errno 28] No space left on device`).
fn io_err(e: &std::io::Error) -> PyErr {
    match errno_of(e) {
        Ok(errno) => PyErr::os_error(errno, None),
        Err(u) => u,
    }
}

/// `open(path, 'w').write(text)` and `close()`. A failed write (a full SD
/// card) or close is an `OSError`, as in Python; like Python, the file has
/// already been emptied by then.
fn write_text(path: &str, text: &str) -> PyResult<()> {
    use std::os::fd::IntoRawFd;
    let mut f = fs::File::create(path).map_err(|e| os_err(&e, path))?;
    f.write_all(text.as_bytes()).map_err(|e| io_err(&e))?;
    let fd = f.into_raw_fd();
    // SAFETY: `fd` came from into_raw_fd() and is closed exactly once.
    if unsafe { libc::close(fd) } != 0 {
        return Err(io_err(&std::io::Error::last_os_error()));
    }
    Ok(())
}

/// Why `open(path, 'r').readlines()` failed.
enum ReadFailure {
    /// The `open` call raised this `OSError`.
    Open(PyErr),
    /// Reading after a successful `open` raised this `OSError`.
    Io(PyErr),
    /// The file is not valid UTF-8 (Python: `UnicodeDecodeError`).
    Decode,
}

/// `open(path, 'r').readlines()` (UTF-8, universal newlines).
fn read_lines(path: &str) -> Result<Vec<String>, ReadFailure> {
    let mut f = fs::File::open(path).map_err(|e| ReadFailure::Open(os_err(&e, path)))?;
    // CPython's FileIO refuses directories right after opening them.
    match f.metadata() {
        Ok(m) if m.is_dir() => {
            return Err(ReadFailure::Open(PyErr::os_error(libc::EISDIR, Some(path))))
        }
        Ok(_) => {}
        Err(e) => return Err(ReadFailure::Io(io_err(&e))),
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)
        .map_err(|e| ReadFailure::Io(io_err(&e)))?;
    let text = String::from_utf8(bytes).map_err(|_| ReadFailure::Decode)?;
    Ok(readlines_universal(&text))
}

/// `line.split('=')[0].strip() == name` for a line not starting with `#`.
fn names(line: &str, name: &str) -> bool {
    !line.starts_with('#') && strip(line.split('=').next().unwrap_or("")) == name
}

impl FileDb {
    /// `fileDB(db, mode, owner)`: make sure the file exists (creating its
    /// directory and header), then `sudo chmod`/`sudo chown` it (PLAN.md
    /// Q24).
    pub fn new(
        p: &mut dyn Platform,
        db: &str,
        mode: Option<&str>,
        owner: Option<&str>,
    ) -> PyResult<FileDb> {
        if db.contains('\0') {
            return Err(PyErr::unsupported("NUL byte in the offsets path"));
        }
        let fdb = FileDb { db: db.to_string() };
        fdb.file_check_create(p, mode, owner)?;
        Ok(fdb)
    }

    fn file_check_create(
        &self,
        p: &mut dyn Platform,
        mode: Option<&str>,
        owner: Option<&str>,
    ) -> PyResult<()> {
        let file_path = self.db.as_str();
        // dir = file_path.rsplit('/', 1)[0]
        let dir = match file_path.rfind('/') {
            Some(i) => &file_path[..i],
            None => file_path,
        };
        if exists(file_path) {
            if !isfile(file_path) {
                print(
                    p,
                    "Could not create file, there is a folder with the same name",
                );
                return Ok(());
            }
        } else {
            if exists(dir) {
                if !isdir(dir) {
                    print(
                        p,
                        "Could not create directory, there is a file with the same name",
                    );
                    return Ok(());
                }
            } else {
                makedirs(dir, 0o754)?;
                p.sleep(Float(0.001))?;
            }
            write_text(file_path, HEADER)?;
        }
        if let Some(mode) = mode {
            p.popen(&format!("sudo chmod {} {}", mode, file_path))?;
        }
        if let Some(owner) = owner {
            p.popen(&format!("sudo chown -R {}:{} {}", owner, owner, dir))?;
        }
        Ok(())
    }

    /// `fileDB.get(name, default_value)`: the value of the last matching
    /// line, ignoring the file's last line; any error gives the default. A
    /// missing file is created empty.
    pub fn get(&self, name: &str, default_value: &str) -> PyResult<String> {
        let lines = match read_lines(&self.db) {
            Ok(lines) => lines,
            Err(ReadFailure::Open(e)) if e.exc == PyExc::FileNotFoundError => {
                // except FileNotFoundError: open(self.db, 'w').write("")
                write_text(&self.db, "")?;
                return Ok(default_value.to_string());
            }
            Err(_) => return Ok(default_value.to_string()),
        };
        let file_len = lines.len().saturating_sub(1);
        let mut value = None;
        for line in &lines[..file_len] {
            if names(line, name) {
                // A matching line without '=' raises IndexError, which the
                // bare `except:` turns into the default.
                let Some(v) = line.split('=').nth(1) else {
                    return Ok(default_value.to_string());
                };
                value = Some(strip(&v.replace(' ', "")).to_string());
            }
        }
        Ok(value.unwrap_or_else(|| default_value.to_string()))
    }

    /// `fileDB.set(name, value)`: rewrite every matching line (but the last
    /// line) or append `name = value` and a blank line.
    pub fn set(&self, name: &str, value: &str) -> PyResult<()> {
        let mut lines = match read_lines(&self.db) {
            Ok(lines) => lines,
            Err(ReadFailure::Open(e) | ReadFailure::Io(e)) => return Err(e),
            Err(ReadFailure::Decode) => {
                return Err(PyErr::unsupported(
                    "offsets file is not valid UTF-8 (PLAN.md D13)",
                ))
            }
        };
        let file_len = lines.len().saturating_sub(1);
        let mut flag = false;
        for line in lines.iter_mut().take(file_len) {
            if names(line, name) {
                *line = format!("{} = {}\n", name, value);
                flag = true;
            }
        }
        if !flag {
            lines.push(format!("{} = {}\n\n", name, value));
        }
        write_text(&self.db, &lines.concat())
    }
}

#[cfg(test)]
mod tests {
    //! Expected errors come from CPython 3.13 on the same files.
    use super::*;

    #[test]
    fn write_errors_are_os_errors_without_a_file_name() {
        // with open('/dev/full', 'w') as f: f.write(...)
        assert_eq!(
            write_text("/dev/full", HEADER),
            Err(PyErr::new(
                PyExc::OSError,
                "[Errno 28] No space left on device"
            ))
        );
    }

    #[test]
    fn read_errors_are_os_errors_when_saving() {
        // open('/proc/self/mem').readlines() raises [Errno 5]; get() turns
        // any such error into the default, set() raises it.
        let db = FileDb {
            db: "/proc/self/mem".to_string(),
        };
        assert_eq!(db.get("x", "dflt"), Ok("dflt".to_string()));
        assert_eq!(
            db.set("x", "1"),
            Err(PyErr::new(PyExc::OSError, "[Errno 5] Input/output error"))
        );
    }

    #[test]
    fn invalid_utf8_is_unsupported_when_saving() {
        let path = std::env::temp_dir().join(format!("picrawler-fdb-{}", std::process::id()));
        fs::write(&path, b"a = 1\n\xff\n\n").unwrap();
        let db = FileDb {
            db: path.to_str().unwrap().to_string(),
        };
        assert_eq!(db.get("a", "dflt"), Ok("dflt".to_string()));
        assert_eq!(db.set("a", "2").map_err(|e| e.exc), Err(PyExc::Unsupported));
        assert_eq!(fs::read(&path).unwrap(), b"a = 1\n\xff\n\n");
        fs::remove_file(&path).unwrap();
    }
}
