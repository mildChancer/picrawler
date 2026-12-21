"""Tests for picrawler/offsets_file.py, the safe servo offsets file.

`SafeFileDB` must read and write exactly what robot_hat's `fileDB` does,
save so that a failed write leaves the old file, and change the owner of
the offsets file (and folders it created) only. The module is loaded by
path, so these run without robot_hat's hardware checks. Ownership tests
need root (they are skipped otherwise)."""

import errno
import importlib.util
import os
import stat
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
IS_ROOT = os.geteuid() == 0
needs_root = pytest.mark.skipif(not IS_ROOT, reason='changing owners needs root')


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


of = load(ROOT / 'picrawler' / 'offsets_file.py', 'offsets_file_under_test')


def robot_hat_filedb():
    """robot_hat's own filedb.py (it imports only os and time)."""
    spec = importlib.util.find_spec('robot_hat')
    if spec is None or not spec.submodule_search_locations:
        pytest.skip('robot_hat is not installed')
    path = Path(list(spec.submodule_search_locations)[0]) / 'filedb.py'
    return load(path, 'robot_hat_filedb_original')


def leftovers(folder, base):
    return sorted(n for n in os.listdir(folder) if n.startswith('.%s.' % base))


# ── same behaviour as robot_hat's fileDB ─────────────────────────────────

CONTENTS = [
    '', 'a = 1', 'a = 1\n', 'a = 1\r\nb = 2\r\n\r\n', 'a = 1\rb = 2\r\r', 'k=v = 1\n\n',
    '#a = 1\n# b = 2\n b = 3\n\n', 'a\nb = 2\n\n', '\na = 1\n\n', '  a   =   1 2 3  \n\n',
    'a = 1\na = 2\n\n', 'a = 1\x0bb = 2\x0cc = 3\n\n', 'к = з\n　a　= 1\n\n',
    of.HEADER, of.HEADER + 'picrawler_servo_offset_list = [1, 2]\n\n',
]
NAMES = ['a', 'b', 'c', 'k', 'k=v', ' a ', '#a', 'к', '', 'picrawler_servo_offset_list']
SETS = [('a', '9'), ('b', 'B'), ('k=v', '5'), ('#c', '1'), ('new', '[0.0, -1.5]'), ('a', 'x y')]


@pytest.mark.parametrize('text', CONTENTS)
def test_same_results_as_robot_hat(tmp_path, text):
    orig = robot_hat_filedb()
    paths = []
    for side in ('orig', 'safe'):
        d = tmp_path / side
        d.mkdir()
        p = d / 'x.config'
        p.write_bytes(text.encode('utf-8'))
        paths.append(str(p))
    dbs = [orig.fileDB(paths[0]), of.SafeFileDB(paths[1])]
    for name in NAMES:
        assert dbs[0].get(name, 'dflt') == dbs[1].get(name, 'dflt'), name
    for name, value in SETS:
        for db in dbs:
            db.set(name, value)
        data = [Path(p).read_bytes() for p in paths]
        assert data[0] == data[1], (name, value)
        assert dbs[0].get(name) == dbs[1].get(name)
    assert leftovers(tmp_path / 'safe', 'x.config') == []


def test_new_file_and_folders_same_as_robot_hat(tmp_path):
    orig = robot_hat_filedb()
    for side, cls in (('orig', orig.fileDB), ('safe', of.SafeFileDB)):
        db = cls(str(tmp_path / side / 'a' / 'b' / 'x.config'))
        assert db.get('a', 'd') == 'd'
        db.set('a', '1')
    for rel in ('a', 'a/b', 'a/b/x.config'):
        o, s = tmp_path / 'orig' / rel, tmp_path / 'safe' / rel
        assert stat.S_IMODE(o.stat().st_mode) == stat.S_IMODE(s.stat().st_mode), rel
        if o.is_file():
            assert o.read_bytes() == s.read_bytes()


