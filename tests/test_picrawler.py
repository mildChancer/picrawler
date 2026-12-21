"""Tests for picrawler/picrawler.py: the gait, calibration and lookup fixes.

`robot_hat` is replaced by a stand-in that records the servo moves, so these
run anywhere. rust/parity/reference/picrawler.py is the library from before
the fixes: everything the fixes are not about must still move the same."""

import importlib
import importlib.util
import os
import subprocess
import sys
import types
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
REFERENCE = ROOT / "rust" / "parity" / "reference" / "picrawler.py"
fileDB = object()  # Robot.__init__'s global that Picrawler swaps


class Robot:
    def __init__(self, pin_list, db=None, name=None, init_angles=None):
        self.db_class, self.db_path = fileDB, db
        self.offset = [0.0] * 12
        self.servo_positions = [0] * 12
        self.moves = []
        self.saved = []

    def servo_move(self, targets, speed=50):
        self.moves.append((list(targets), speed))
        self.servo_positions = list(targets)

    def set_offset(self, offset):
        self.saved.append(list(offset))
        self.offset = list(offset)


@pytest.fixture
def libs(monkeypatch, tmp_path):
    """(current library, reference library), with a home of their own."""
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.delenv("SUDO_USER", raising=False)
    hat = types.ModuleType("robot_hat")
    hat.Robot = Robot
    hat.utils = types.SimpleNamespace(reset_mcu=lambda: None)
    monkeypatch.setitem(sys.modules, "robot_hat", hat)
    monkeypatch.syspath_prepend(str(ROOT))
    ours = ("picrawler", "picrawler.picrawler", "picrawler.offsets_file",
            "picrawler.version", "picrawler.reference")
    saved = {n: sys.modules.pop(n) for n in ours if n in sys.modules}
    try:
        new = importlib.import_module("picrawler.picrawler")
        spec = importlib.util.spec_from_file_location("picrawler.reference", REFERENCE)
        old = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(old)
        for mod in (new, old):
            monkeypatch.setattr(mod.time, "sleep", lambda s: None)
        yield new, old
    finally:
        for n in ours:
            sys.modules.pop(n, None)
        sys.modules.update(saved)


GAITS = ["forward", "backward", "turn left", "turn right", "turn left angle",
         "turn right angle", "stand", "sit", "ready", "wave", "push up", "dance",
         "look left", "look right", "look up", "look down"]


@pytest.mark.parametrize("gait", GAITS)
def test_only_turn_right_moves_differently(libs, gait):
    new, old = (lib.Picrawler() for lib in libs)
    for crawler in (new, old):
        for name in ("forward", gait, "wave", gait, "backward", "sit", gait):
            crawler.do_action(name, step=2, speed=70)
    assert new.moves
    assert (new.moves != old.moves) == (gait == "turn right")


def test_turn_right_fixes_one_coordinate(libs):
    new, old = (lib.Picrawler() for lib in libs)
    a, b = new.move_list["turn right"], old.move_list["turn right"]
    diff = [(f, leg, axis) for f in range(len(a)) for leg in range(4) for axis in range(3)
            if a[f][leg][axis] != b[f][leg][axis]]
    ml = new.move_list
    assert len(diff) == 3 and {d[2] for d in diff} == {1}
    for f, leg, axis in diff:
        assert (a[f][leg][axis], b[f][leg][axis]) == (ml.TURN_Y1, ml.TURN_X1)


@pytest.mark.parametrize("name", [g for g in GAITS if " " in g])
def test_underscores_and_spaces_do_the_same(libs, name):
    a, b = libs[0].Picrawler(), libs[0].Picrawler()
    for _ in range(3):
        a.do_action(name)
        b.do_action(name.replace(" ", "_"))
    assert a.moves == b.moves
    assert a.stand_position == b.stand_position


def test_do_step_keeps_track_of_the_pose(libs):
    a, b = libs[0].Picrawler(), libs[0].Picrawler()
    a.do_step("stand")
    a.moves.clear()
    a.do_action("forward")
    up = len(a.moves)
    a.do_step("sit")
    a.moves.clear()
    a.do_action("forward")
    assert len(a.moves) > up      # from sitting it stands up first
    b.do_action("stand")
    b.moves.clear()
    b.do_action("forward")
    assert len(b.moves) == up     # the same as after do_action


