#!/usr/bin/env python3
"""Python side of the parity harness.

Runs parity scenarios against the REAL ``picrawler`` and ``robot_hat`` code
and writes results in the same JSON shape as the Rust oracle
(``rust/parity/src/lib.rs``). Only the lowest layer is faked: the SMBus
object, the shell helpers (``command_exists``, ``command_path``,
``run_command``, ``os.popen``), ``time.sleep``/``time.time``, the
``robot_hat.robot.User`` constant and stdout. The offsets file goes to the
real file system, inside the scenario's private directory.

Usage: py_oracle.py --tmp DIR --in SCENARIOS.json --out RESULTS.json
"""

import argparse
import contextlib
import errno
import hashlib
import importlib.util
import io
import json
import math
import os
import shutil
import stat
import struct
import sys
import time

ALL_LIMIT = 120
HEAD_TAIL = 50
UMASK = 0o022

REAL_STDOUT = sys.stdout
REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
REFERENCE = os.path.join(REPO, 'rust', 'parity', 'reference', 'picrawler.py')
if REPO not in sys.path:
    sys.path.insert(0, REPO)  # this checkout's picrawler package


def import_targets():
    """Import robot_hat and picrawler off a Raspberry Pi."""
    real_listdir = os.listdir

    def listdir(path='.'):
        # robot_hat.device.Devices() scans the device tree at import time.
        if path == '/proc/device-tree/':
            return []
        return real_listdir(path)

    os.listdir = listdir
    try:
        with contextlib.redirect_stdout(io.StringIO()):  # pygame's banner
            import robot_hat  # noqa: F401
            import robot_hat.filedb
            import robot_hat.i2c
            import robot_hat.pwm
            import robot_hat.robot
            import robot_hat.utils
            import picrawler
            # The original Python, before the library's own fixes. Loaded as
            # part of the package, so it uses this checkout's offsets_file.
            spec = importlib.util.spec_from_file_location('picrawler.reference', REFERENCE)
            pc = importlib.util.module_from_spec(spec)
            sys.modules[spec.name] = pc
            spec.loader.exec_module(pc)
            import picrawler.picrawler as library
    finally:
        os.listdir = real_listdir
    return robot_hat, pc, library


# pc: the reference; library: this checkout's picrawler/picrawler.py, for the
# ops flagged "library" (Rust: Fixes::library_fixes).
robot_hat, pc, library = import_targets()
from robot_hat.filedb import fileDB  # noqa: E402
from picrawler.offsets_file import SafeFileDB, migrate_offsets  # noqa: E402
from robot_hat.i2c import I2C  # noqa: E402

# ------------------------------------------------------------------ encoding


def enc_num(x):
    if isinstance(x, bool) or not isinstance(x, (int, float)):
        raise TypeError('not a number: %r' % (x,))
    if isinstance(x, int):
        return {'i': str(x)}
    if math.isnan(x):
        return {'f': 'nan'}
    return {'f': '0x%016x' % struct.unpack('<Q', struct.pack('<d', x))[0]}


def dec_num(v):
    if 'i' in v:
        return int(v['i'])
    if v['f'] == 'nan':
        return float('nan')
    return struct.unpack('<d', struct.pack('<Q', int(v['f'], 16)))[0]


def enc_value(x):
    """Encode a method's return value like the Rust oracle does."""
    if x is None or isinstance(x, (bool, str)):
        return x
    if isinstance(x, (int, float)):
        return enc_num(x)
    if isinstance(x, (list, tuple)):
        return [enc_value(v) for v in x]
    return {'other': type(x).__name__}


def enc_int(v):
    if -2**63 <= v < 2**63:
        return v
    return 'big:%d' % v


def canon(obj):
    return json.dumps(obj, sort_keys=True, separators=(',', ':'), ensure_ascii=False)