def test_missing_and_conflicting_paths_same_as_robot_hat(tmp_path, capsys):
    orig = robot_hat_filedb()
    for side, cls in (('orig', orig.fileDB), ('safe', of.SafeFileDB)):
        base = tmp_path / side
        base.mkdir()
        (base / 'isdir').mkdir()
        (base / 'f').write_text('')
        cls(str(base / 'isdir'))
        cls(str(base / 'f' / 'x.config'))
        db = cls(str(base / 'gone.config'))
        os.remove(base / 'gone.config')
        assert db.get('a', 'd') == 'd'           # recreated empty
        assert (base / 'gone.config').read_text() == ''
        os.remove(base / 'gone.config')
        with pytest.raises(FileNotFoundError):
            db.set('a', '1')
    out = capsys.readouterr().out.splitlines()
    assert out[:2] == out[2:] and len(out) == 4
    for side, cls in (('orig', orig.fileDB), ('safe', of.SafeFileDB)):
        with pytest.raises(FileExistsError):      # makedirs('new/..') fails
            cls(str(tmp_path / side / 'new' / '..' / 'y.config'))
        assert (tmp_path / side / 'new').is_dir()
    with pytest.raises(ValueError):
        of.SafeFileDB(None)


# ── safe saving ──────────────────────────────────────────────────────────

def test_failed_write_keeps_the_old_file(tmp_path, monkeypatch):
    p = tmp_path / 'x.config'
    p.write_text(of.HEADER + 'a = 1\n\n')
    db = of.SafeFileDB(str(p))

    def full_card(fd):
        raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))
    monkeypatch.setattr(of.os, 'fsync', full_card)
    with pytest.raises(OSError) as e:
        db.set('a', '2')
    assert e.value.errno == errno.ENOSPC
    assert p.read_text() == of.HEADER + 'a = 1\n\n'
    assert leftovers(tmp_path, 'x.config') == []


def test_original_empties_the_file_on_a_failed_write(tmp_path, monkeypatch):
    """The problem being fixed: robot_hat's fileDB loses the offsets when
    the write fails (here: the card is full)."""
    orig = robot_hat_filedb()
    p = tmp_path / 'x.config'
    p.write_text(of.HEADER + 'a = 1\n\n')
    db = orig.fileDB(str(p))
    real_open = open

    class FullFile:
        def __init__(self, f):
            self.f = f

        def writelines(self, lines):
            raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))

        def close(self):
            self.f.close()

    def opener(path, mode='r', *a, **k):
        f = real_open(path, mode, *a, **k)
        return FullFile(f) if 'w' in mode else f
    monkeypatch.setattr(orig, 'open', opener, raising=False)
    with pytest.raises(OSError):
        db.set('a', '2')
    assert p.read_text() == ''


def test_save_survives_being_killed_mid_write(tmp_path):
    """A process killed while writing (as in a power cut) leaves the old
    file whole."""
    p = tmp_path / 'x.config'
    p.write_text(of.HEADER + 'a = 1\n\n')
    script = (
        'import importlib.util, os, signal, sys\n'
        'spec = importlib.util.spec_from_file_location("m", sys.argv[1])\n'
        'm = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)\n'
        'def die(fd): os.kill(os.getpid(), signal.SIGKILL)\n'
        'm.os.fsync = die\n'
        'm.SafeFileDB(sys.argv[2]).set("a", "2")\n')
    r = subprocess.run(['python3', '-c', script, str(ROOT / 'picrawler' / 'offsets_file.py'),
                        str(p)])
    assert r.returncode == -9
    assert p.read_text() == of.HEADER + 'a = 1\n\n'


