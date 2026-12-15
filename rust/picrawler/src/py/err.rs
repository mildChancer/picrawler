//! Python exceptions, with CPython 3.13's exact messages.

use std::fmt;

/// The Python exception types the ported code can raise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PyExc {
    ValueError,
    TypeError,
    ZeroDivisionError,
    OverflowError,
    IndexError,
    KeyError,
    AttributeError,
    NameError,
    OSError,
    BlockingIOError,
    ChildProcessError,
    BrokenPipeError,
    ConnectionAbortedError,
    ConnectionRefusedError,
    ConnectionResetError,
    FileExistsError,
    FileNotFoundError,
    InterruptedError,
    IsADirectoryError,
    NotADirectoryError,
    PermissionError,
    ProcessLookupError,
    TimeoutError,
    /// Not a Python exception: the input is outside the port's contract
    /// (PLAN.md §7), so the port refuses instead of guessing. Emulated
    /// `except` clauses never catch it.
    Unsupported,
}

impl PyExc {
    /// The Python type name (`type(e).__name__`).
    pub fn name(self) -> &'static str {
        match self {
            PyExc::ValueError => "ValueError",
            PyExc::TypeError => "TypeError",
            PyExc::ZeroDivisionError => "ZeroDivisionError",
            PyExc::OverflowError => "OverflowError",
            PyExc::IndexError => "IndexError",
            PyExc::KeyError => "KeyError",
            PyExc::AttributeError => "AttributeError",
            PyExc::NameError => "NameError",
            PyExc::OSError => "OSError",
            PyExc::BlockingIOError => "BlockingIOError",
            PyExc::ChildProcessError => "ChildProcessError",
            PyExc::BrokenPipeError => "BrokenPipeError",
            PyExc::ConnectionAbortedError => "ConnectionAbortedError",
            PyExc::ConnectionRefusedError => "ConnectionRefusedError",
            PyExc::ConnectionResetError => "ConnectionResetError",
            PyExc::FileExistsError => "FileExistsError",
            PyExc::FileNotFoundError => "FileNotFoundError",
            PyExc::InterruptedError => "InterruptedError",
            PyExc::IsADirectoryError => "IsADirectoryError",
            PyExc::NotADirectoryError => "NotADirectoryError",
            PyExc::PermissionError => "PermissionError",
            PyExc::ProcessLookupError => "ProcessLookupError",
            PyExc::TimeoutError => "TimeoutError",
            PyExc::Unsupported => "Unsupported",
        }
    }

    /// True for `OSError` and its subclasses (what `except OSError` catches).
    pub fn is_os_error(self) -> bool {
        matches!(
            self,
            PyExc::OSError
                | PyExc::BlockingIOError
                | PyExc::ChildProcessError
                | PyExc::BrokenPipeError
                | PyExc::ConnectionAbortedError
                | PyExc::ConnectionRefusedError
                | PyExc::ConnectionResetError
                | PyExc::FileExistsError
                | PyExc::FileNotFoundError
                | PyExc::InterruptedError
                | PyExc::IsADirectoryError
                | PyExc::NotADirectoryError
                | PyExc::PermissionError
                | PyExc::ProcessLookupError
                | PyExc::TimeoutError
        )
    }

    /// True for everything a bare `except:` / `except Exception:` catches.
    pub fn is_python(self) -> bool {
        self != PyExc::Unsupported
    }

    /// The `OSError` subclass CPython picks for an errno value.
    pub fn from_errno(errno: i32) -> PyExc {
        match errno {
            libc::EAGAIN | libc::EALREADY | libc::EINPROGRESS => PyExc::BlockingIOError,
            libc::ECHILD => PyExc::ChildProcessError,
            libc::EPIPE | libc::ESHUTDOWN => PyExc::BrokenPipeError,
            libc::ECONNABORTED => PyExc::ConnectionAbortedError,
            libc::ECONNREFUSED => PyExc::ConnectionRefusedError,
            libc::ECONNRESET => PyExc::ConnectionResetError,
            libc::EEXIST => PyExc::FileExistsError,
            libc::ENOENT => PyExc::FileNotFoundError,
            libc::EINTR => PyExc::InterruptedError,
            libc::EISDIR => PyExc::IsADirectoryError,
            libc::ENOTDIR => PyExc::NotADirectoryError,
            libc::EACCES | libc::EPERM => PyExc::PermissionError,
            libc::ESRCH => PyExc::ProcessLookupError,
            libc::ETIMEDOUT => PyExc::TimeoutError,
            _ => PyExc::OSError,
        }
    }
}

/// A raised Python exception: its type and `str(exception)`.
#[derive(Clone, Debug, PartialEq)]
pub struct PyErr {
    pub exc: PyExc,
    pub msg: String,
}

pub type PyResult<T> = Result<T, PyErr>;

impl PyErr {
    pub fn new(exc: PyExc, msg: impl Into<String>) -> PyErr {
        PyErr {
            exc,
            msg: msg.into(),
        }
    }
    pub fn value(msg: impl Into<String>) -> PyErr {
        PyErr::new(PyExc::ValueError, msg)
    }
    pub fn type_error(msg: impl Into<String>) -> PyErr {
        PyErr::new(PyExc::TypeError, msg)
    }
    pub fn overflow(msg: impl Into<String>) -> PyErr {
        PyErr::new(PyExc::OverflowError, msg)
    }
    pub fn zero_division(msg: impl Into<String>) -> PyErr {
        PyErr::new(PyExc::ZeroDivisionError, msg)
    }
    pub fn index(msg: impl Into<String>) -> PyErr {
        PyErr::new(PyExc::IndexError, msg)
    }
    pub fn unsupported(msg: impl Into<String>) -> PyErr {
        PyErr::new(PyExc::Unsupported, msg)
    }
    /// `list index out of range` (reading).
    pub fn list_index() -> PyErr {
        PyErr::index("list index out of range")
    }
    /// `list assignment index out of range` (writing).
    pub fn list_assignment_index() -> PyErr {
        PyErr::index("list assignment index out of range")
    }

    /// `OSError(errno, strerror[, filename])` as CPython builds it from a failed
    /// system call: the subclass chosen by errno and the message
    /// `[Errno N] <strerror>[: <repr(filename)>]`.
    pub fn os_error(errno: i32, filename: Option<&str>) -> PyErr {
        let mut msg = format!("[Errno {}] {}", errno, strerror(errno));
        if let Some(f) = filename {
            match crate::py::text::repr_str(f) {
                Ok(r) => {
                    msg.push_str(": ");
                    msg.push_str(&r);
                }
                Err(e) => return e,
            }
        }
        PyErr::new(PyExc::from_errno(errno), msg)
    }

    /// `PyErr_SetFromErrno(exc)` for a non-OSError type: `str()` is the args
    /// tuple, `(N, '<strerror>')`.
    pub fn from_errno_tuple(exc: PyExc, errno: i32) -> PyErr {
        let text = strerror(errno);
        match crate::py::text::repr_str(&text) {
            Ok(r) => PyErr::new(exc, format!("({}, {})", errno, r)),
            Err(e) => e,
        }
    }
}

impl fmt::Display for PyErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.exc.name(), self.msg)
    }
}

impl std::error::Error for PyErr {}

/// The C library's `strerror(errno)`, which is what CPython shows.
pub fn strerror(errno: i32) -> String {
    // SAFETY: strerror returns a pointer to a NUL-terminated string owned by
    // libc; it is copied out immediately.
    unsafe {
        let p = libc::strerror(errno);
        if p.is_null() {
            return format!("Unknown error {}", errno);
        }
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}