def summarize(events):
    h = hashlib.sha256()
    for e in events:
        h.update(canon(e).encode('utf-8'))
        h.update(b'\n')
    out = {'n': len(events), 'sha': h.hexdigest()}
    if len(events) <= ALL_LIMIT:
        out['all'] = events
    else:
        out['head'] = events[:HEAD_TAIL]
        out['tail'] = events[-HEAD_TAIL:]
    return out


# --------------------------------------------------------------- the fakes


class Sim:
    """State of the fake machine (one per scenario)."""

    def __init__(self, config, tmp):
        self.tmp = tmp
        self.which_found = list(config.get('which_found', ['pinctrl']))
        self.command_paths = [tuple(p) for p in config.get(
            'command_paths', [['i2cdetect', '/usr/sbin/i2cdetect']])]
        self.scan_outputs = list(config.get('scan_outputs', [I2CDETECT_HAT]))
        self.fail_opens = set(config.get('fail_opens', []))
        self.fail_writes = set(config.get('fail_writes', []))
        self.user = config.get('user', 'pi')
        self.clock = dec_num(config['time0']) if 'time0' in config else 1000.0
        self.opens = 0
        self.writes = 0
        self.scans = 0
        self.events = []

    def norm(self, s):
        return s.replace(self.tmp, '$TMP')

    def emit(self, ev):
        self.events.append(ev)


I2CDETECT_HAT = (
    "     0  1  2  3  4  5  6  7  8  9  a  b  c  d  e  f\n"
    "00:                         -- -- -- -- -- -- -- -- \n"
    "10: -- -- -- -- 14 -- -- -- -- -- -- -- -- -- -- -- \n"
    "20: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n"
    "30: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n"
    "40: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n"
    "50: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n"
    "60: -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- -- \n"
    "70: -- -- -- -- -- -- -- --                         \n"
)

SIM = None


class FakeSMBus:
    def __init__(self, bus=None, force=False):
        h = SIM.opens
        fail = h in SIM.fail_opens
        SIM.opens += 1
        SIM.emit({'ev': 'open', 'bus': bus, 'h': h, 'fail': fail})
        if fail:
            raise OSError(errno.ENOENT, os.strerror(errno.ENOENT), '/dev/i2c-%d' % bus)
        self.h = h

    def write_word_data(self, i2c_addr, register, value, force=None):
        k = SIM.writes
        SIM.writes += 1
        fail = k in SIM.fail_writes
        SIM.emit({'ev': 'w16', 'h': self.h, 'addr': i2c_addr, 'reg': register,
                  'val': enc_int(value), 'fail': fail})
        if fail:
            raise OSError(errno.EREMOTEIO, os.strerror(errno.EREMOTEIO))

    def close(self):
        pass


def fake_command_exists(cmd):
    found = cmd in SIM.which_found
    SIM.emit({'ev': 'which', 'cmd': SIM.norm(cmd), 'found': found})
    return found


def fake_command_path(cmd, extra_dirs=('/usr/sbin', '/sbin', '/usr/local/sbin')):
    path = next((p for c, p in SIM.command_paths if c == cmd), '')
    SIM.emit({'ev': 'path', 'cmd': SIM.norm(cmd), 'path': SIM.norm(path)})
    return path


def fake_run_command(cmd, user=None, group=None):
    SIM.emit({'ev': 'run', 'cmd': SIM.norm(cmd)})
    if 'i2cdetect' not in cmd:
        return 0, ''
    k = SIM.scans
    SIM.scans += 1
    if not SIM.scan_outputs:
        return 0, ''
    return 0, SIM.scan_outputs[min(k, len(SIM.scan_outputs) - 1)]


def fake_popen(cmd, mode='r', buffering=-1):
    SIM.emit({'ev': 'popen', 'cmd': SIM.norm(cmd)})
    return io.StringIO('')


def fake_sleep(secs):
    SIM.clock += secs
    SIM.emit({'ev': 'sleep', 'v': enc_num(secs)})


def fake_time():
    return SIM.clock