@pytest.mark.parametrize("pose", ["stand", "sit"])
@pytest.mark.parametrize("steps", [1, 2])
def test_do_step_poses_follow_the_leg_order(libs, pose, steps):
    # After an odd number of gait steps the legs are mirrored; the named pose
    # must end with the feet where do_action puts them.
    a, b = libs[0].Picrawler(), libs[0].Picrawler()
    for crawler in (a, b):
        crawler.do_action("forward", step=steps)
    a.do_step(pose)
    b.do_action(pose)
    assert a.moves[-1] == b.moves[-1]


def test_calibration_adds_to_the_saved_offset(libs):
    crawler = libs[0].Picrawler()
    crawler.offset = [float(i) for i in range(12)]
    crawler.cali_helper_web(2, "up", 0)
    assert crawler.saved == []
    crawler.cali_helper_web(2, "up", 1)
    (saved,) = crawler.saved
    assert saved[:3] == [0, 1, 2] and saved[6:] == [6, 7, 8, 9, 10, 11]
    assert saved[3:6] != [3, 4, 5]
    assert all(abs(s - o) < 5 for s, o in zip(saved[3:6], (3, 4, 5)))
    with pytest.raises(TypeError):      # what it did before
        libs[1].Picrawler().cali_helper_web(2, "up", 1)


def test_unknown_and_custom_actions(libs, capsys):
    crawler = libs[0].Picrawler()
    for name in ("fly", "my action", "__class__", "z_current", "keys", None):
        crawler.do_action(name)
    assert capsys.readouterr().out.count("No such action") == 6
    assert crawler.moves == []
    frame = [[60, 0, -30]] * 4
    crawler.add_action("hop", [frame, frame])
    crawler.do_action("hop", step=2)
    assert len(crawler.moves) == 4


def test_saved_positions_do_not_change_later(libs):
    crawler = libs[0].Picrawler()
    crawler.do_action("stand")
    saved = crawler.current_step_all_leg_value()
    before = [list(leg) for leg in saved]
    mixed = crawler.mix_step(saved, 0, [50, 50, -40])
    crawler.cali_helper_web(1, "up", 0)
    assert saved == before and mixed[1:] == before[1:]


# ── where the calibration is kept ────────────────────────────────────────


def test_safe_file_is_used_and_the_swap_undone(libs):
    lib = libs[0]
    assert lib.Picrawler().db_class is lib.SafeFileDB
    assert Robot.__init__.__globals__["fileDB"] is fileDB
    lib.Picrawler.SAFE_OFFSET_FILE = False
    assert lib.Picrawler().db_class is fileDB


def test_a_custom_offset_file_is_never_replaced(libs, tmp_path):
    lib = libs[0]
    line = "picrawler_servo_offset_list = [%d]\n\n"
    default = tmp_path / ".config" / ".picrawler.config"
    default.parent.mkdir()
    custom = tmp_path / "second_robot.config"
    custom.write_text(line % 2)
    os.utime(custom, (1, 1))
    default.write_text(line % 1)        # more recent than the custom file
    lib.Picrawler.OFFSET_FILE = str(custom)
    assert lib.Picrawler().db_path == str(custom)
    assert custom.read_text() == line % 2


@pytest.mark.skipif(os.geteuid() != 0, reason="acts as root started by sudo")
def test_sudo_uses_the_users_home(tmp_path):
    """In a process of its own: the path is worked out at import."""
    code = f"""
import sys, types, pwd, os
class Robot:
    def __init__(self, pins, db=None, **k): self.path = db
fileDB = None
hat = types.ModuleType('robot_hat'); hat.Robot = Robot
hat.utils = types.SimpleNamespace(reset_mcu=lambda: None)
sys.modules['robot_hat'] = hat
sys.path.insert(0, {str(ROOT)!r})
real = pwd.getpwnam
class PW: pw_dir = {str(tmp_path / 'user')!r}; pw_uid = pw_gid = 65534
pwd.getpwnam = lambda n: PW if n == 'pi-test' else real(n)
from picrawler.picrawler import Picrawler
print(Picrawler().path)
"""
    root_file = tmp_path / "root" / ".config" / ".picrawler.config"
    root_file.parent.mkdir(parents=True)
    root_file.write_text("picrawler_servo_offset_list = [7]\n\n")
    (tmp_path / "user").mkdir()
    env = dict(os.environ, HOME=str(tmp_path / "root"), SUDO_USER="pi-test")
    out = subprocess.run([sys.executable, "-c", code], env=env, capture_output=True,
                         text=True, check=True).stdout.splitlines()
    new = tmp_path / "user" / ".config" / ".picrawler.config"
    assert out[-1] == str(new)
    assert new.read_text() == root_file.read_text()
    # both the file and the folder made for it belong to the user, not root
    assert new.stat().st_uid == new.parent.stat().st_uid == 65534
