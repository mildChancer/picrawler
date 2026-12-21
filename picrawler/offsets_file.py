"""Safe handling of the servo offsets file (``~/.config/.picrawler.config``).

``SafeFileDB`` is a drop-in replacement for ``robot_hat.fileDB``: same
constructor, ``get`` and ``set``, same file format, same results. It fixes
two problems of the original:

- **Saving can no longer wipe the calibration.** ``fileDB.set`` empties the
  file and then rewrites it, so a power cut, a crash or a full SD card at
  that moment leaves it empty. ``SafeFileDB.set`` writes a temporary file
  next to it, flushes it to the card and then swaps it in with one rename:
  the file always holds either the old or the new offsets.
- **The ownership fix-up only touches the offsets file.** ``fileDB`` runs
  ``sudo chown -R <user>:<user> <folder>`` through a shell, unquoted, on
  every start: as root it re-owns the whole of ``~/.config``, and a path
  with spaces would spread it to other folders. ``SafeFileDB`` changes the
  owner (and mode) of the file itself, plus the folders it has just
  created, with direct system calls and no shell. It never follows a
  symbolic link when doing so.

``Picrawler`` uses it unless ``Picrawler.SAFE_OFFSET_FILE`` is ``False``.
This module does not import ``robot_hat``.
"""

import errno
import grp
import os
import pwd
import stat
import tempfile
import time

HEADER = "# robot-hat config and calibration value of robots\n\n"


def _octal_mode(mode):
    """``'774'`` -> ``0o774``; anything but 1-4 octal digits -> ``None``."""
    if isinstance(mode, str) and 1 <= len(mode) <= 4 and all(c in '01234567' for c in mode):
        return int(mode, 8)
    return None


def _owner_ids(owner):
    """(uid, gid) for a user name: the group of the same name, else the
    user's own group. ``None`` when there is no such user."""
    if not isinstance(owner, str) or not owner:
        return None
    try:
        pw = pwd.getpwnam(owner)
    except (KeyError, ValueError):
        return None
    try:
        gid = grp.getgrnam(owner).gr_gid
    except (KeyError, ValueError):
        gid = pw.pw_gid
    return pw.pw_uid, gid


def fix_owner(file_path, mode, owner, created_dirs):
    """Give the offsets file ``mode`` and ``owner`` (as ``owner:owner``), and
    the folders in ``created_dirs`` the same owner. The file is opened
    without following a symbolic link and changed only if it is a regular
    file. Errors are ignored, as the original's ``os.popen`` ignored them."""
    ids = _owner_ids(owner)
    bits = _octal_mode(mode) if mode is not None else None
    try:
        fd = os.open(file_path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    except OSError:
        fd = None
    if fd is not None:
        try:
            if stat.S_ISREG(os.fstat(fd).st_mode):
                if bits is not None:
                    try:
                        os.fchmod(fd, bits)
                    except OSError:
                        pass
                if ids is not None:
                    try:
                        os.fchown(fd, *ids)
                    except OSError:
                        pass
        except OSError:
            pass
        finally:
            os.close(fd)
    if ids is not None:
        for d in created_dirs:
            try:
                os.chown(d, *ids, follow_symlinks=False)
            except OSError:
                pass


def _makedirs(name, mode):
    """``os.makedirs(name, mode)`` (same steps and errors); returns the
    folders it created, outermost first."""
    created = []
    head, tail = os.path.split(name)
    if not tail:
        head, tail = os.path.split(head)
    if head and tail and not os.path.exists(head):
        try:
            created += _makedirs(head, 0o777)
        except FileExistsError:
            pass
        if tail == os.curdir:
            return created
    os.mkdir(name, mode)
    created.append(name)
    return created


def _fsync_dir(path):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
    except OSError:
        return
    try:
        os.fsync(fd)
    except OSError:
        pass
    finally:
        os.close(fd)


def _write_in_place(path, text):
    """The original save: ``open(path, 'w')`` and write."""
    with open(path, 'w') as f:
        f.write(text)


def replace_text(path, text):
    """Save ``text`` to ``path`` so that a crash, power cut or full card
    leaves either the old or the new content.

    The temporary file goes in the same folder as the real file (``path``
    with symbolic links resolved), takes its mode and owner, is flushed to
    disk, then renamed over it. If ``path`` is not a regular file (a device,
    say) or its folder cannot take a new file, it is written in place as
    before. A failed write raises ``OSError`` and leaves the file as it was."""
    target = os.path.realpath(path)
    try:
        st = os.stat(target)
    except OSError:
        st = None
    if st is None or not stat.S_ISREG(st.st_mode):
        _write_in_place(path, text)
        return
    folder, base = os.path.split(target)
    try:
        fd, tmp = tempfile.mkstemp(prefix='.%s.' % base, dir=folder)
    except OSError as e:
        if e.errno in (errno.EACCES, errno.EPERM):
            _write_in_place(path, text)
            return
        raise
    try:
        try:
            os.fchmod(fd, stat.S_IMODE(st.st_mode))
        except OSError:
            pass
        try:
            os.fchown(fd, st.st_uid, st.st_gid)
        except OSError:
            pass
        f = os.fdopen(fd, 'w')
        fd = None
        with f:
            f.write(text)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, target)
    except BaseException:
        if fd is not None:
            os.close(fd)
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise
    _fsync_dir(folder)