class FakeStdout:
    def write(self, text):
        if SIM.events and SIM.events[-1]['ev'] == 'print':
            SIM.events[-1]['text'] += SIM.norm(text)
        else:
            SIM.emit({'ev': 'print', 'text': SIM.norm(text)})
        return len(text)

    def flush(self):
        pass


def fake_fix_owner(file_path, mode, owner, created_dirs):
    SIM.emit({'ev': 'fix_owner', 'path': SIM.norm(file_path), 'mode': mode, 'owner': owner,
              'dirs': [SIM.norm(d) for d in created_dirs]})


def install_fakes():
    robot_hat.i2c.SMBus = FakeSMBus
    robot_hat.i2c.command_path = fake_command_path
    robot_hat.i2c.run_command = fake_run_command
    robot_hat.utils.command_exists = fake_command_exists
    robot_hat.utils.run_command = fake_run_command
    robot_hat.filedb.sleep = fake_sleep
    time.sleep = fake_sleep
    time.time = fake_time
    os.popen = fake_popen
    sys.modules['picrawler.offsets_file'].fix_owner = fake_fix_owner


# ---------------------------------------------------------------- scenarios


def setup_files(tmp, files):
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    os.chmod(tmp, 0o755)
    for f in files or []:
        path = os.path.join(tmp, f['path'])
        t = f['type']
        if t == 'dir':
            os.makedirs(path, exist_ok=True)
        elif t == 'file':
            if 'text' in f:
                data = f['text'].encode('utf-8')
            elif 'hex' in f:
                data = bytes.fromhex(f['hex'])
            else:
                data = b''
            with open(path, 'wb') as fh:
                fh.write(data)
        elif t == 'symlink':
            os.symlink(f['target'], path)
        else:
            raise ValueError('unknown file type %r' % t)
        if 'mode' in f:
            os.chmod(path, f['mode'])
        if 'mtime' in f:
            os.utime(path, ns=(f['mtime'], f['mtime']))


def files_snapshot(root):
    out = []

    def walk(rel):
        d = os.path.join(root, rel) if rel else root
        try:
            names = sorted(os.listdir(d))
        except OSError:
            return
        for name in names:
            relp = name if not rel else rel + '/' + name
            full = root + '/' + relp
            st = os.lstat(full)
            mode = stat.S_IMODE(st.st_mode)
            if stat.S_ISLNK(st.st_mode):
                out.append({'path': relp, 'type': 'link', 'target': os.readlink(full)})
            elif stat.S_ISDIR(st.st_mode):
                out.append({'path': relp, 'type': 'dir', 'mode': mode})
                walk(relp)
            else:
                with open(full, 'rb') as fh:
                    data = fh.read()
                try:
                    content = {'text': data.decode('utf-8')}
                except UnicodeDecodeError:
                    content = {'hex': data.hex()}
                out.append({'path': relp, 'type': 'file', 'mode': mode, 'data': content})

    walk('')
    return out


class NoRobot(Exception):
    pass


