//! Section 5: `robot_hat.fileDB`, the `name = value` file that stores the
//! servo offsets. Works on the real file system, like Python, with the same
//! line handling (universal newlines, the skipped last line, PLAN.md
//! Q15–Q16) and the same `OSError` messages.
//!
//! With `safe` set (the default through [`crate::crawler::Fixes`]) it
//! follows picrawler's `offsets_file.SafeFileDB` instead: saving writes a
//! temporary file and renames it over the old one (Q27), and the ownership
//! fix-up changes the offsets file and the folders just created, with no
//! shell (Q24). Reading is the same either way.

use crate::platform::{print, Platform};
use crate::py::text::{readlines_universal, strip};
use crate::py::{Float, PyErr, PyExc, PyResult};
use std::ffi::CString;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;

/// The header `fileDB` writes into a new file.
pub const HEADER: &str = "# robot-hat config and calibration value of robots\n\n";

/// `robot_hat.fileDB`, or picrawler's `SafeFileDB` when `safe`.
#[derive(Clone, Debug)]
pub struct FileDb {
    pub db: String,
    /// Save through a temporary file and fix up ownership without a shell
    /// (PLAN.md Q24, Q27).
    pub safe: bool,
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
/// mode `0o777`, only the leaf gets `mode`. Returns the folders it created,
/// outermost first.
fn makedirs(name: &str, mode: u32) -> PyResult<Vec<String>> {
    let mut created = Vec::new();
    let (mut head, mut tail) = posix_split(name);
    if tail.is_empty() {
        (head, tail) = posix_split(head);
    }
    if !head.is_empty() && !tail.is_empty() && !exists(head) {
        match makedirs(head, 0o777) {
            Ok(c) => created.extend(c),
            Err(e) if e.exc == PyExc::FileExistsError => {}
            Err(e) => return Err(e),
        }
        if tail == "." {
            return Ok(created);
        }
    }
    mkdir(name, mode)?;
    created.push(name.to_string());
    Ok(created)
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
    let mut f = fs::File::create(path).map_err(|e| os_err(&e, path))?;
    f.write_all(text.as_bytes()).map_err(|e| io_err(&e))?;
    close_checked(f)
}

/// Close `f`, reporting a failed `close()` as Python does.
fn close_checked(f: fs::File) -> PyResult<()> {
    let fd = f.into_raw_fd();
    // SAFETY: `fd` came from into_raw_fd() and is closed exactly once.
    if unsafe { libc::close(fd) } != 0 {
        return Err(io_err(&std::io::Error::last_os_error()));
    }
    Ok(())
}

/// `repr()` of a path for an error message (lossy if it is not UTF-8).
fn path_repr(p: &Path) -> PyResult<String> {
    crate::py::text::repr_str(&p.to_string_lossy())
}

/// `os.fsync` on a folder, so a rename in it reaches the disk; errors are
/// ignored.
fn fsync_dir(folder: &Path) {
    if let Ok(d) = fs::File::open(folder) {
        let _ = d.sync_all();
    }
}

/// `offsets_file.replace_text`: save `text` so that a crash, power cut or
/// full card leaves either the old or the new content. The temporary file
/// is made next to the real file (symbolic links resolved), takes its mode
/// and owner, is flushed to disk and renamed over it. A path that is not a
/// regular file, or a folder that refuses a new file (`EACCES`/`EPERM`), is
/// written in place as before.
fn replace_text(path: &str, text: &str) -> PyResult<()> {
    let target = match fs::canonicalize(path) {
        Ok(t) => t,
        Err(_) => return write_text(path, text),
    };
    let st = match fs::metadata(&target) {
        Ok(m) if m.is_file() => m,
        _ => return write_text(path, text),
    };
    let (Some(folder), Some(base)) = (target.parent(), target.file_name()) else {
        return write_text(path, text);
    };
    let mut template = folder.as_os_str().as_bytes().to_vec();
    template.push(b'/');
    template.push(b'.');
    template.extend_from_slice(base.as_bytes());
    template.extend_from_slice(b".XXXXXX");
    let template =
        CString::new(template).map_err(|_| PyErr::unsupported("NUL byte in the offsets path"))?;
    let raw = template.into_raw();
    // SAFETY: `raw` is a writable NUL-terminated buffer ending in XXXXXX,
    // which mkostemp fills in; it is turned back into a CString below.
    let fd = unsafe { libc::mkostemp(raw, libc::O_CLOEXEC) };
    let err = std::io::Error::last_os_error();
    // SAFETY: `raw` came from CString::into_raw and is reclaimed once.
    let tmp_c = unsafe { CString::from_raw(raw) };
    let tmp = Path::new(std::ffi::OsStr::from_bytes(tmp_c.as_bytes())).to_path_buf();
    if fd < 0 {
        return match err.raw_os_error() {
            Some(libc::EACCES) | Some(libc::EPERM) => write_text(path, text),
            Some(errno) => {
                let mut e = PyErr::os_error(errno, None);
                e.msg = format!("{}: {}", e.msg, path_repr(&tmp)?);
                Err(e)
            }
            None => Err(io_err(&err)),
        };
    }
    // SAFETY: `fd` is the new file descriptor mkostemp returned, owned here.
    let mut f = unsafe { fs::File::from_raw_fd(fd) };
    let _ = f.set_permissions(fs::Permissions::from_mode(st.mode() & 0o7777));
    let _ = std::os::unix::fs::fchown(&f, Some(st.uid()), Some(st.gid()));
    let result = (|| -> PyResult<()> {
        f.write_all(text.as_bytes()).map_err(|e| io_err(&e))?;
        f.sync_all().map_err(|e| io_err(&e))?;
        close_checked(f)?;
        fs::rename(&tmp, &target).map_err(|e| match e.raw_os_error() {
            // os.replace: "[Errno N] <strerror>: '<tmp>' -> '<target>'"
            Some(errno) => {
                let mut pe = PyErr::os_error(errno, None);
                match (path_repr(&tmp), path_repr(&target)) {
                    (Ok(a), Ok(b)) => pe.msg = format!("{}: {} -> {}", pe.msg, a, b),
                    (Err(u), _) | (_, Err(u)) => return u,
                }
                pe
            }
            None => io_err(&e),
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        return result;
    }
    fsync_dir(folder);
    Ok(())
}

/// `offsets_file._octal_mode`: 1–4 octal digits, else `None`.
fn octal_mode(mode: &str) -> Option<u32> {
    if (1..=4).contains(&mode.len()) && mode.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        u32::from_str_radix(mode, 8).ok()
    } else {
        None
    }
}

/// Run a `get*_r` lookup with a buffer that doubles while it answers
/// `ERANGE`; `None` when not found or on any other error.
fn with_buffer<T>(mut call: impl FnMut(&mut [libc::c_char]) -> (i32, Option<T>)) -> Option<T> {
    let mut size = 1024usize;
    loop {
        let mut buf = vec![0 as libc::c_char; size];
        match call(&mut buf) {
            (libc::ERANGE, None) if size < (1 << 26) => size *= 2,
            (_, found) => return found,
        }
    }
}

/// `pwd.getpwnam(user).pw_dir`; `None` for an unknown user (`KeyError`).
pub(crate) fn home_of(user: &str) -> PyResult<Option<String>> {
    let Ok(name) = CString::new(user) else {
        return Err(PyErr::unsupported("NUL byte in a user name"));
    };
    let dir = with_buffer(|buf| {
        // SAFETY: getpwnam_r writes into `pwd` and `buf`, both owned here,
        // and sets `result` to null or to `&pwd`; the string `pw_dir` points
        // to in `buf` is copied before `buf` goes away.
        unsafe {
            let mut pwd: libc::passwd = std::mem::zeroed();
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let rc = libc::getpwnam_r(
                name.as_ptr(),
                &mut pwd,
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            );
            let found = (!result.is_null() && !pwd.pw_dir.is_null())
                .then(|| std::ffi::CStr::from_ptr(pwd.pw_dir).to_owned());
            (rc, found)
        }
    });
    dir.map(|d| {
        d.into_string()
            .map_err(|_| PyErr::unsupported("home directory is not valid UTF-8"))
    })
    .transpose()
}

/// `offsets_file._owner_ids`: the user's uid, and the gid of the group of
/// the same name, else the user's own group. `None` for an empty or unknown
/// name.
fn owner_ids(owner: &str) -> Option<(u32, u32)> {
    if owner.is_empty() {
        return None;
    }
    let name = CString::new(owner).ok()?;
    let (uid, user_gid) = with_buffer(|buf| {
        // SAFETY: getpwnam_r writes into `pwd` and `buf`, both owned here,
        // and sets `result` to null or to `&pwd`.
        unsafe {
            let mut pwd: libc::passwd = std::mem::zeroed();
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let rc = libc::getpwnam_r(
                name.as_ptr(),
                &mut pwd,
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            );
            let found = (!result.is_null()).then_some((pwd.pw_uid, pwd.pw_gid));
            (rc, found)
        }
    })?;
    let gid = with_buffer(|buf| {
        // SAFETY: as above, for getgrnam_r.
        unsafe {
            let mut grp: libc::group = std::mem::zeroed();
            let mut result: *mut libc::group = std::ptr::null_mut();
            let rc = libc::getgrnam_r(
                name.as_ptr(),
                &mut grp,
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            );
            let found = (!result.is_null()).then_some(grp.gr_gid);
            (rc, found)
        }
    })
    .unwrap_or(user_gid);
    Some((uid, gid))
}

/// `offsets_file.fix_owner` on the real system: give the offsets file
/// `mode` and `owner` (as `owner:owner`), and the folders in
/// `created_dirs` the same owner. The file is opened without following a
/// symbolic link and changed only if it is a regular file; errors are
/// ignored, as the original's `os.popen` ignored them.
pub fn fix_owner_os(path: &str, mode: Option<&str>, owner: Option<&str>, created_dirs: &[String]) {
    let ids = owner.and_then(owner_ids);
    let bits = mode.and_then(octal_mode);
    if let Ok(c) = CString::new(path) {
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: `c` is a valid NUL-terminated path.
        let fd = unsafe { libc::open(c.as_ptr(), flags) };
        if fd >= 0 {
            // SAFETY: `fd` was just opened and is owned (and closed) by `f`.
            let f = unsafe { fs::File::from_raw_fd(fd) };
            if f.metadata().map(|m| m.is_file()).unwrap_or(false) {
                if let Some(b) = bits {
                    let _ = f.set_permissions(fs::Permissions::from_mode(b));
                }
                if let Some((uid, gid)) = ids {
                    let _ = std::os::unix::fs::fchown(&f, Some(uid), Some(gid));
                }
            }
        }
    }
    if let Some((uid, gid)) = ids {
        for d in created_dirs {
            let _ = std::os::unix::fs::lchown(d, Some(uid), Some(gid));
        }
    }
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

/// `os.path.abspath(p)`.
fn abspath(p: &str) -> PyResult<String> {
    let full = if p.starts_with('/') {
        p.to_string()
    } else {
        let cwd = std::env::current_dir().map_err(|e| io_err(&e))?;
        let cwd = cwd
            .to_str()
            .ok_or_else(|| PyErr::unsupported("current directory is not valid UTF-8"))?;
        format!("{}/{}", cwd, p)
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    // POSIX: exactly two leading slashes are kept
    let root = if full.starts_with("//") && !full.starts_with("///") {
        "//"
    } else {
        "/"
    };
    Ok(format!("{}{}", root, parts.join("/")))
}

/// `offsets_file._has_offsets`: the text of `path` if it has a `key` line;
/// `None` if not, or if the file cannot be read or is not UTF-8.
fn text_with_key(path: &str, key: &str) -> Option<String> {
    let lines = read_lines(path).ok()?;
    lines
        .iter()
        .any(|line| strip(line.split('=').next().unwrap_or("")) == key)
        .then(|| lines.concat())
}

/// `os.path.getmtime(path)`, a float as in Python.
fn getmtime(path: &str) -> PyResult<f64> {
    let m = fs::metadata(path).map_err(|e| os_err(&e, path))?;
    Ok(m.mtime() as f64 + 1e-9 * m.mtime_nsec() as f64)
}

/// `offsets_file.migrate_offsets`: copy the offsets file `old` to `new`,
/// unless `old` holds no `key` or `new` holds a more recent one. Until the
/// copy is complete `new` keeps its old content, so an interrupted copy is
/// done again on the next start. The file and the folders created for it are
/// given to `owner`.
pub fn migrate_offsets(
    p: &mut dyn Platform,
    old: &str,
    new: &str,
    key: &str,
    owner: Option<&str>,
) -> PyResult<()> {
    if abspath(old)? == abspath(new)? {
        return Ok(());
    }
    let Some(text) = text_with_key(old, key) else {
        return Ok(());
    };
    if text_with_key(new, key).is_some() && getmtime(new)? >= getmtime(old)? {
        return Ok(());
    }
    let folder = posix_split(new).0;
    let created = if isdir(folder) {
        Vec::new()
    } else {
        makedirs(folder, 0o754)?
    };
    // open(new, 'a').close(): replace_text needs an existing file
    let copied = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(new)
        .map_err(|e| os_err(&e, new))
        .and_then(close_checked)
        .and_then(|()| replace_text(new, &text));
    p.fix_owner(new, Some("774"), owner, &created)?;
    copied?;
    print(
        p,
        &format!("Calibration data copied from {} to {}", old, new),
    );
    Ok(())
}

impl FileDb {
    /// `fileDB(db, mode, owner)`: make sure the file exists (creating its
    /// directory and header), then `sudo chmod`/`sudo chown` it (PLAN.md
    /// Q24); with `safe`, `SafeFileDB(db, mode, owner)`, which fixes up the
    /// file through [`Platform::fix_owner`] instead.
    pub fn new(
        p: &mut dyn Platform,
        db: &str,
        mode: Option<&str>,
        owner: Option<&str>,
        safe: bool,
    ) -> PyResult<FileDb> {
        if db.contains('\0') {
            return Err(PyErr::unsupported("NUL byte in the offsets path"));
        }
        let fdb = FileDb {
            db: db.to_string(),
            safe,
        };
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
        let mut created = Vec::new();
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
                created = makedirs(dir, 0o754)?;
                p.sleep(Float(0.001))?;
            }
            write_text(file_path, HEADER)?;
        }
        if self.safe {
            if mode.is_some() || owner.is_some() {
                p.fix_owner(file_path, mode, owner, &created)?;
            }
            return Ok(());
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
    /// line) or append `name = value` and a blank line. With `safe` the file
    /// is replaced through a temporary file (PLAN.md Q27).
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
        if self.safe {
            replace_text(&self.db, &lines.concat())
        } else {
            write_text(&self.db, &lines.concat())
        }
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
            safe: false,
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
            safe: false,
        };
        assert_eq!(db.get("a", "dflt"), Ok("dflt".to_string()));
        assert_eq!(db.set("a", "2").map_err(|e| e.exc), Err(PyExc::Unsupported));
        assert_eq!(fs::read(&path).unwrap(), b"a = 1\n\xff\n\n");
        fs::remove_file(&path).unwrap();
    }

    // ── the safe offsets file (PLAN.md Q24, Q27) ──────────────────────────

    use std::os::unix::fs::FileTypeExt;
    use std::path::PathBuf;

    /// A fresh empty folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("picrawler-safe-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn s(p: &Path) -> &str {
        p.to_str().unwrap()
    }

    /// Temporary files left next to `base` in `dir`.
    fn leftovers(dir: &Path, base: &str) -> Vec<String> {
        let prefix = format!(".{}.", base);
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(&prefix))
            .collect();
        v.sort();
        v
    }

    fn is_root() -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }

    #[test]
    fn safe_set_writes_the_same_text_as_the_original() {
        let d = scratch("same");
        let texts = [
            "",
            "a = 1",
            "a = 1\r\nb = 2\r\n\r\n",
            "#a = 1\n a = 2\n\n",
            HEADER,
        ];
        for (k, text) in texts.iter().enumerate() {
            let a = d.join(format!("a{}", k));
            let b = d.join(format!("b{}", k));
            fs::write(&a, text).unwrap();
            fs::write(&b, text).unwrap();
            let orig = FileDb {
                db: s(&a).to_string(),
                safe: false,
            };
            let safe = FileDb {
                db: s(&b).to_string(),
                safe: true,
            };
            for (name, value) in [("a", "9"), ("new", "[0.0, -1.5]"), ("a", "x y")] {
                orig.set(name, value).unwrap();
                safe.set(name, value).unwrap();
                assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
            }
            assert_eq!(leftovers(&d, &format!("b{}", k)), Vec::<String>::new());
        }
        fs::remove_dir_all(&d).unwrap();
    }

    /// Run in a child process whose file-size limit makes the save fail
    /// (EFBIG), as a full card would: the old file must stay whole.
    #[test]
    fn failed_save_keeps_the_old_file() {
        const VAR: &str = "PICRAWLER_FAILED_SAVE_CHILD";
        if let Ok(path) = std::env::var(VAR) {
            // SAFETY: plain libc calls on this (child) process.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                let lim = libc::rlimit {
                    rlim_cur: 8,
                    rlim_max: libc::RLIM_INFINITY,
                };
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &lim), 0);
            }
            let db = FileDb {
                db: path,
                safe: true,
            };
            let e = db.set("a", "2").unwrap_err();
            assert_eq!(e, PyErr::new(PyExc::OSError, "[Errno 27] File too large"));
            return;
        }
        let d = scratch("failed");
        let f = d.join("x.config");
        let old = format!("{}a = 1\n\n", HEADER);
        fs::write(&f, &old).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "filedb::tests::failed_save_keeps_the_old_file",
                "--nocapture",
            ])
            .env(VAR, s(&f))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
        assert_eq!(fs::read_to_string(&f).unwrap(), old);
        assert_eq!(leftovers(&d, "x.config"), Vec::<String>::new());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn mode_owner_and_symlink_are_kept() {
        let d = scratch("kept");
        let real = d.join("real.config");
        fs::write(&real, format!("{}a = 1\n\n", HEADER)).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        if is_root() {
            std::os::unix::fs::chown(&real, Some(65534), Some(65534)).unwrap();
        }
        let link = d.join("link.config");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        FileDb {
            db: s(&link).to_string(),
            safe: true,
        }
        .set("a", "2")
        .unwrap();
        assert_eq!(fs::read_link(&link).unwrap(), real);
        assert_eq!(
            fs::read_to_string(&real).unwrap(),
            format!("{}a = 2\n\n", HEADER)
        );
        let m = fs::metadata(&real).unwrap();
        assert_eq!(m.mode() & 0o7777, 0o640);
        if is_root() {
            assert_eq!((m.uid(), m.gid()), (65534, 65534));
        }
        assert_eq!(leftovers(&d, "real.config"), Vec::<String>::new());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_device_is_written_in_place() {
        let d = scratch("device");
        let link = d.join("null.config");
        std::os::unix::fs::symlink("/dev/null", &link).unwrap();
        replace_text(s(&link), "a = 1\n").unwrap();
        assert!(fs::metadata("/dev/null")
            .unwrap()
            .file_type()
            .is_char_device());
        assert_eq!(leftovers(Path::new("/dev"), "null"), Vec::<String>::new());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn octal_modes() {
        assert_eq!(octal_mode("774"), Some(0o774));
        assert_eq!(octal_mode("0"), Some(0));
        assert_eq!(octal_mode("1777"), Some(0o1777));
        for bad in ["", "8", "77777", " 774", "+774", "0o774", "7_7", "7;r"] {
            assert_eq!(octal_mode(bad), None, "{:?}", bad);
        }
    }

    #[test]
    fn abspath_matches_posixpath() {
        // expected: CPython 3.13 posixpath.abspath
        for (p, want) in [
            ("/", "/"),
            ("//", "//"),
            ("///", "/"),
            ("/a//b/./c/", "/a/b/c"),
            ("//a/../b", "//b"),
            ("///a/b/..", "/a"),
            ("/../../a", "/a"),
            ("/a/b/../../../c", "/c"),
            ("/.a/..b/...", "/.a/..b/..."),
        ] {
            assert_eq!(abspath(p).unwrap(), want, "{}", p);
        }
        let cwd = std::env::current_dir().unwrap();
        let cwd = cwd.to_str().unwrap();
        assert_eq!(abspath("a/../b").unwrap(), format!("{}/b", cwd));
        assert_eq!(abspath("").unwrap(), cwd);
    }

    #[test]
    fn home_lookup() {
        assert_eq!(home_of("root").unwrap().as_deref(), Some("/root"));
        assert_eq!(home_of("no-such-user-here").unwrap(), None);
    }

    #[test]
    fn owner_lookup() {
        // nobody (65534) has no group of its own name: its own group is used
        let gid = owner_ids("nobody").map(|(_, g)| g);
        assert_eq!(owner_ids("nobody").map(|(u, _)| u), Some(65534));
        assert_eq!(gid, Some(65534));
        assert_eq!(owner_ids("root"), Some((0, 0)));
        assert_eq!(owner_ids(""), None);
        assert_eq!(owner_ids("no-such-user-here"), None);
        assert_eq!(owner_ids("a\0b"), None);
    }

    #[test]
    fn fix_owner_changes_the_file_and_new_folders_only() {
        if !is_root() {
            return;
        }
        let d = scratch("owner");
        let config = d.join("my config");
        fs::create_dir(&config).unwrap();
        fs::create_dir(config.join("other")).unwrap();
        fs::write(config.join("other").join("f"), "").unwrap();
        fs::create_dir(d.join("my")).unwrap();
        let path = config.join("pi crawler").join("x y.config");
        let mut sim = crate::platform::SimPlatform::new(Default::default());
        let db = FileDb::new(&mut sim, s(&path), Some("774"), Some("nobody"), true).unwrap();
        // the simulator only records the fix-up; do it for real here
        let created = vec![s(&config.join("pi crawler")).to_string()];
        fix_owner_os(s(&path), Some("774"), Some("nobody"), &created);
        let m = fs::metadata(&path).unwrap();
        assert_eq!((m.uid(), m.gid(), m.mode() & 0o7777), (65534, 65534, 0o774));
        assert_eq!(
            fs::metadata(config.join("pi crawler")).unwrap().uid(),
            65534
        );
        for untouched in [
            config.clone(),
            config.join("other"),
            config.join("other").join("f"),
            d.join("my"),
        ] {
            assert_eq!(
                fs::metadata(&untouched).unwrap().uid(),
                0,
                "{:?}",
                untouched
            );
        }
        db.set("a", "1").unwrap();
        let m = fs::metadata(&path).unwrap();
        assert_eq!((m.uid(), m.mode() & 0o7777), (65534, 0o774));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn fix_owner_does_not_follow_a_symlink() {
        if !is_root() {
            return;
        }
        let d = scratch("nofollow");
        let target = d.join("secret");
        fs::write(&target, "x").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        let link = d.join("x.config");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        fix_owner_os(s(&link), Some("774"), Some("nobody"), &[]);
        let m = fs::metadata(&target).unwrap();
        assert_eq!((m.uid(), m.mode() & 0o7777), (0, 0o600));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn fix_owner_leaves_anything_but_a_regular_file() {
        if !is_root() {
            return;
        }
        let d = scratch("notfile");
        let sub = d.join("sub");
        fs::create_dir(&sub).unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
        fix_owner_os(s(&sub), Some("774"), Some("nobody"), &[]);
        let m = fs::metadata(&sub).unwrap();
        assert_eq!((m.uid(), m.mode() & 0o7777), (0, 0o700));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn fix_owner_with_unknown_user_or_odd_mode() {
        if !is_root() {
            return;
        }
        let d = scratch("odd");
        let f = d.join("x.config");
        fs::write(&f, "").unwrap();
        fix_owner_os(s(&f), Some("774"), Some("no-such-user-here"), &[]);
        let m = fs::metadata(&f).unwrap();
        assert_eq!((m.uid(), m.mode() & 0o7777), (0, 0o774));
        fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        for mode in ["77a", "", "17777", "7;rm"] {
            fix_owner_os(s(&f), Some(mode), Some(""), &[]);
            assert_eq!(
                fs::metadata(&f).unwrap().mode() & 0o7777,
                0o644,
                "{:?}",
                mode
            );
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn safe_mode_records_the_fix_up_and_runs_no_command() {
        let d = scratch("events");
        let path = d.join("n1").join("n2").join("x.config");
        let mut sim = crate::platform::SimPlatform::new(Default::default());
        FileDb::new(&mut sim, s(&path), Some("774"), Some("pi"), true).unwrap();
        let events = sim.take_events();
        assert!(!events
            .iter()
            .any(|e| matches!(e, crate::platform::Event::Popen { .. })));
        let fix: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                crate::platform::Event::FixOwner {
                    path,
                    mode,
                    owner,
                    dirs,
                } => Some((path.clone(), mode.clone(), owner.clone(), dirs.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            fix,
            vec![(
                s(&path).to_string(),
                Some("774".to_string()),
                Some("pi".to_string()),
                vec![
                    s(&d.join("n1")).to_string(),
                    s(&d.join("n1").join("n2")).to_string()
                ],
            )]
        );
        fs::remove_dir_all(&d).unwrap();
    }
}