def _has_offsets(path, key):
    try:
        with open(path) as f:
            return any(line.split('=')[0].strip() == key for line in f)
    except (OSError, ValueError):       # ValueError: not valid text
        return False


def migrate_offsets(old, new, key, owner):
    """Copy the offsets file ``old`` to ``new``, unless ``old`` holds no
    ``key`` or ``new`` holds a more recent one. Nothing is copied halfway:
    until the copy is complete, ``new`` has no ``key`` (or its old content),
    so an interrupted copy is done again on the next start. The file and the
    folders created for it are given to ``owner``."""
    if os.path.abspath(old) == os.path.abspath(new) or not _has_offsets(old, key):
        return
    if _has_offsets(new, key) and os.path.getmtime(new) >= os.path.getmtime(old):
        return
    with open(old) as f:
        text = f.read()
    folder = os.path.dirname(new)
    created = [] if os.path.isdir(folder) else _makedirs(folder, 0o754)
    try:
        open(new, 'a').close()          # replace_text needs an existing file
        replace_text(new, text)
    finally:
        fix_owner(new, '774', owner, created)
    print(f'Calibration data copied from {old} to {new}')


class SafeFileDB(object):
    """``robot_hat.fileDB`` with a safe ``set`` and a narrow ownership fix-up
    (see the module docstring). Reading is unchanged."""

    def __init__(self, db, mode=None, owner=None):
        self.db = db
        if self.db is not None:
            self.file_check_create(db, mode, owner)
        else:
            raise ValueError('db: Missing file path parameter.')

    def file_check_create(self, file_path, mode=None, owner=None):
        """Create the file (and its folder) if missing, then fix its mode
        and owner. Same checks and messages as ``fileDB``."""
        dir = file_path.rsplit('/', 1)[0]
        created = []
        if os.path.exists(file_path):
            if not os.path.isfile(file_path):
                print('Could not create file, there is a folder with the same name')
                return
        else:
            if os.path.exists(dir):
                if not os.path.isdir(dir):
                    print('Could not create directory, there is a file with the same name')
                    return
            else:
                created = _makedirs(dir, 0o754)
                time.sleep(0.001)
            with open(file_path, 'w') as f:
                f.write(HEADER)
        if mode is not None or owner is not None:
            fix_owner(file_path, mode, owner, created)

    def get(self, name, default_value=None):
        """The value of the last ``name = value`` line (the file's last line
        is never read, as in ``fileDB``), else ``default_value``."""
        try:
            conf = open(self.db, 'r')
            lines = conf.readlines()
            conf.close()
            file_len = len(lines) - 1
            flag = False
            for i in range(file_len):
                if lines[i][0] != '#':
                    if lines[i].split('=')[0].strip() == name:
                        value = lines[i].split('=')[1].replace(' ', '').strip()
                        flag = True
            if flag:
                return value
            else:
                return default_value
        except FileNotFoundError:
            conf = open(self.db, 'w')
            conf.write("")
            conf.close()
            return default_value
        except:  # noqa: E722 (as in fileDB: any error gives the default)
            return default_value

    def set(self, name, value):
        """Set ``name = value`` (every matching line but the last line of the
        file, else a new line at the end), then save safely."""
        conf = open(self.db, 'r')
        lines = conf.readlines()
        conf.close()
        file_len = len(lines) - 1
        flag = False
        for i in range(file_len):
            if lines[i][0] != '#':
                if lines[i].split('=')[0].strip() == name:
                    lines[i] = '%s = %s\n' % (name, value)
                    flag = True
        if not flag:
            lines.append('%s = %s\n\n' % (name, value))
        replace_text(self.db, ''.join(lines))