class Ctx:
    def __init__(self, tmp):
        self.tmp = tmp
        self.pc = pc
        self.robot = None
        self.db = None
        self.vars = {}
        self.kinds = {}

    def path(self, rel):
        return self.tmp + '/' + rel

    def r(self):
        if self.robot is None:
            raise NoRobot('no robot (harness)')
        return self.robot

    # argument expressions (see lib.rs)
    def leg_expr(self, v):
        if isinstance(v, list):
            return [dec_num(x) for x in v]
        obj = self.vars[v['var']]
        if 'idx' in v:
            return obj[v['idx']]
        return obj

    def frame_expr(self, v):
        if isinstance(v, list):
            return [self.leg_expr(x) for x in v]
        return self.vars[v['var']]

    def step_item(self, v):
        if 'name' in v:
            return v['name']
        if 'frame' in v:
            return self.frame_expr(v['frame'])
        return ()

    def bind(self, op, value):
        if 'bind' in op:
            self.vars[op['bind']] = value

    def snapshot(self):
        out = {}
        leg_ids, num_ids = [], []
        legs, lists = {}, {}

        def leg_id(obj):
            leg_ids.append(legs.setdefault(id(obj), len(legs)))

        def list_id(obj):
            num_ids.append(lists.setdefault(id(obj), len(lists)))

        def frame(f):
            return [enc_value(list(leg)) for leg in f]

        r = self.robot
        if r is not None:
            out['current_coord'] = frame(r.current_coord)
            out['coord_temp'] = frame(r.coord_temp)
            out['stand_position'] = enc_num(r.stand_position)
            ml = r.move_list
            out['move_list'] = {
                'z_current': enc_num(ml.z_current),
                'stand_position': enc_num(ml.stand_position),
                'ready_state': enc_num(ml.ready_state),
                'angle': enc_num(ml.angle),
            }
            out['step_list'] = [[k, [frame(f) for f in frames]] for k, frames in r.step_list.items()]
            mla = []
            for k, items in r.move_list_add.items():
                if items is None:
                    mla.append([k, None])
                    continue
                enc = []
                for item in items:
                    if isinstance(item, str):
                        enc.append({'name': item})
                    elif isinstance(item, list):
                        enc.append({'frame': frame(item)})
                    else:
                        enc.append({'other': True})
                mla.append([k, enc])
            out['move_list_add'] = mla
            out['servo_positions'] = enc_value(r.servo_positions)
            out['calibrate_position'] = enc_value(r.calibrate_position)
            out['offset'] = enc_value(r.offset)
            out['direction'] = enc_value(r.direction)
            out['origin_positions'] = enc_value(r.origin_positions)
            out['servos'] = [[s.channel, s.address, s.timer_index, s._smbus.h] for s in r.servo_list]
            for leg in r.current_coord:
                leg_id(leg)
            for leg in r.coord_temp:
                leg_id(leg)
            for frames in r.step_list.values():
                for f in frames:
                    for leg in f:
                        leg_id(leg)
            for items in r.move_list_add.values():
                for item in items or []:
                    if isinstance(item, list):
                        for leg in item:
                            leg_id(leg)
            list_id(r.servo_positions)
            list_id(r.calibrate_position)
        d1 = self.pc.Picrawler.do_single_leg.__defaults__[0]
        d2 = self.pc.Picrawler.mix_step.__defaults__[0]
        out['defaults'] = {'do_single_leg': enc_value(d1), 'mix_step': enc_value(d2)}
        leg_id(d1)
        leg_id(d2)
        vs = {}
        for name in sorted(self.vars):
            v = self.vars[name]
            kind = self.kinds[name]
            if kind == 'leg':
                vs[name] = enc_value(v)
                leg_id(v)
            elif kind == 'frame':
                vs[name] = frame(v)
                for leg in v:
                    leg_id(leg)
            else:
                vs[name] = enc_value(v)
                list_id(v)
        out['vars'] = vs
        out['leg_ids'] = leg_ids
        out['num_ids'] = num_ids
        out['clock'] = enc_num(SIM.clock)
        out['files'] = files_snapshot(self.tmp)
        return out

    def set_env(self, env):
        """Set HOME (relative to the scenario directory) and SUDO_USER;
        returns the default offsets file, which both versions of the library
        work out when they are imported."""
        if env is not None:
            os.environ['HOME'] = self.path(env['HOME'])
            os.environ.pop('SUDO_USER', None)
            if env.get('SUDO_USER') is not None:
                os.environ['SUDO_USER'] = env['SUDO_USER']
        if self.pc is pc:
            return os.path.expanduser('~/.config/.picrawler.config')
        library.DEFAULT_OFFSET_FILE = os.path.join(
            library._user_home(), '.config', '.picrawler.config')
        return library.DEFAULT_OFFSET_FILE

    def op(self, op):
        kind = op['op']
        if kind == 'new':
            self.pc = library if op.get('library', False) else pc
            cls = self.pc.Picrawler
            default = self.set_env(op.get('env'))
            cls.OFFSET_FILE = default if op['offset_file'] is None else self.path(op['offset_file'])
            cls.SAFE_OFFSET_FILE = bool(op.get('safe', False))
            kwargs = {}
            if op.get('pin_list') is not None:
                kwargs['pin_list'] = list(op['pin_list'])
            if op.get('init_angles') is not None:
                kwargs['init_angles'] = [dec_num(x) for x in op['init_angles']]
            self.robot = None
            self.robot = cls(**kwargs)
            return None
        if kind == 'let':
            name = op['var']
            if 'frame' in op:
                self.vars[name] = self.frame_expr(op['frame'])
                self.kinds[name] = 'frame'
            elif 'leg' in op:
                self.vars[name] = [dec_num(x) for x in op['leg']]
                self.kinds[name] = 'leg'
            else:
                self.vars[name] = [dec_num(x) for x in op['nums']]
                self.kinds[name] = 'nums'
            return None
        if kind == 'setitem':
            target = self.leg_expr(op['target'])
            target[op['i']] = dec_num(op['value'])
            return None
        if kind == 'fs':
            path = self.path(op['path'])
            action = op['action']
            if action == 'remove':
                os.remove(path)
            elif action == 'rmtree':
                shutil.rmtree(path)
            elif action == 'mkdir':
                os.makedirs(path, exist_ok=True)
            elif action == 'write':
                with open(path, 'wb') as fh:
                    fh.write(op['text'].encode('utf-8'))
            else:
                raise ValueError('unknown fs action %r' % action)
            return None
        if kind == 'set':
            assert op['attr'] == 'stand_position'
            self.r().stand_position = op['value']
            return None
        if kind == 'move_list_set':
            setattr(self.r().move_list, op['attr'], dec_num(op['value']))
            return None
        if kind == 'snapshot':
            return self.snapshot()
        if kind == 'call':
            return self.call(op)
        if kind == 'py':
            return py_op(op)
        if kind == 'migrate':
            migrate_offsets(self.path(op['old']), self.path(op['new']), op['key'], op['owner'])
            return None
        if kind == 'filedb_new':
            self.db = None
            cls = SafeFileDB if op.get('safe', False) else fileDB
            self.db = cls(db=self.path(op['path']), mode='774', owner=robot_hat.robot.User)
            return None
        if kind == 'filedb_get':
            return self.db.get(op['name'], default_value=op['default'])
        if kind == 'filedb_set':
            self.db.set(op['name'], op['value'])
            return None
        raise ValueError('unknown op %r' % kind)

    def call(self, op):
        m = op['m']
        if m == 'do_action':
            self.r().do_action(op['name'], step=op['step'], speed=dec_num(op['speed']))
            return None
        if m == 'do_step':
            return enc_value(self.r().do_step(
                self.step_item(op['step']), speed=dec_num(op['speed']),
                israise=op.get('israise', False)))
        if m == 'set_angle':
            angles = [[dec_num(x) for x in a] for a in op['angles']]
            return enc_value(self.r().set_angle(angles, speed=dec_num(op['speed']),
                                                israise=op.get('israise', False)))
        if m == 'coord2polar':
            return enc_value(self.r().coord2polar([dec_num(x) for x in op['coord']]))
        if m == 'polar2coord':
            return enc_value(self.r().polar2coord([dec_num(x) for x in op['angles']]))
        if m == 'limit':
            return enc_value(self.r().limit(dec_num(op['min']), dec_num(op['max']), dec_num(op['x'])))
        if m == 'limit_angle':
            return enc_value(self.r().limit_angle([dec_num(x) for x in op['angles']]))
        if m == 'current_step_leg_value':
            v = self.r().current_step_leg_value(op['leg'])
            self.bind(op, v)
            if 'bind' in op:
                self.kinds[op['bind']] = 'leg'
            return enc_value(v)
        if m == 'current_step_all_leg_value':
            v = self.r().current_step_all_leg_value()
            out = [enc_value(list(leg)) for leg in v]
            self.bind(op, v)
            if 'bind' in op:
                self.kinds[op['bind']] = 'frame'
            return out
        if m == 'current_step_all_leg_angle':
            v = self.r().current_step_all_leg_angle()
            self.bind(op, v)
            if 'bind' in op:
                self.kinds[op['bind']] = 'nums'
            return enc_value(v)
        if m == 'do_single_leg':
            kwargs = {}
            if op.get('coord') is not None:
                kwargs['coodinate'] = self.leg_expr(op['coord'])
            if op.get('speed') is not None:
                kwargs['speed'] = dec_num(op['speed'])
            self.r().do_single_leg(op['leg'], **kwargs)
            return None
        if m == 'mix_step':
            basic = self.frame_expr(op['basic'])
            kwargs = {}
            if op.get('coord') is not None:
                kwargs['coodinate'] = self.leg_expr(op['coord'])
            v = self.r().mix_step(basic, op['leg'], **kwargs)
            out = [enc_value(list(leg)) for leg in v]
            self.bind(op, v)
            if 'bind' in op:
                self.kinds[op['bind']] = 'frame'
            return out
        if m == 'add_action':
            actions = op.get('actions')
            if actions is not None:
                actions = [self.step_item(x) for x in actions]
            self.r().add_action(op['name'], actions)
            return None
        if m == 'cali_helper_web':
            self.r().cali_helper_web(op['leg'], op['pos'], op['enter'])
            return None
        if m == 'servo_move':
            bpm = op.get('bpm')
            self.r().servo_move([dec_num(x) for x in op['targets']], speed=dec_num(op['speed']),
                                bpm=None if bpm is None else dec_num(bpm))
            return None
        if m == 'servo_write_all':
            self.r().servo_write_all([dec_num(x) for x in op['angles']])
            return None
        if m == 'servo_write_raw':
            self.r().servo_write_raw([dec_num(x) for x in op['angles']])
            return None
        if m == 'set_offset':
            self.r().set_offset([dec_num(x) for x in op['offsets']])
            return None
        if m == 'calibration':
            self.r().calibration()
            return None
        if m == 'soft_reset':
            self.r().soft_reset()
            return None
        if m == 'reset':
            lst = op.get('list')
            if lst is None:
                self.r().reset()
            elif isinstance(lst, list):
                self.r().reset([dec_num(x) for x in lst])
            else:
                self.r().reset(self.vars[lst['var']])
            return None
        if m == 'ml_state':
            ml = self.r().move_list
            return {k: enc_num(getattr(ml, k))
                    for k in ('z_current', 'stand_position', 'ready_state', 'angle')}
        if m == 'move_list_get':
            return enc_value(self.r().move_list[op['name']])
        if m == 'move_list_call':
            ml = self.r().move_list
            args = [dec_num(x) for x in op.get('args', [])]
            fn = op['fn']
            if fn in ('is_sit', 'is_stand'):
                return getattr(ml, fn)()
            return enc_value(getattr(ml, fn)(*args))
        raise ValueError('unknown method %r' % m)