def test_mode_owner_and_symlink_are_kept(tmp_path):
    real = tmp_path / 'real.config'
    real.write_text(of.HEADER + 'a = 1\n\n')
    os.chmod(real, 0o640)
    link = tmp_path / 'link.config'
    link.symlink_to(real)
    if IS_ROOT:
        os.chown(real, 65534, 65534)
    of.SafeFileDB(str(link)).set('a', '2')
    assert link.is_symlink() and os.readlink(link) == str(real)
    assert real.read_text() == of.HEADER + 'a = 2\n\n'
    st = real.stat()
    assert stat.S_IMODE(st.st_mode) == 0o640
    if IS_ROOT:
        assert (st.st_uid, st.st_gid) == (65534, 65534)
    assert leftovers(tmp_path, 'real.config') == []


def test_not_a_regular_file_is_written_in_place(tmp_path):
    link = tmp_path / 'null.config'
    link.symlink_to('/dev/null')
    of.replace_text(str(link), 'a = 1\n')
    assert stat.S_ISCHR(os.stat('/dev/null').st_mode)
    assert leftovers(tmp_path, 'null.config') == [] and leftovers('/dev', 'null') == []


def test_unwritable_folder_falls_back_to_writing_in_place(tmp_path, monkeypatch):
    p = tmp_path / 'x.config'
    p.write_text('a = 1\n\n')

    def denied(**k):
        raise PermissionError(errno.EACCES, os.strerror(errno.EACCES))
    monkeypatch.setattr(of.tempfile, 'mkstemp', denied)
    of.SafeFileDB(str(p)).set('a', '2')
    assert p.read_text() == 'a = 2\n\n'


# ── ownership fix-up ─────────────────────────────────────────────────────

def no_shell(monkeypatch):
    def refuse(*a, **k):
        raise AssertionError('no shell command may run')
    monkeypatch.setattr(os, 'popen', refuse)
    monkeypatch.setattr(os, 'system', refuse)
    monkeypatch.setattr(subprocess, 'Popen', refuse)


@needs_root
def test_owner_of_new_file_and_new_folders_only(tmp_path, monkeypatch):
    no_shell(monkeypatch)
    config = tmp_path / 'my config'                # stands for ~/.config
    config.mkdir()
    (config / 'other').mkdir()
    (config / 'other' / 'f').write_text('')
    (tmp_path / 'my').mkdir()                      # what an unquoted path hit
    db = of.SafeFileDB(str(config / 'pi crawler' / 'x y.config'), mode='774', owner='nobody')
    f = config / 'pi crawler' / 'x y.config'
    assert f.read_text() == of.HEADER
    assert stat.S_IMODE(f.stat().st_mode) == 0o774
    assert (f.stat().st_uid, f.stat().st_gid) == (65534, 65534)
    assert (config / 'pi crawler').stat().st_uid == 65534
    for untouched in (config, config / 'other', config / 'other' / 'f', tmp_path / 'my'):
        assert untouched.stat().st_uid == 0, untouched
    db.set('a', '1')
    assert (f.stat().st_uid, stat.S_IMODE(f.stat().st_mode)) == (65534, 0o774)


@needs_root
def test_existing_file_is_fixed_on_every_start_but_not_its_folder(tmp_path, monkeypatch):
    no_shell(monkeypatch)
    f = tmp_path / 'x.config'
    f.write_text(of.HEADER)
    os.chmod(f, 0o600)
    of.SafeFileDB(str(f), mode='774', owner='nobody')
    assert (f.stat().st_uid, stat.S_IMODE(f.stat().st_mode)) == (65534, 0o774)
    assert tmp_path.stat().st_uid == 0


@needs_root
def test_symlinked_file_is_not_followed(tmp_path, monkeypatch):
    no_shell(monkeypatch)
    target = tmp_path / 'secret'
    target.write_text('x')
    os.chmod(target, 0o600)
    link = tmp_path / 'x.config'
    link.symlink_to(target)
    of.SafeFileDB(str(link), mode='774', owner='nobody')
    st = target.stat()
    assert (st.st_uid, stat.S_IMODE(st.st_mode)) == (0, 0o600)