def py_op(op):
    fn = op['fn']
    args = op['args']

    def a(k):
        return dec_num(args[k])

    if fn == 'add':
        return enc_num(a(0) + a(1))
    if fn == 'sub':
        return enc_num(a(0) - a(1))
    if fn == 'mul':
        return enc_num(a(0) * a(1))
    if fn == 'truediv':
        return enc_num(a(0) / a(1))
    if fn == 'pow':
        return enc_num(a(0) ** a(1))
    if fn == 'neg':
        return enc_num(-a(0))
    if fn == 'abs':
        return enc_num(abs(a(0)))
    if fn == 'cmp':
        x, y = a(0), a(1)
        return [x == y, x != y, x < y, x <= y, x > y, x >= y]
    if fn == 'min2':
        return enc_num(min(a(0), a(1)))
    if fn == 'max2':
        return enc_num(max(a(0), a(1)))
    if fn == 'minl':
        return enc_num(min([dec_num(x) for x in args[0]]))
    if fn == 'maxl':
        return enc_num(max([dec_num(x) for x in args[0]]))
    if fn == 'int':
        return enc_num(int(a(0)))
    if fn == 'float':
        return enc_num(float(a(0)))
    if fn == 'round0':
        return enc_num(round(a(0)))
    if fn == 'round_nd':
        return enc_num(round(a(0), a(1)))
    if fn == 'repr':
        return repr(a(0))
    if fn == 'list_repr':
        return str([dec_num(x) for x in args[0]])
    if fn == 'truthy':
        return bool(a(0))
    if fn in ('sqrt', 'acos', 'sin', 'cos', 'atan'):
        return enc_num(getattr(math, fn)(a(0)))
    if fn == 'atan2':
        return enc_num(math.atan2(a(0), a(1)))
    if fn == 'mpow':
        return enc_num(math.pow(a(0), a(1)))
    if fn == 'float_str':
        return enc_num(float(args[0]))
    if fn == 'int_hex':
        try:
            return enc_num(int(args[0], 16))
        except ValueError:
            return None
    if fn == 'strip':
        return args[0].strip()
    if fn == 'readlines':
        return io.TextIOWrapper(io.BytesIO(args[0].encode('utf-8')), encoding='utf-8',
                                newline=None).readlines()
    if fn == 'scan':
        class Bus:
            _bus = 1

            def _debug(self, *a):
                pass
        return I2C.scan(Bus())
    raise ValueError('unknown py function %r' % fn)


def reset_process_state():
    robot_hat.pwm.timer = [{"arr": 1} for _ in range(7)]
    for mod in (pc, library):
        mod.Picrawler.do_single_leg.__defaults__ = ([50, 50, -33], 50)
        mod.Picrawler.mix_step.__defaults__ = ([50, 50, -33],)


def run_scenario(sc, tmp):
    global SIM
    reset_process_state()
    config = sc.get('config', {})
    setup_files(tmp, config.get('files'))
    SIM = Sim(config, tmp)
    robot_hat.robot.User = SIM.user
    ctx = Ctx(tmp)
    results = []
    for op in sc['ops']:
        sys.stdout = FakeStdout()
        try:
            v = ctx.op(op)
            r = {'ok': v}
        except NoRobot as e:
            r = {'err': ['NameError', str(e)]}
        except Exception as e:  # noqa: BLE001 - every Python exception is data
            r = {'err': [type(e).__name__, SIM.norm(str(e))]}
        finally:
            sys.stdout = REAL_STDOUT
        events = SIM.events
        SIM.events = []
        results.append({'r': r, 'ev': summarize(events)})
    ctx.robot = None
    ctx.db = None
    reset_process_state()
    return {'name': sc['name'], 'results': results}


def quiet_unraisable(unraisable):
    # robot_hat's I2C.__del__ fails on servos whose __init__ failed before
    # opening the bus ("Exception ignored in ..."); that is noise, not output.
    pass


def run_scenarios(scenarios, tmp):
    sys.unraisablehook = quiet_unraisable
    os.umask(UMASK)
    install_fakes()
    return [run_scenario(sc, tmp) for sc in scenarios]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--tmp', required=True)
    ap.add_argument('--in', dest='inp', required=True)
    ap.add_argument('--out', required=True)
    a = ap.parse_args()
    with open(a.inp, encoding='utf-8') as f:
        doc = json.load(f)
    scenarios = doc['scenarios'] if isinstance(doc, dict) else doc
    results = run_scenarios(scenarios, os.path.abspath(a.tmp))
    with open(a.out, 'w', encoding='utf-8') as f:
        json.dump(results, f, ensure_ascii=False)


if __name__ == '__main__':
    main()