@needs_root
def test_anything_but_a_regular_file_is_left_alone(tmp_path, monkeypatch):
    no_shell(monkeypatch)
    sub = tmp_path / 'sub'
    sub.mkdir()
    os.chmod(sub, 0o700)
    of.fix_owner(str(sub), '774', 'nobody', [])
    assert (sub.stat().st_uid, stat.S_IMODE(sub.stat().st_mode)) == (0, 0o700)


@needs_root
def test_unknown_user_or_odd_mode_changes_nothing_else(tmp_path, monkeypatch):
    no_shell(monkeypatch)
    f = tmp_path / 'x.config'
    of.SafeFileDB(str(f), mode='774', owner='no-such-user-here')
    assert (f.stat().st_uid, stat.S_IMODE(f.stat().st_mode)) == (0, 0o774)
    os.chmod(f, 0o644)
    for mode in ('77a', '', '17777', 774, '7;rm'):
        of.SafeFileDB(str(f), mode=mode, owner='')
        assert stat.S_IMODE(f.stat().st_mode) == 0o644, mode


def test_mode_parsing():
    assert of._octal_mode('774') == 0o774
    assert of._octal_mode('0') == 0
    assert of._octal_mode('1777') == 0o1777
    for bad in ('', '8', '77777', ' 774', '+774', '0o774', '7_7', 774, None):
        assert of._octal_mode(bad) is None, bad


# ── moving an older calibration out of root's home ───────────────────────

KEY = 'picrawler_servo_offset_list'
LINE = KEY + ' = [%d]\n\n'


def migration(tmp_path, old=None, new=None):
    """Old and new file; `old` was saved later than `new`."""
    a, b = tmp_path / 'root.config', tmp_path / 'user' / '.config' / 'x.config'
    if new is not None:
        b.parent.mkdir(parents=True)
        b.write_bytes(new)
        os.utime(b, (1000, 1000))
    if old is not None:
        a.write_bytes(old)
        os.utime(a, (2000, 2000))
    return a, b


@pytest.mark.parametrize('new', [None, b'', of.HEADER.encode(), (LINE % 1).encode(), b'\xff\n\n'])
def test_migration_copies_a_more_recent_calibration(tmp_path, new):
    a, b = migration(tmp_path, (of.HEADER + LINE % 2).encode(), new)
    of.migrate_offsets(str(a), str(b), KEY, None)
    assert b.read_text() == of.HEADER + LINE % 2
    assert stat.S_IMODE(b.stat().st_mode) == 0o774
    assert leftovers(b.parent, b.name) == []
    b.write_text(LINE % 3)              # calibrated again: stays
    of.migrate_offsets(str(a), str(b), KEY, None)
    assert b.read_text() == LINE % 3


@pytest.mark.parametrize('old', [None, b'', b'other = 1\n\n', b'\xff\n\n'])
def test_migration_needs_a_calibration_to_copy(tmp_path, old):
    a, b = migration(tmp_path, old)
    of.migrate_offsets(str(a), str(b), KEY, None)
    assert not b.exists() and not b.parent.exists()


def test_interrupted_migration_is_done_again(tmp_path, monkeypatch):
    a, b = migration(tmp_path, (LINE % 2).encode())

    def full_card(fd):
        raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))
    with monkeypatch.context() as m:
        m.setattr(of.os, 'fsync', full_card)
        with pytest.raises(OSError):
            of.migrate_offsets(str(a), str(b), KEY, None)
    of.migrate_offsets(str(a), str(b), KEY, None)
    assert b.read_text() == LINE % 2


@needs_root
def test_migration_gives_file_and_new_folders_to_the_user(tmp_path):
    a, b = migration(tmp_path, (LINE % 2).encode())
    of.migrate_offsets(str(a), str(b), KEY, 'nobody')
    assert b.stat().st_uid == b.parent.stat().st_uid == 65534
    assert tmp_path.stat().st_uid == 0
