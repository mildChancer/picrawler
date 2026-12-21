#!/usr/bin/env python3
"""Parity scenarios for the Rust port (rust/PLAN.md sections 4 and 5).

A suite is a list of scenarios. A scenario is

    {"name": str, "config": {...}, "ops": [op, ...]}

written in the op language both oracles implement (py_oracle.py and
../src/lib.rs). Numbers are typed: {"i": "<decimal>"} is a Python int,
{"f": "0x<16 hex digits>"} a float by its bits, {"f": "nan"} a NaN.

An op flagged "unsupported": true lies outside the contract (PLAN.md section
7): the Rust port may answer it with Unsupported, which ends the comparison of
that scenario. Flags are worked out here from Python's own behaviour (for
action names: by evaluating the name the way MoveList.__getitem__ does), never
copied from the Rust tables, so a wrong Rust table shows up as a mismatch.

Everything is deterministic: random suites use fixed seeds. `scale`
multiplies the size of the random parts.

Usage: scenarios.py [--scale N] SUITE OUT.json
"""

import argparse
import json
import keyword
import math
import random
import struct
import sys

NAN = float('nan')
INF = float('inf')

# ------------------------------------------------------------------ helpers


def num(x):
    """A Python number in the harness encoding."""
    if isinstance(x, bool) or not isinstance(x, (int, float)):
        raise TypeError('not a number: %r' % (x,))
    if isinstance(x, int):
        return {'i': str(x)}
    if math.isnan(x):
        return {'f': 'nan'}
    return {'f': '0x%016x' % struct.unpack('<Q', struct.pack('<d', x))[0]}


def nums(xs):
    return [num(x) for x in xs]


def frame(*legs):
    """A literal frame: a list of literal legs (3 numbers each)."""
    return [nums(leg) for leg in legs]


def bits_float(b):
    return struct.unpack('<d', struct.pack('<Q', b))[0]


def in_i128(v):
    return -(2 ** 127) <= v < 2 ** 127


def exact_float(i):
    """True if the int i converts to a float exactly."""
    return float(i) == i


OFFSET_FILE = 'home/pi/.config/.picrawler.config'
OFFSET_NAME = 'picrawler_servo_offset_list'
HEADER = '# robot-hat config and calibration value of robots\n\n'

# The 16 MoveList gait properties, and the action names users pass.
GAIT_PROPS = ['sit', 'stand', 'ready', 'forward', 'backward', 'turn_left', 'turn_right',
              'push_up', 'wave', 'look_left', 'look_right', 'turn_left_angle',
              'turn_right_angle', 'look_up', 'look_down', 'dance']
ACTIONS = ['forward', 'backward', 'turn left', 'turn right', 'turn left angle',
           'turn right angle', 'sit', 'stand', 'ready', 'wave', 'push up', 'look left',
           'look right', 'look up', 'look down']
CALI_POS = ['up', 'down', 'left', 'right', 'high', 'low', 'nope']


def new(offset_file=OFFSET_FILE, pin_list=None, init_angles=None, unsupported=False):
    op = {'op': 'new', 'offset_file': offset_file}
    if pin_list is not None:
        op['pin_list'] = list(pin_list)
    if init_angles is not None:
        op['init_angles'] = nums(init_angles)
    if unsupported:
        op['unsupported'] = True
    return op


def snap():
    return {'op': 'snapshot'}


def call(m, **kw):
    op = {'op': 'call', 'm': m}
    op.update(kw)
    return op


def ml_state():
    return call('ml_state')


def do_action(name, step=1, speed=100, unsupported=False):
    op = call('do_action', name=name, step=step, speed=num(speed))
    if unsupported:
        op['unsupported'] = True
    return op


def do_step(item, speed=100, israise=False):
    return call('do_step', step=item, speed=num(speed), israise=israise)


def step_name(name):
    return {'name': name}


def step_frame(f):
    """f: a list of leg expressions, or {"var": name} of a frame variable."""
    return {'frame': f}


STEP_OTHER = {'other': True}


def let_leg(var, leg):
    return {'op': 'let', 'var': var, 'leg': nums(leg)}


def let_frame(var, legs):
    return {'op': 'let', 'var': var, 'frame': legs}


def let_nums(var, xs):
    return {'op': 'let', 'var': var, 'nums': nums(xs)}


def setitem(target, i, value):
    return {'op': 'setitem', 'target': target, 'i': i, 'value': num(value)}


def var(name, idx=None):
    v = {'var': name}
    if idx is not None:
        v['idx'] = idx
    return v


def ml_set(attr, value):
    return {'op': 'move_list_set', 'attr': attr, 'value': num(value)}


def set_stand_position(v):
    return {'op': 'set', 'attr': 'stand_position', 'value': v}


def fs(action, path, text=None):
    op = {'op': 'fs', 'action': action, 'path': path}
    if text is not None:
        op['text'] = text
    return op


def scenario(name, ops, config=None):
    sc = {'name': name, 'ops': ops}
    if config:
        sc['config'] = config
    return sc


def file_entry(path, text=None, hexdata=None, mode=None, mtime=None):
    f = {'path': path, 'type': 'file'}
    if text is not None:
        f['text'] = text
    if hexdata is not None:
        f['hex'] = hexdata
    if mode is not None:
        f['mode'] = mode
    if mtime is not None:
        f['mtime'] = mtime  # nanoseconds
    return f


def dir_entry(path, mode=None):
    f = {'path': path, 'type': 'dir'}
    if mode is not None:
        f['mode'] = mode
    return f


def symlink_entry(path, target):
    return {'path': path, 'type': 'symlink', 'target': target}


def offsets_line(values):
    return '%s = %s\n\n' % (OFFSET_NAME, values)


def pack(prefix, ops, per=300, config=None):
    """Stateless ops: supported ones in batches, each flagged one alone (an
    Unsupported answer ends the comparison of its scenario)."""
    out = []
    ops = [o for o in ops if o is not None]
    ok = [o for o in ops if not o.get('unsupported')]
    bad = [o for o in ops if o.get('unsupported')]
    for k in range(0, len(ok), per):
        out.append(scenario('%s_%d' % (prefix, k // per), ok[k:k + per], config))
    for k, o in enumerate(bad):
        out.append(scenario('%s_unsupported_%d' % (prefix, k), [o], config))
    return out


SUITES = {}


def suite(fn):
    SUITES[fn.__name__[len('suite_'):]] = fn
    return fn


def build(name, scale=1):
    scenarios = SUITES[name](scale)
    names = [sc['name'] for sc in scenarios]
    if len(names) != len(set(names)):
        raise ValueError('duplicate scenario names in %s' % name)
    return scenarios


# ------------------------------------------------------------ value pools

FLOATS = [
    0.0, -0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5, 2.5, -2.5, 3.5, 0.1, 0.2, 0.3, -0.1, 1 / 3,
    -2 / 3, 0.7, math.pi, math.e, 1e-7, 1e-5, 1e-4, 0.001, 0.0001234, 12345.6789, 1e15, 1e16,
    1e17, 9.999999999999999e15, 1e22, 1e23, 2.0 ** 52, 2.0 ** 52 + 0.5, 2.0 ** 53,
    2.0 ** 53 + 2, 2.0 ** 63, -2.0 ** 63, 2.0 ** 64, 2.0 ** 126, 2.0 ** 127, -2.0 ** 127,
    2.0 ** 128, 1e300, 1.7976931348623157e308, -1.7976931348623157e308,
    2.2250738585072014e-308, 2.225073858507201e-308, 5e-324, -5e-324, 91.58, 30.0, 33.0,
    159.0, 45.0, -50.0, 90.0, -90.0, 180.0, 4095.0, 0.03125, 0.09375, -0.03125, 2.675,
    1.00005, 0.00005, -0.00015, 0.12345, 1e-300, INF, -INF, NAN,
]
INTS = [
    0, 1, -1, 2, -2, 3, -3, 7, 10, 30, 33, 45, 48, 78, 90, -90, 180, 255, 4095, 65536,
    2 ** 31 - 1, -2 ** 31, 2 ** 52 + 1, 2 ** 53, 2 ** 53 + 1, -(2 ** 53) - 1, 2 ** 62,
    2 ** 63 - 1, -2 ** 63, 2 ** 63, 2 ** 64 + 1, 3 ** 60, -(3 ** 60), 2 ** 100 + 12345,
    -(2 ** 100), 2 ** 126, 2 ** 127 - 1, -(2 ** 127),
]
CORE = [0.0, -0.0, 0.5, -1.5, 2.5, 0.1, 1 / 3, 1e16, 2.0 ** 53, 1e300, 5e-324, INF, -INF, NAN,
        0, 1, -1, 2, -3, 90, 2 ** 53, 2 ** 53 + 1, -2 ** 63, 3 ** 60]


def rand_float(rng):
    k = rng.random()
    if k < 0.25:
        return bits_float(rng.getrandbits(64))
    if k < 0.55:
        return round(rng.uniform(-200, 200), rng.randint(0, 8))
    if k < 0.75:
        return rng.uniform(-1, 1) * 10.0 ** rng.randint(-30, 30)
    if k < 0.9:
        return rng.randint(-100000, 100000) / rng.choice([2, 4, 8, 16, 32, 64, 1024, 3, 10])
    return rng.choice(FLOATS)


def rand_int(rng):
    k = rng.random()
    if k < 0.5:
        return rng.randint(-1000, 1000)
    if k < 0.8:
        return rng.randint(-2 ** 62, 2 ** 62)
    return rng.choice(INTS)


def rand_num(rng):
    return rand_float(rng) if rng.random() < 0.65 else rand_int(rng)


# ------------------------------------------------- section 1: CPython numbers


def flag_binop(fn, a, b):
    both_int = isinstance(a, int) and isinstance(b, int)
    if fn in ('add', 'sub', 'mul'):
        if not both_int:
            return False
        return not in_i128({'add': a + b, 'sub': a - b, 'mul': a * b}[fn])
    if fn == 'truediv':
        return both_int and b != 0 and not (exact_float(a) and exact_float(b))
    if fn == 'pow':
        if both_int and b >= 0:
            if b > 2 ** 32 - 1 or (abs(a) >= 2 and b > 400):
                return True  # never computed: the result would be huge
            return not in_i128(a ** b)
        x, y = float(a), float(b)
        # a negative float to a fractional power is complex in Python
        return math.isfinite(x) and x < 0 and math.isfinite(y) and y != math.floor(y)
    raise ValueError(fn)


def py(fn, *args, unsupported=False):
    op = {'op': 'py', 'fn': fn, 'args': list(args)}
    if unsupported:
        op['unsupported'] = True
    return op


def binop(fn, a, b):
    if (fn == 'pow' and isinstance(a, int) and isinstance(b, int) and abs(a) >= 2
            and b > 400):
        return None  # Python would build a number of millions of digits
    return py(fn, num(a), num(b), unsupported=flag_binop(fn, a, b))


@suite
def suite_pymath(scale):
    rng = random.Random(1001)
    out = []

    # binary arithmetic
    ops = []
    for a in CORE:
        for b in CORE:
            for fn in ('add', 'sub', 'mul', 'truediv', 'pow'):
                ops.append(binop(fn, a, b))
    for _ in range(400 * scale):
        a, b = rand_num(rng), rand_num(rng)
        fn = rng.choice(('add', 'sub', 'mul', 'truediv', 'pow'))
        if fn == 'pow':
            if isinstance(b, int) and abs(b) > 300:
                b = rng.randint(-300, 300)
            if isinstance(b, float) and rng.random() < 0.5:
                b = float(rng.randint(-40, 40))
        ops.append(binop(fn, a, b))
    # int powers around the 128-bit edge, and huge exponents of 0, 1, -1
    for a in (2, -2, 3, 10, -10, 2 ** 62, 3 ** 60):
        for b in range(0, 140, 7):
            ops.append(binop('pow', a, b))
    for a in (0, 1, -1):
        for b in (0, 1, 2, 3, 2 ** 32 - 1, 2 ** 32, 2 ** 40 + 1, 2 ** 62, 2 ** 63 - 1):
            ops.append(binop('pow', a, b))
    for a in (0, 0.0, -0.0, 2, -2, 0.5, -0.5, INF, -INF, NAN, 1, -1, 1.0, -1.0):
        for b in (-1, -2, -3, -0.5, 0.5, 1, 2, 3, 0, 0.0, -0.0, INF, -INF, NAN, 1023, 1024,
                  -1074, -1075, 1e300, -1e300):
            ops.append(binop('pow', a, b))
    out += pack('pymath_arith', ops)

    # unary operations
    values = FLOATS + INTS + [rand_num(rng) for _ in range(150 * scale)]
    ops = []
    for x in values:
        ops.append(py('neg', num(x), unsupported=isinstance(x, int) and not in_i128(-x)))
        ops.append(py('abs', num(x), unsupported=isinstance(x, int) and not in_i128(abs(x))))
        big = isinstance(x, float) and math.isfinite(x) and not in_i128(int(x))
        ops.append(py('int', num(x), unsupported=big))
        ops.append(py('round0', num(x), unsupported=big))
        ops.append(py('float', num(x)))
        ops.append(py('truthy', num(x)))
        ops.append(py('repr', num(x)))
    for _ in range(700 * scale):
        ops.append(py('repr', num(bits_float(rng.getrandbits(64)))))
    for _ in range(250 * scale):
        ops.append(py('repr', num(round(rng.uniform(-1e6, 1e6), rng.randint(0, 17)))))
    # every power of two: the gap to the next float down is half the gap up,
    # so the closest shortest-length decimal may not round-trip there
    for e in range(-1074, 1024):
        ops.append(py('repr', num(math.ldexp(1.0, e))))
        ops.append(py('repr', num(-math.ldexp(1.0, e))))
    out += pack('pymath_unary', ops)

    # round(x, ndigits)
    ops = []
    ties = [k / 2 ** e for e in (5, 6, 7, 8, 9, 10, 12, 14) for k in range(1, 40, 3)]
    rvals = (FLOATS + INTS[:20] + ties + [-t for t in ties[:30]]
             + [round(rng.uniform(-500, 500), rng.randint(3, 7)) for _ in range(150 * scale)])
    for x in rvals:
        for nd in (0, 1, 2, 3, 4, 5, 8):
            ops.append(py('round_nd', num(x), num(nd)))
    for x in FLOATS + [0.1234567890123, 123.456, -5e-324]:
        for nd in (15, 16, 17, 22, 300, 323, 324, 1000, 2 ** 62):
            ops.append(py('round_nd', num(x), num(nd)))
        for nd in (-1, -2, -308, -309, -400, 2 ** 63):
            ops.append(py('round_nd', num(x), num(nd), unsupported=True))
    for x in (0, 5, 15, 25, -35, 12345):
        for nd in (-1, -2):
            ops.append(py('round_nd', num(x), num(nd), unsupported=True))
    out += pack('pymath_round', ops)

    # comparisons, min and max
    ops = []
    for a in CORE + [2 ** 53 + 2, 2.0 ** 53 + 2, -0.0, 9007199254740993, 2 ** 127 - 1, 2.0 ** 127]:
        for b in CORE + [2 ** 127 - 1, 2.0 ** 127, -(2 ** 127), -2.0 ** 127]:
            ops.append(py('cmp', num(a), num(b)))
            ops.append(py('min2', num(a), num(b)))
            ops.append(py('max2', num(a), num(b)))
    for _ in range(200 * scale):
        a, b = rand_num(rng), rand_num(rng)
        if rng.random() < 0.3:
            if isinstance(a, int):
                b = float(a)
            elif math.isfinite(a) and in_i128(int(a)):
                b = int(a)
            else:
                b = a
        ops.append(py('cmp', num(a), num(b)))
    for _ in range(150 * scale):
        xs = [rng.choice(CORE) if rng.random() < 0.5 else rand_num(rng)
              for _ in range(rng.randint(1, 6))]
        ops.append(py('minl', nums(xs)))
        ops.append(py('maxl', nums(xs)))
    ops.append(py('minl', []))
    ops.append(py('maxl', []))
    out += pack('pymath_cmp', ops)

    # libm through CPython's math module
    ops = []
    lvals = FLOATS + INTS + [rand_num(rng) for _ in range(150 * scale)] + [
        rng.uniform(-1.2, 1.2) for _ in range(100 * scale)]
    for x in lvals:
        for fn in ('sqrt', 'acos', 'sin', 'cos', 'atan'):
            ops.append(py(fn, num(x)))
    for a in CORE:
        for b in CORE:
            ops.append(py('atan2', num(a), num(b)))
            ops.append(py('mpow', num(a), num(b)))
    for _ in range(200 * scale):
        ops.append(py('atan2', num(rand_num(rng)), num(rand_num(rng))))
        a = rand_num(rng)
        b = rng.choice([2, 2.0, 0.5, -1, 3, rand_num(rng)])
        ops.append(py('mpow', num(a), num(b)))
    out += pack('pymath_libm', ops)

    # text: float(str), int(str, 16), str.strip(), readlines(), str(list)
    ops = []
    for s in FLOAT_STRS + [repr(rand_float(rng)) for _ in range(100 * scale)]:
        ops.append(py('float_str', s, unsupported=not s.isascii()))
    for s in INT_HEX_STRS:
        ops.append(py('int_hex', s, unsupported=hex_unsupported(s)))
    for s in strip_strings():
        ops.append(py('strip', s))
    for s in READLINES_STRS:
        ops.append(py('readlines', s))
    for _ in range(150 * scale):
        ops.append(py('list_repr', nums([rand_num(rng) for _ in range(rng.randint(0, 6))])))
    ops.append(py('list_repr', nums([0, 0.0, -0.0, NAN, INF, -INF, 1e16, 1e-5, 2 ** 70])))
    out += pack('pymath_text', ops)

    # the i2cdetect parser (I2C.scan)
    for k, outputs in enumerate(SCAN_OUTPUTS):
        cfg = {'scan_outputs': outputs}
        flagged = any(not o.isascii() for o in outputs)
        ops = [py('scan', unsupported=flagged) for _ in range(len(outputs) + 1)]
        out.append(scenario('pymath_scan_%d' % k, ops, cfg))
    out.append(scenario('pymath_scan_nopath', [py('scan'), py('scan')],
                        {'command_paths': [], 'scan_outputs': []}))
    return out


def hex_unsupported(s):
    """int(s, 16) is out of the Rust contract only for non-ASCII text (a
    Unicode digit needs the Unicode database, PLAN.md D6) and for a valid
    number outside the 64-bit range (D2); every ValueError is in it."""
    if not s.isascii():
        return True
    try:
        v = int(s, 16)
    except ValueError:
        return False
    return not -2 ** 63 <= v < 2 ** 63


FLOAT_STRS = [
    '0', '1', '-1', '+1', '1.5', '-1.5', ' 2.5 ', '\t3\n', '\r\n4.25\x0b\x0c', '1e3', '1E3',
    '1e+3', '1e-3', '1.e3', '.5', '-.5', '5.', '.', '', ' ', '-', '+', 'e3', '1e', '1e+',
    '1.2.3', '1..2', '--1', '+-1', '1 2', 'inf', '-inf', '+inf', 'INF', 'Infinity',
    '-infinity', 'iNfInItY', 'infinit', 'infinityy', 'inf ', ' -inf', 'nan', '-nan', 'NaN',
    'nan(1)', 'nanx', '+nan', '1e400', '-1e400', '1e-400', '4.9e-324',
    '2.4703282292062327e-324', '2.4703282292062328e-324', '1.7976931348623157e308',
    '1.7976931348623158e308', '1.7976931348623159e308', '0.1', '0.30000000000000004',
    '123456789012345678901234567890', '9007199254740993', '1_000', '1_000.5', '1__000',
    '_1', '1_', '1_.5', '1._5', '1e1_0', '1_e1', '0_0', '1_2_3.4_5e1_0', '0x10', '0b1', '0o7',
    '1j', '1,5', '1.5f', '\x001', '1\x00', '1\x00_2', '\x1c1.5', '1.5\x1f', '  -0.0  ', '-0',
    '+0.0', '00001.5000', '1e0000000000000000000001', '1e-0000000000000000000001',
    '1' * 400, '0.' + '0' * 400 + '1', '[1.0', '1.0]', ' [1, 2] ', "1'", '"1"', '\\1',
    '\u0663', '\u0661.\u0665', '\u0661\u0662', '\u00a01.5\u2003', '\u30001\u3000',
    '\u200b1', '\ufeff1', '\uff11', '1\u00a0', '\u00a0', '1\u2028',
    # DEL ends the text; underscores next to '.' or 'e'; correctly rounded
    # edges and huge exponents
    '\x7f', '1\x7f', '1_\x7f', '1\x1c', '1e_1', '1._5', '._5', '1_e1',
    '2.2250738585072011e-308', '2.4703282292062328e-324',
    '1.00000000000000011102230246251565404236316680908203125',
    '1.00000000000000011102230246251565404236316680908203126',
    '1e99999999999999999999', '-0e99999999999999999999', '1e-99999999999999999999',
]

INT_HEX_STRS = [
    '14', '0x14', '0X14', ' 14 ', '\t1a\n', '1A', 'ff', 'FF', 'g', '', ' ', '-', '+', '-5',
    '+f', '0x', '0x_1f', '0x__1', '_10', '1_0', '1__0', '10_', '--', 'UU', '0b1', '0o7',
    '1 2', '14,', '14\r', '\x0b14\x0c', 'x14', '0x14 ', ' 0x 14', '0x-1', '-0x1', '+0X_A',
    '7fffffffffffffff', '8000000000000000', '-8000000000000000', 'ffffffffffffffffff',
    '\u0663', '\u00a014', '14\u3000', '1\x00', '\x0014',
    # rejected however long they are; DEL ends the text, even before a
    # non-ASCII digit; the 64-bit edges
    'ffffffffffffffffffff_', 'ffffffffffffffffffffg', '-0x8000000000000000',
    '0x8000000000000000', '-0x8000000000000001', '\x7f', '1\x7f', '1\x7f\u0661',
    '1\x1c', '0x1_f', '0X_F', '-0x0', '00ff', '0_0', '0x_', '0X', '+_1',
]

READLINES_STRS = [
    '', 'a', 'a\n', 'a\nb', 'a\r\nb\r\n', 'a\rb\r', 'a\r\r\nb', '\r', '\n', '\r\n', '\n\r',
    '\r\r', 'a\x0bb\x0cc\x1cd\x1de\x1ef\x85g\u2028h\u2029i', 'x = 1\r\ny = 2\r\n\r\n',
    '# c\n\nname = [1, 2]\n\n', 'caf\u00e9\r\n\u00fc\rx', '\x00\n\x00',
]

SCAN_HEADER = '     0  1  2  3  4  5  6  7  8  9  a  b  c  d  e  f\n'


def scan_table(present):
    """An `i2cdetect -y 1` table with the given addresses present."""
    rows = []
    for row in range(0, 0x80, 0x10):
        cells = []
        for a in range(row, row + 0x10):
            if a < 0x03 or a > 0x77:
                cells.append('  ')
            elif a in present:
                cells.append(present[a])
            else:
                cells.append('--')
        rows.append('%02x: %s \n' % (row, ' '.join(cells)))
    return SCAN_HEADER + ''.join(rows)


SCAN_OUTPUTS = [
    [scan_table({0x14: '14'})],
    [scan_table({})],
    [scan_table({0x15: '15'})],
    [scan_table({0x16: '16', 0x15: '15'})],
    [scan_table({0x14: 'UU', 0x15: '15'})],
    [scan_table({0x14: 'UU', 0x15: 'UU', 0x16: 'UU'})],
    [scan_table({0x48: '48', 0x14: '14', 0x77: '77'})],
    [''],
    [SCAN_HEADER],
    ['no colon here\n10: 14\n'],
    ['header\n10: 14 15\n20 21 22\n'],
    ['header\n10: 14 : 15\n'],
    ['header\n10: 14  15   16\n'],
    ['header\n10: 0x14 1_4 g1 -1 +1 0X15\n'],
    ['header\r\n10: 14\r\n20: 16 \r\n'],
    ['10: 14\n'],
    ['header\n:14\n:\n::\n10:\n'],
    ['header\n10: \u0661\u0664\n'],
    [scan_table({0x15: '15'}), scan_table({}), scan_table({0x16: '16'})],
]


def strip_strings():
    ws = [chr(c) for c in range(0x110000) if chr(c).isspace()]
    out = ['', 'a', ' a ', 'a b', '   ', 'x' + ''.join(ws) + 'y', ''.join(ws) + 'a' + ''.join(ws)]
    for c in ws:
        out.append(c + 'a' + c)
        out.append(c)
    for c in list(range(0x00, 0x100)) + [0x180e, 0x200b, 0x200c, 0x2060, 0xfeff, 0x2fff,
                                         0x3001, 0x1680 - 1, 0x1680 + 1, 0x205e, 0x2030]:
        out.append(chr(c) + 'a' + chr(c))
    return out


# ------------------------------------------------------ section 2: kinematics


def rand_coord(rng):
    k = rng.random()
    if k < 0.35:
        return rng.randint(-200, 200)
    if k < 0.7:
        return round(rng.uniform(-200, 200), rng.randint(0, 6))
    if k < 0.82:
        return rng.uniform(-35, 35)
    if k < 0.9:
        return rng.choice([0, 0.0, -0.0, 33, 159, 160, 1e-200, 1e-300, 5e-324, 91.58])
    if k < 0.95:
        return rng.choice([NAN, INF, -INF])
    return rng.choice([1e100, 1e154, 1e155, 1e200, -1e200, 1e308, 2 ** 60, -(2 ** 60), 2 ** 62])


def rand_angle(rng):
    k = rng.random()
    if k < 0.3:
        return rng.randint(-200, 200)
    if k < 0.8:
        return round(rng.uniform(-200, 200), rng.randint(0, 6))
    if k < 0.9:
        return rng.choice([-90, 90, -10, 60, -60, 0, -0.0, 90.0, -90.0, 89.99999999999999])
    return rng.choice([NAN, INF, -INF, 1e300, -1e300, 1e16, 2 ** 53])


SPECIAL_COORDS = [
    [0, 0, 0], [0.0, 0.0, 0.0], [-0.0, 0, 0], [33, 0, 0], [0, 33, 0], [0, 0, 33], [159, 0, 0],
    [159.00000000000003, 0, 0], [158.99999999999997, 0, 0], [60, 0, -30], [45, 45, -50],
    [45, 0, -50], [70, 0, -30], [45, 90, -30], [0, 120, 60], [0, 130, -40], [70, 0, -76],
    [45, 45, -17.5], [45, 45, -27.500000000000004], [1e-320, 0, 0], [NAN, 0, 0], [0, NAN, 0],
    [0, 0, NAN], [INF, 0, 0], [0, -INF, 0], [INF, INF, INF], [1e155, 0, 0], [0, 0, -1e200],
    [2 ** 62, 2 ** 62, 2 ** 61], [-(2 ** 62), 1, 1], [63, 0, 0], [33 + 30, 0, 0],
    [33 + 91.58, 0, 0], [33 + 91.59, 0, 0], [33, 0, -30], [33, 0, -91.58], [33, 0, -91.5800001],
]

SPECIAL_ANGLES = [
    [0, 0, 0], [90, 90, 60], [-90, -10, -60], [90.0, -10.0, 0], [-90, 90, 0], [45, 45, 45],
    [NAN, 0, 0], [0, NAN, 0], [0, 0, NAN], [INF, 0, 0], [0, INF, 0], [0, 0, -INF],
    [1e300, 0, 0], [0, 1e300, 0], [0, 0, 1e300], [-0.0, -0.0, -0.0], [270, 0, 0], [-270, 0, 0],
]


@suite
def suite_kinematics(scale):
    rng = random.Random(2002)
    out = []
    n_batches = 4 * scale
    for b in range(n_batches):
        ops = [new()]
        if b == 0:
            for c in SPECIAL_COORDS:
                ops.append(call('coord2polar', coord=nums(c)))
            for a in SPECIAL_ANGLES:
                ops.append(call('polar2coord', angles=nums(a)))
                ops.append(call('limit_angle', angles=nums(a)))
        for _ in range(200):
            k = rng.random()
            if k < 0.45:
                ops.append(call('coord2polar', coord=nums([rand_coord(rng) for _ in range(3)])))
            elif k < 0.75:
                ops.append(call('polar2coord', angles=nums([rand_angle(rng) for _ in range(3)])))
            elif k < 0.85:
                lo, hi, x = (rng.choice([rand_angle(rng), -90, 90, -10, 60]) for _ in range(3))
                ops.append(call('limit', min=num(lo), max=num(hi), x=num(x)))
            else:
                ops.append(call('limit_angle', angles=nums([rand_angle(rng) for _ in range(3)])))
        ops.append(snap())
        out.append(scenario('kinematics_%d' % b, ops))
    # every leg of every gait frame (default MoveList states) through IK
    ops = [new()]
    for name in GAIT_PROPS:
        ops.append(call('move_list_get', name=name))
    out.append(scenario('kinematics_gait_frames', ops))
    return out


# ------------------------------------------------------------ section 3: gaits

Z_VALUES = [-30, -50, -50.0, -30.0, -40, 0, 12.5, NAN]
SP_VALUES = [0, 1, 2, -1, 0.0, 1.0, NAN]
RS_VALUES = [0, 1, 0.0, 2, NAN]
ANGLE_VALUES = [30, 0, 45, -30, 90, 15.5, 1e300, NAN, INF]


@suite
def suite_gaits(scale):
    rng = random.Random(3003)
    out = []
    for name in GAIT_PROPS:
        combos = 6 if name == 'dance' else 24 * scale
        ops = [new(), ml_state(), call('move_list_get', name=name), ml_state()]
        for _ in range(combos):
            ops.append(ml_set('z_current', rng.choice(Z_VALUES)))
            ops.append(ml_set('stand_position', rng.choice(SP_VALUES)))
            ops.append(ml_set('ready_state', rng.choice(RS_VALUES)))
            ops.append(ml_set('angle', rng.choice(ANGLE_VALUES)))
            ops.append(call('move_list_get', name=name))
            ops.append(ml_state())
        out.append(scenario('gaits_%s' % name, ops))
    # gait names with spaces, and back-to-back gaits sharing MoveList state
    ops = [new()]
    for name in ACTIONS + ['dance', 'sit', 'stand']:
        ops.append(call('move_list_get', name=name))
        ops.append(ml_state())
    out.append(scenario('gaits_sequence', ops))
    # MoveList helpers
    ops = [new()]
    for a in [30, 0, -30, 45.5, 90, 180, -180, 1e300, 2 ** 53 + 1, NAN, INF, -INF] + [
            round(rng.uniform(-360, 360), 3) for _ in range(30)]:
        ops.append(call('move_list_call', fn='turn_angle_coord', args=nums([a])))
        ops.append(call('move_list_call', fn='rotate_body_absolute_x', args=nums([a])))
        ops.append(call('move_list_call', fn='rotate_body_absolute_y', args=nums([a])))
        ops.append(call('move_list_call', fn='to_rad', args=nums([a])))
    for _ in range(40):
        ops.append(call('move_list_call', fn='move_body_absolute',
                        args=nums([rand_coord(rng) for _ in range(3)])))
    for z in Z_VALUES:
        ops.append(ml_set('z_current', z))
        ops.append(call('move_list_call', fn='is_sit'))
        ops.append(call('move_list_call', fn='is_stand'))
    out.append(scenario('gaits_helpers', ops))
    return out


# ------------------------------------------- action names (PLAN.md D3)


def name_supported(name):
    """True if the Rust port must handle `name` exactly: a gait, or a plain
    ASCII name that MoveList.__getitem__ answers with the standard
    AttributeError. Worked out by evaluating it like __getitem__ does."""
    from py_oracle import pc  # the reference picrawler module
    key = name.replace(' ', '_')
    if key in GAIT_PROPS:
        return True
    if not key.isascii():
        return False
    ml = pc.Picrawler.MoveList()
    try:
        eval('ml.%s' % key, {'ml': ml})  # noqa: S307 - fixed, benign names
    except AttributeError as e:
        return str(e) == "'MoveList' object has no attribute '%s'" % key
    except BaseException:  # noqa: BLE001 - SyntaxError and friends
        return False
    return False


NAMES = ACTIONS + GAIT_PROPS + [
    'nope', 'Forward', 'FORWARD', 'forward_', '_forward', ' forward', 'forward ',
    'turn  left', 'turn_left_', 'my action', 'my_action', 'x', '_', '__', '___x', 'match',
    'case', 'type', 'print', 'self', 'math', 'os', 'dict', 'MoveList', 'Picrawler',
    'z_current', 'angle', 'ready_state', 'stand_position', 'recovery_step', 'is_sit',
    'is_stand', 'keys', 'items', 'get', 'copy', 'clear', 'pop', 'update', 'values',
    'setdefault', 'fromkeys', 'popitem', 'TEMP_A', 'TURN_X1', 'X_DEFAULT', 'LENGTH_SIDE',
    '__class__', '__dict__', '__len__', '__init__', '__doc__', '__module__', '__weakref__',
    '__qualname__', '__name__', '__mro__', '__annotations__', '__slots__', '__debug__',
    '__getattr__', '__foo__', '__firstlineno__', '__static_attributes__',
    'turn_angle_coord', 'rotate_body_absolute_x', 'move_body_absolute', 'to_rad',
    'check_stand', 'normal_action', 'None', 'True', 'False', 'if', 'class', 'lambda', 'not',
    'and', 'in', 'is', 'or', 'def', 'pass', 'async', 'await', '', ' ', '1', '1abc', '0x1',
    'a.b', 'a-b', 'a+b', 'a b c', 'forward[0]', 'forward.copy', 'sit.pop', 'nope.x', 'x:y',
    '#', "'", '"', '\\', 'a\nb', 'a\tb', '(sit)', 'sit,', 'f\u00f6rward',
    '\uff46\uff4f\uff52\uff57\uff41\uff52\uff44', 'forw\u00e4rd', '\u00df', '\ufb01', '\u00e9',
]


@suite
def suite_names(scale):
    out = []
    supported = [n for n in NAMES if name_supported(n)]
    unsupported = [n for n in NAMES if not name_supported(n)]
    # supported names: every gait and plain unknown name, back to back
    ops = [new()]
    for n in supported:
        ops.append(do_action(n, 1, 100))
        ops.append(ml_state())
    ops.append(snap())
    out.append(scenario('names_do_action', ops))
    ops = [new()]
    for n in supported:
        ops.append(call('move_list_get', name=n))
        ops.append(ml_state())
    out.append(scenario('names_move_list_get', ops))
    # supported names as custom actions
    ops = [new()]
    for n in supported:
        ops.append(call('add_action', name=n, actions=[step_frame(frame(
            [60, 0, -30], [45, 45, -50], [45, 45, -50], [60, 0, -30]))]))
        ops.append(do_action(n, 1, 100))
    ops.append(snap())
    out.append(scenario('names_custom', ops))
    # every other name alone: Rust answers Unsupported, Python whatever it does
    for k, n in enumerate(unsupported):
        out.append(scenario('names_unsupported_action_%d' % k,
                            [new(), do_action(n, 1, 100, unsupported=True), snap()]))
        get = call('move_list_get', name=n)
        get['unsupported'] = True
        out.append(scenario('names_unsupported_get_%d' % k, [new(), get, ml_state()]))
    return out


# ---------------------------------------------------- section 4: controller

LEG_STAND = [[45, 45, -50], [45, 0, -50], [45, 0, -50], [45, 45, -50]]
LEG_ODD = [[60, 0, -30], [80.5, 20, -10], [40, -20, -50], [50, 50, -33]]


@suite
def suite_controller(scale):
    out = []
    # a tour of every action at full speed
    ops = [new(), snap()]
    for name in ACTIONS + ['dance', 'push up', 'sit', 'forward', 'wave', 'stand', 'look up']:
        ops.append(do_action(name, 1, 100))
        if name in ('forward', 'dance', 'sit'):
            ops.append(snap())
    ops.append(snap())
    out.append(scenario('controller_tour', ops))

    # speeds (speed only reaches servo_move)
    for k, speed in enumerate([0, 1, 37.5, 50, 99.9, 150, -10, NAN, INF, -INF, -0.0, 2 ** 53]):
        ops = [new(), do_action('stand', 1, speed), do_action('forward', 1, speed),
               do_action('turn left', 1, speed), snap()]
        out.append(scenario('controller_speed_%d' % k, ops))

    # step counts, unknown names, stand_position values
    ops = [new()]
    for name, step in [('forward', 0), ('forward', -1), ('forward', 2), ('turn right', 3),
                       ('backward', 2), ('wave', 2), ('nope', 0), ('nope', 3), ('nope', -2),
                       ('my action', 0), ('turn left angle', 2), ('turn_left', 2),
                       ('turn right angle', 1), ('look left', 2), ('push_up', 1)]:
        ops.append(do_action(name, step, 100))
        ops.append(ml_state())
    ops.append(do_action('my action', 1, 100))
    ops.append(snap())
    out.append(scenario('controller_steps', ops))
    for k, sp in enumerate([1, 2, -1, 5, -6]):
        ops = [new(), set_stand_position(sp), do_action('forward', 1, 100), ml_state(),
               do_action('turn left', 2, 100), ml_state(), do_action('push up', 1, 100),
               do_action('look right', 1, 100), snap()]
        out.append(scenario('controller_stand_position_%d' % k, ops))

    # do_step with names, frames and other values
    ops = [new()]
    for item in [step_name('stand'), step_name('sit'), step_name('nope'), step_name('Stand'),
                 STEP_OTHER, step_frame(frame(*LEG_STAND)), step_frame(frame(*LEG_ODD)),
                 step_frame(frame([45, 45, -50.5], [45.25, 0, -50], [45, 0, -49.75],
                                  [45, 45, -50]))]:
        ops.append(do_step(item, 100))
        ops.append(do_step(item, 100, israise=True))
    ops.append(snap())
    # out-of-range legs: clamped, or ValueError with israise
    far = step_frame(frame([-50, 50, -50], [0, -100, -50], [200, 200, 200], [45, 45, -50]))
    ops += [do_step(far, 100, israise=True), snap(), do_step(far, 100), snap()]
    out.append(scenario('controller_do_step', ops))

    # frames with other than 4 legs
    ops = [new(), do_step(step_frame(frame([45, 45, -50], [45, 0, -50])), 100), snap(),
           do_step(step_frame(frame(*(LEG_STAND + [[50, 50, -33]]))), 100), snap(),
           do_step(step_frame([]), 100), snap(),
           call('cali_helper_web', leg=1, pos='up', enter=0),
           call('do_single_leg', leg=0, coord=None, speed=num(100)),
           call('current_step_all_leg_value'), do_action('sit', 1, 100), snap()]
    out.append(scenario('controller_odd_frames', ops))
    ops = [new(), do_step(step_frame(frame([-50, 50, -50], [45, 0, -50])), 100), snap(),
           do_step(step_frame(frame([-50, 50, -50])), 100, israise=True), snap()]
    out.append(scenario('controller_odd_frames_clamped', ops))

    # set_angle directly
    ops = [new()]
    for angles in [
        [[0, 0, 0]] * 4,
        [[10, 20, 30], [-10, 45, -45], [90, -10, 60], [-90, 90, -60]],
        [[91, 0, 0], [0, -11, 0], [0, 0, 61], [0, 0, -61]],
        [[NAN, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0]],
        [[0, 0, 0], [0, NAN, 0], [0, 0, 0], [0, 0, 0]],
        [[INF, -INF, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0]],
        [[0, 0, 0], [0, 0, 0]],
        [[95, 0, 0], [0, 0, 0]],
        [[0, 0, 0]] * 5,
        [[0.5, 1.25, -2.75]] * 4,
        [[89.99999999999999, -9.999999999999998, 59.99999999999999]] * 4,
    ]:
        ops.append(call('set_angle', angles=[nums(a) for a in angles], speed=num(100)))
        ops.append(call('set_angle', angles=[nums(a) for a in angles], speed=num(100),
                        israise=True))
        ops.append(call('current_step_all_leg_value'))
    ops.append(snap())
    out.append(scenario('controller_set_angle', ops))

    # custom actions
    hop = [step_frame(frame(*LEG_ODD)), step_name('stand'), step_frame(frame(*LEG_STAND))]
    ops = [new(),
           call('add_action', name='hop', actions=hop), do_action('hop', 2, 100), snap(),
           call('add_action', name='hop', actions=None), do_action('hop', 1, 100),
           call('add_action', name='wave', actions=hop), do_action('wave', 1, 100),
           do_action('my action', 1, 100),
           call('add_action', name='my action', actions=[step_name('sit')]),
           do_action('my action', 1, 100),
           call('add_action', name='bad', actions=[STEP_OTHER, step_name('nope')]),
           do_action('bad', 2, 100),
           call('add_action', name='empty', actions=[]), do_action('empty', 3, 100),
           call('add_action', name='turn left', actions=hop), do_action('turn left', 1, 100),
           call('add_action', name='x y', actions=hop[:1]), do_action('x y', 1, 100),
           do_action('x_y', 1, 100), do_action('hop', 0, 100), snap()]
    out.append(scenario('controller_custom', ops))

    # aliasing between caller lists, current_coord, custom actions and the
    # mutable default arguments (PLAN.md Q6-Q8)
    ops = [new(),
           let_leg('a', [50, 50, -33]),
           let_frame('f', [var('a'), nums([45, 0, -50]), nums([45, 0, -50]), var('a')]),
           call('add_action', name='alias', actions=[step_frame(var('f'))]),
           do_step(step_frame(var('f')), 100), snap(),
           call('cali_helper_web', leg=1, pos='up', enter=0), snap(),
           setitem(var('f', 1), 2, -45), do_action('alias', 1, 100), snap(),
           call('do_single_leg', leg=2, coord=None, speed=num(100)), snap(),
           call('cali_helper_web', leg=3, pos='high', enter=0), snap(),
           call('do_single_leg', leg=0, coord=None, speed=num(100)),
           call('do_single_leg', leg=1, coord=var('a'), speed=num(100)),
           setitem(var('a'), 0, 55.5), call('cali_helper_web', leg=2, pos='left', enter=1),
           snap()]
    out.append(scenario('controller_aliasing', ops))

    # current_step_* views
    ops = [new(), do_action('stand', 1, 100),
           call('current_step_leg_value', leg=0, bind='l0'), setitem(var('l0'), 0, 99),
           call('current_step_leg_value', leg=-1), call('current_step_leg_value', leg=4),
           call('current_step_leg_value', leg=-5),
           call('current_step_all_leg_value', bind='cur'), setitem(var('cur', 1), 1, 7.5),
           snap(), call('current_step_all_leg_angle', bind='ang'), setitem(var('ang'), 0, 1.5),
           snap(), call('reset', list=var('ang')), setitem(var('ang'), 3, -4), snap(),
           call('servo_move', targets=nums([0] * 12), speed=num(100)), snap()]
    out.append(scenario('controller_current_step', ops))

    # mix_step
    ops = [new(),
           let_frame('base', [nums(l) for l in LEG_STAND]),
           call('mix_step', basic=var('base'), leg=1, coord=None, bind='m1'),
           call('mix_step', basic=var('m1'), leg=3, coord=nums([60, 10, -40]), bind='m2'),
           setitem(var('m2', 1), 0, 47), snap(),
           do_step(step_frame(var('m2')), 100),
           call('mix_step', basic=var('base'), leg=4, coord=None),
           call('mix_step', basic=var('base'), leg=-1, coord=None, bind='m3'),
           call('mix_step', basic=var('base'), leg=-5, coord=None),
           call('mix_step', basic=[nums([1, 2, 3])], leg=0, coord=None),
           snap()]
    out.append(scenario('controller_mix_step', ops))

    # do_single_leg
    ops = [new(), do_action('stand', 1, 100)]
    for leg in [0, 1, 2, 3, -1, -4, 4, -5]:
        ops.append(call('do_single_leg', leg=leg, coord=nums([60, 10, -40]), speed=num(100)))
    ops += [call('do_single_leg', leg=2, coord=None, speed=None),
            call('do_single_leg', leg=1, coord=None, speed=num(100)), snap()]
    out.append(scenario('controller_single_leg', ops))

    # cali_helper_web: every leg and direction, both enter values
    ops = [new()]
    for leg in [1, 2, 3, 4, 0, -3, 5, -4]:
        for pos in CALI_POS:
            ops.append(call('cali_helper_web', leg=leg, pos=pos, enter=0))
        ops.append(call('cali_helper_web', leg=leg, pos='up', enter=1))
        ops.append(snap())
    for _ in range(30):  # walk one leg into the clamps
        ops.append(call('cali_helper_web', leg=2, pos='low', enter=0))
    ops.append(snap())
    out.append(scenario('controller_cali', ops))
    # every side of the clamp box (x 40..80, y -20..20, z -50..-10), from
    # outside it, on it (int and float), and walking across it
    ops = [new()]
    for legs in ([[90, 30, -5], [30, -30, -60], [80.0, 20.0, -10.0], [40.0, -20.0, -50.0]],
                 [[80, 20, -10], [40, -20, -50], [79.9, 19.9, -10.1], [40.1, -19.9, -49.9]],
                 [[80.5, -20.5, -9.5], [39.5, 20.5, -50.5], [NAN, 0, -30], [60, 0, NAN]]):
        ops.append(do_step(step_frame(frame(*legs)), 100))
        ops.append(call('cali_helper_web', leg=1, pos='nope', enter=0))
        ops.append(call('current_step_all_leg_value'))
    for leg, pos in [(1, 'left'), (1, 'right'), (2, 'up'), (2, 'down'), (3, 'high'),
                     (3, 'low'), (4, 'right'), (4, 'up')]:
        ops.append(do_step(step_frame(frame([79.9, 19.9, -10.1], [40.1, -19.9, -49.9],
                                            [79.9, -19.9, -10.1], [40.1, 19.9, -49.9])), 100))
        for _ in range(3):
            ops.append(call('cali_helper_web', leg=leg, pos=pos, enter=0))
        ops.append(call('current_step_all_leg_value'))
    ops.append(snap())
    out.append(scenario('controller_cali_box', ops))
    return out


# ------------------------------------------ sections 5 and 6: robot, HAT


def offsets_scenarios():
    twelve = '[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, -1.0, -2.0, -3.0, -4.0, -5.0, -6.0]'
    ints = '[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]'
    contents = [
        ('plain', HEADER + offsets_line(twelve), False),
        ('no_header', offsets_line(twelve), False),
        ('ints', HEADER + offsets_line(ints), False),
        ('spaces', HEADER + '%s=[ 1 ,2,3 , 4,5,6,7,8,9,10,11,12 ]\n\n' % OFFSET_NAME, False),
        ('no_brackets', HEADER + offsets_line('1,2,3,4,5,6,7,8,9,10,11,12'), False),
        ('thirteen', HEADER + offsets_line('[1,2,3,4,5,6,7,8,9,10,11,12,13]'), False),
        ('eleven', HEADER + offsets_line('[1,2,3,4,5,6,7,8,9,10,11]'), False),
        ('empty_list', HEADER + offsets_line('[]'), False),
        ('empty_value', HEADER + '%s =\n\n' % OFFSET_NAME, False),
        ('specials', HEADER + offsets_line(
            '[nan, inf, -inf, -0, 1e3, 1_0, +5, .5, 5., -.5, 1E-2, 0.1]'), False),
        ('finite_specials', HEADER + offsets_line(
            '[-0, 1e1, 1_0, +5, .5, 5., -.5, 1E-2, 0.1, 19.999999999999996, -20, 2.5]'), False),
        ('hex', HEADER + offsets_line('[0x10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]'), False),
        ('word', HEADER + offsets_line('[one, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]'), False),
        ('last_line', HEADER + '%s = %s' % (OFFSET_NAME, twelve), False),
        ('last_line_nl', HEADER + '%s = %s\n' % (OFFSET_NAME, twelve), False),
        ('crlf', HEADER.replace('\n', '\r\n') + offsets_line(twelve).replace('\n', '\r\n'),
         False),
        ('cr', HEADER.replace('\n', '\r') + offsets_line(twelve).replace('\n', '\r'), False),
        ('duplicates', HEADER + offsets_line(ints) + offsets_line(twelve), False),
        ('comment', HEADER + '#' + offsets_line(ints), False),
        ('no_equals', HEADER + OFFSET_NAME + '\n\n', False),
        ('no_equals_then_value', HEADER + OFFSET_NAME + '\n' + offsets_line(ints), False),
        ('value_then_no_equals', HEADER + offsets_line(ints) + OFFSET_NAME + '\n\n', False),
        ('two_equals', HEADER + offsets_line(ints + ' = 5'), False),
        ('other_name', HEADER + 'other_servo_offset_list = %s\n\n' % ints, False),
        ('padded_name', HEADER + '  %s   =   %s  \n\n' % (OFFSET_NAME, ints), False),
        ('tabs', HEADER + '%s =\t[1,\t2, 3, 4, 5, 6, 7, 8, 9, 10, 11,\t12]\t\n\n' % OFFSET_NAME,
         False),
        ('unicode_space', HEADER + offsets_line(
            '[\u00a01, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12\u3000]'), False),
        ('unicode_other', '# caf\u00e9 \u2603\n' + offsets_line(ints), False),
        ('unicode_digit', HEADER + offsets_line(
            '[\u0661, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]'), True),
        ('empty_file', '', False),
        ('header_only', HEADER, False),
        ('blank_lines', '\n\n\n', False),
        ('nul', HEADER + offsets_line('[1\x00, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]'), False),
    ]
    out = []
    for key, text, flagged in contents:
        cfg = {'files': [dir_entry('home/pi/.config'), file_entry(OFFSET_FILE, text=text)]}
        out.append(scenario('robot_offsets_%s' % key, [new(unsupported=flagged), snap()], cfg))
    # not valid UTF-8 (fileDB.get falls back to the default)
    cfg = {'files': [dir_entry('home/pi/.config'),
                     file_entry(OFFSET_FILE, hexdata=(HEADER.encode() + b'\xff\xfe\n'
                                                      + offsets_line('[1]*12').encode()).hex())]}
    out.append(scenario('robot_offsets_not_utf8', [new(), snap()], cfg))
    return out


def layout_scenarios():
    cases = [
        ('fresh', [], OFFSET_FILE),
        ('nested', [], 'a/b/c/.picrawler.config'),
        ('dot_dir', [], 'a/./b.config'),
        ('dotdot_dir', [], 'a/../b.config'),
        ('existing_dir', [dir_entry('cfg')], 'cfg/.picrawler.config'),
        ('path_is_dir', [dir_entry('cfg/.picrawler.config')], 'cfg/.picrawler.config'),
        ('parent_is_file', [file_entry('cfg', text='x')], 'cfg/.picrawler.config'),
        ('symlink_file', [dir_entry('cfg'), file_entry('cfg/real', text=offsets_line(
            '[1,2,3,4,5,6,7,8,9,10,11,12]') + '\n'), symlink_entry('cfg/link', 'real')],
         'cfg/link'),
        ('dangling_symlink', [dir_entry('cfg'), symlink_entry('cfg/link', 'made')], 'cfg/link'),
        ('dangling_symlink_no_dir', [dir_entry('cfg'), symlink_entry('cfg/link', 'no/made')],
         'cfg/link'),
        ('symlink_loop', [dir_entry('cfg'), symlink_entry('cfg/loop', 'loop')], 'cfg/loop'),
        ('symlink_dir', [dir_entry('real'), symlink_entry('cfg', 'real')],
         'cfg/.picrawler.config'),
        ('spaces', [], 'my dir/a b.config'),
        ('trailing_slash', [], 'cfg/sub/'),
        ('quote', [], "it's/x.config"),
    ]
    out = []
    for key, files, path in cases:
        cfg = {'files': files} if files else None
        out.append(scenario('robot_layout_%s' % key, [new(offset_file=path), snap(),
                                                       new(offset_file=path), snap()], cfg))
    return out


def construction_scenarios():
    out = []
    for key, kw in [
        ('init_ints', {'init_angles': [5, -5, 10, -10, 15, -15, 20, -20, 25, -25, 30, -30]}),
        ('init_floats', {'init_angles': [0.5, -1.25, 89.75, -90.5, 100, -1000, 0, 0, 0, 0, 0,
                                         45.000001]}),
        ('init_nan', {'init_angles': [0, 0, 0, NAN, 0, 0, 0, 0, 0, 0, 0, 0]}),
        ('init_inf', {'init_angles': [INF, -INF] + [0] * 10}),
        ('init_short', {'init_angles': [0] * 11}),
        ('init_long', {'init_angles': [0] * 13}),
        ('init_empty', {'init_angles': []}),
        ('pins_reversed', {'pin_list': list(range(11, -1, -1))}),
        ('pins_high', {'pin_list': [16, 17, 18, 19, 12, 13, 14, 15, 0, 4, 8, 19]}),
        ('pins_20', {'pin_list': [0, 1, 2, 20, 4, 5, 6, 7, 8, 9, 10, 11]}),
        ('pins_negative', {'pin_list': [-1] + list(range(1, 12))}),
        ('pins_four', {'pin_list': [0, 1, 2, 3]}),
        ('pins_four_init', {'pin_list': [0, 1, 2, 3], 'init_angles': [1, 2, 3, 4]}),
        ('pins_none', {'pin_list': []}),
        ('pins_dup', {'pin_list': [5] * 12}),
    ]:
        ops = [new(**kw), snap(), do_action('stand', 1, 100), snap()]
        out.append(scenario('robot_new_%s' % key, ops))
    # the four-pin robot keeps working through servo_move
    cfg = {'files': [dir_entry('home/pi/.config'), file_entry(
        OFFSET_FILE, text=offsets_line('[1, 2, 3, 4]'))]}
    out.append(scenario('robot_new_pins_four_offsets', [
        new(pin_list=[0, 1, 2, 3]), snap(), do_action('forward', 1, 100), snap()], cfg))
    return out


def hat_scenarios():
    out = []
    configs = [
        ('no_gpio_tool', {'which_found': []}),
        ('raspi_gpio', {'which_found': ['raspi-gpio']}),
        ('both_gpio_tools', {'which_found': ['raspi-gpio', 'pinctrl']}),
        ('no_i2cdetect_path', {'command_paths': []}),
        ('other_i2cdetect_path', {'command_paths': [['i2cdetect', '/opt/bin/i2cdetect']]}),
        ('no_scan_output', {'scan_outputs': []}),
        ('hat_absent', {'scan_outputs': [scan_table({})]}),
        ('hat_at_15', {'scan_outputs': [scan_table({0x15: '15'})]}),
        ('hat_at_16', {'scan_outputs': [scan_table({0x16: '16'})]}),
        ('hat_uu', {'scan_outputs': [scan_table({0x14: 'UU', 0x16: '16'})]}),
        ('hat_moves', {'scan_outputs': [scan_table({0x14: '14'}), scan_table({0x15: '15'}),
                                        scan_table({}), scan_table({0x16: '16'})] * 3}),
        ('open_fails_first', {'fail_opens': [0]}),
        ('open_fails_sixth', {'fail_opens': [5]}),
        ('write_fails_once', {'fail_writes': [0]}),
        ('write_fails_5', {'fail_writes': [0, 1, 2, 3, 4]}),
        ('write_fails_6', {'fail_writes': [0, 1, 2, 3, 4, 5]}),
        ('write_fails_10', {'fail_writes': list(range(10, 20))}),
        ('write_fails_many', {'fail_writes': list(range(40, 140, 3))}),
        ('user_root', {'user': 'root'}),
        ('user_space', {'user': 'a b'}),
        ('clock', {'time0': num(1.7e9)}),
    ]
    for key, cfg in configs:
        if 'time0' in cfg:
            cfg = dict(cfg)
        ops = [new(), snap(), do_action('stand', 1, 100), snap()]
        out.append(scenario('hat_%s' % key, ops, cfg))
    rng = random.Random(6006)
    for k in range(4):
        fails = sorted(rng.sample(range(0, 400), 60))
        cfg = {'fail_writes': fails}
        ops = [new(), do_action('stand', 1, 100), do_action('forward', 1, 100), snap()]
        out.append(scenario('hat_write_faults_%d' % k, ops, cfg))
    return out


def robot_method_scenarios():
    out = []
    t1 = [10, -10, 20, -20, 30, -30, 40, -40, 45, -45, 5, -5]
    for k, bpm in enumerate([None, 0, 0.0, 60, 120.5, 600, 10000, -60, NAN, INF, 1e9, -0.0]):
        ops = [new(), call('servo_move', targets=nums(t1), speed=num(100), bpm=(
            None if bpm is None else num(bpm))), snap(),
            call('servo_move', targets=nums([v + 1 for v in t1]), speed=num(100), bpm=(
                None if bpm is None else num(bpm))), snap()]
        out.append(scenario('robot_servo_move_bpm_%d' % k, ops))
    targets = [
        [0] * 12, [0.0] * 12, t1, [v * 1.5 for v in t1], [300] * 12, [-300.5] * 12,
        [NAN] + [10] * 11, [10] * 11 + [NAN], [10, 20, NAN] + [0] * 9, [INF] + [0] * 11,
        [0] * 11 + [-INF], [1e-9] * 12, [0.4] * 12, [4.99] * 12, [5] * 12, [2 ** 53] + [0] * 11,
        [0] * 11, [0] * 13,
    ]
    ops = [new()]
    for t in targets:
        if len(t) and isinstance(t[0], int) and t[0] == 2 ** 53:
            continue  # would loop for hours in Python
        ops.append(call('servo_move', targets=nums(t), speed=num(100)))
        ops.append(call('current_step_all_leg_angle'))
    ops.append(snap())
    out.append(scenario('robot_servo_move_targets', ops))

    angle_lists = [
        [0] * 12, t1, [91, -91, 90.0, -90.0, 89.5, -89.5, 0.0, -0.0, 1e-300, 45.0001, 300, -300],
        [NAN] * 12, [0] * 5 + [NAN] + [0] * 6, [INF, -INF] * 6, [0] * 11, [0] * 13,
        [round(-90 + 180 * k / 11, 3) for k in range(12)],
    ]
    ops = [new()]
    for a in angle_lists:
        ops.append(call('servo_write_all', angles=nums(a)))
        ops.append(call('servo_write_raw', angles=nums(a)))
    ops.append(snap())
    out.append(scenario('robot_servo_write', ops))

    offsets = [
        [0] * 12, [25, -25, 2.5, -0.0, 19.99, 20, 20.0, -20.5, 3, 4, -19.999999999999996, 1e-9],
        [NAN, INF, -INF] + [0] * 9, [1, 2], [], [1.5] * 13, [-20] * 12,
    ]
    for k, offs in enumerate(offsets):
        ops = [new(), call('set_offset', offsets=nums(offs)), snap(),
               call('servo_write_all', angles=nums([0] * 12)), do_action('stand', 1, 100),
               new(), snap()]
        out.append(scenario('robot_set_offset_%d' % k, ops))
    ops = [new(), call('set_offset', offsets=nums([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])),
           call('set_offset', offsets=nums([-1, -2, -3, -4, -5, -6, -7, -8, -9, -10, -11, -12])),
           fs('write', OFFSET_FILE, HEADER + offsets_line('[1]') + 'tail = 1\n\n'),
           call('set_offset', offsets=nums([0.5] * 12)), snap(), new(), snap()]
    out.append(scenario('robot_set_offset_rewrite', ops))

    ops = [new(), do_action('stand', 1, 100), call('calibration'), snap(),
           do_action('forward', 1, 100), snap(), call('reset'), snap(),
           call('reset', list=nums([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])), snap(),
           let_nums('pos', [0.5] * 12), call('reset', list=var('pos')),
           setitem(var('pos'), 0, 33), snap(), call('servo_move', targets=nums([0] * 12),
                                                    speed=num(100)), snap(),
           call('soft_reset'), call('reset', list=nums([0] * 5)), snap(),
           call('calibration'), call('soft_reset'), snap()]
    out.append(scenario('robot_calibration_reset', ops))
    return out


@suite
def suite_robot(scale):
    return (offsets_scenarios() + layout_scenarios() + construction_scenarios()
            + robot_method_scenarios())


@suite
def suite_hat(scale):
    return hat_scenarios()


# --------------------------------------------------- section 5: fileDB


def fdb_new(path, unsupported=False):
    op = {'op': 'filedb_new', 'path': path}
    if unsupported:
        op['unsupported'] = True
    return op


def fdb_get(name, default='DEF'):
    return {'op': 'filedb_get', 'name': name, 'default': default}


def fdb_set(name, value, unsupported=False):
    op = {'op': 'filedb_set', 'name': name, 'value': value}
    if unsupported:
        op['unsupported'] = True
    return op


@suite
def suite_filedb(scale):
    out = []
    db = 'db/x.config'
    out.append(scenario('filedb_basic', [
        fdb_new(db), snap(), fdb_get('a'), fdb_set('a', '1'), fdb_get('a'), fdb_set('a', '2'),
        fdb_get('a'), fdb_set('b', 'x y'), fdb_get('b'), fdb_set('a', '3'), snap(),
        fdb_get('c', ''), fdb_set('c', ''), fdb_get('c'), fdb_set('d', '[1, 2]'),
        fdb_get('d'), snap()]))
    contents = [
        ('last_line', 'a = 1'),
        ('last_line_nl', 'a = 1\n'),
        ('crlf', 'a = 1\r\nb = 2\r\n\r\n'),
        ('cr', 'a = 1\rb = 2\r\r'),
        ('equals', 'k=v = 1\n\n'),
        ('comments', '#a = 1\n# b = 2\n b = 3\n\n'),
        ('unicode', '\u043a\u043b\u044e\u0447 = \u0437\u043d\u0430\u0447\n\u3000a\u3000= 1\n\n'),
        ('no_equals', 'a\nb = 2\n\n'),
        ('blank_first', '\na = 1\n\n'),
        ('spaces', '  a   =   1 2 3  \n\n'),
        ('tabs', 'a\t=\t1\t\n\n'),
        ('dups', 'a = 1\na = 2\n\n'),
        ('vt_ff', 'a = 1\x0bb = 2\x0cc = 3\n\n'),
        ('ls', 'a = 1\u2028b = 2\n\n'),
        ('nul', 'a = 1\x00\nb\x00 = 2\n\n'),
        ('empty', ''),
    ]
    for key, text in contents:
        cfg = {'files': [dir_entry('db'), file_entry(db, text=text)]}
        ops = [fdb_new(db)]
        for name in ['a', 'b', 'c', 'k', 'k=v', ' a ', '#a', '\u043a\u043b\u044e\u0447', '']:
            ops.append(fdb_get(name))
        ops += [fdb_set('a', '9'), snap(), fdb_get('a'), fdb_set('b', 'B'), fdb_get('b'),
                fdb_set('k=v', '5'), fdb_get('k=v'), fdb_set('#c', '1'), fdb_get('#c'), snap()]
        out.append(scenario('filedb_content_%s' % key, ops, cfg))
    bad = (b'a = 1\n\xff\xfe = 2\n\n').hex()
    out.append(scenario('filedb_not_utf8', [
        fdb_new(db), fdb_get('a'), snap(), fdb_set('a', '2', unsupported=True), snap()],
        {'files': [dir_entry('db'), file_entry(db, hexdata=bad)]}))
    out.append(scenario('filedb_removed', [
        fdb_new(db), fdb_set('a', '1'), fs('remove', db), fdb_get('a'), snap(),
        fs('remove', db), fdb_set('a', '2'), snap()]))
    out.append(scenario('filedb_dir_removed', [
        fdb_new(db), fs('rmtree', 'db'), fdb_get('a'), fdb_set('a', '1'), snap()]))
    out.append(scenario('filedb_path_is_dir', [
        fdb_new('db'), fdb_get('a'), fdb_set('a', '1'), snap()],
        {'files': [dir_entry('db')]}))
    out.append(scenario('filedb_parent_is_file', [
        fdb_new('f/x.config'), fdb_get('a'), fdb_set('a', '1'), snap()],
        {'files': [file_entry('f', text='')]}))
    for key, path in [('nested', 'a/b/c/d.config'), ('dot', 'a/./b.config'),
                      ('dotdot', 'a/../b.config'), ('trailing_slash', 'db/'),
                      ('spaces', 'my db/x y.config'), ('unicode', 'd\u00e9/\u2603.config'),
                      ('dollar', '$HOME/x.config')]:
        out.append(scenario('filedb_path_%s' % key, [
            fdb_new(path), fdb_get('a'), fdb_set('a', '1'), fdb_get('a'), snap()]))
    out.append(scenario('filedb_path_nul', [fdb_new('db/x\x00y.config', unsupported=True)]))
    out.append(scenario('filedb_symlink_loop', [fdb_new('loop'), fdb_get('a'), snap()],
                        {'files': [symlink_entry('loop', 'loop')]}))
    out.append(scenario('filedb_user', [fdb_new(db), snap()], {'user': 'u v'}))
    return out


# ----------------------------------------------------------- seeded fuzz

FUZZ_NAMES = ACTIONS + ['nope', 'my action', 'hop', 'spin', 'x y', 'turn_left', 'look_up']
CUSTOM_NAMES = ['hop', 'spin', 'my action', 'wave', 'x y', 'nope2']


def fuzz_coord(rng):
    k = rng.random()
    if k < 0.5:
        return rng.randint(-60, 120)
    if k < 0.9:
        return round(rng.uniform(-60, 120), rng.randint(0, 4))
    if k < 0.97:
        return rng.uniform(-200, 200)
    return rng.choice([NAN, INF, -INF, 0.0, -0.0, 1e5])


def fuzz_leg(rng):
    if rng.random() < 0.4:
        base = rng.choice(LEG_STAND + LEG_ODD)
        return [v + rng.choice([0, 0, 1, -2.5, 10]) for v in base]
    return [fuzz_coord(rng) for _ in range(3)]


def fuzz_speed(rng):
    return rng.choice([100, 100, 100, 100, 99.5, 95, 90, 150, INF, 100.0])


class Fuzz:
    def __init__(self, rng):
        self.rng = rng
        self.legs = []
        self.frames = []
        self.nums = []
        self.n = 0

    def fresh(self, prefix):
        self.n += 1
        return '%s%d' % (prefix, self.n)

    def leg_expr(self):
        rng = self.rng
        k = rng.random()
        if k < 0.15 and self.legs:
            return var(rng.choice(self.legs))
        if k < 0.3 and self.frames:
            return var(rng.choice(self.frames), rng.randint(-4, 3))
        return nums(fuzz_leg(rng))

    def frame_expr(self):
        rng = self.rng
        if self.frames and rng.random() < 0.3:
            return var(rng.choice(self.frames))
        n = 4 if rng.random() < 0.95 else rng.choice([0, 2, 3, 5])
        return [self.leg_expr() for _ in range(n)]

    def step_item(self):
        rng = self.rng
        k = rng.random()
        if k < 0.15:
            return step_name(rng.choice(['stand', 'sit', 'nope']))
        if k < 0.2:
            return STEP_OTHER
        return step_frame(self.frame_expr())

    def op(self):
        rng = self.rng
        k = rng.random()
        if k < 0.16:
            return do_action(rng.choice(FUZZ_NAMES), rng.choice([1, 1, 1, 2, 0]), fuzz_speed(rng))
        if k < 0.28:
            return do_step(self.step_item(), fuzz_speed(rng), israise=rng.random() < 0.2)
        if k < 0.34:
            n = 4 if rng.random() < 0.9 else rng.choice([2, 5])
            angles = [nums([rng.choice([rng.uniform(-100, 100), rng.randint(-95, 95)])
                            for _ in range(3)]) for _ in range(n)]
            return call('set_angle', angles=angles, speed=num(fuzz_speed(rng)),
                        israise=rng.random() < 0.2)
        if k < 0.40:
            items = None if rng.random() < 0.1 else [self.step_item()
                                                     for _ in range(rng.randint(0, 3))]
            return call('add_action', name=rng.choice(CUSTOM_NAMES), actions=items)
        if k < 0.46:
            coord = None if rng.random() < 0.4 else self.leg_expr()
            return call('do_single_leg', leg=rng.choice([0, 1, 2, 3, -1, 4]), coord=coord,
                        speed=num(fuzz_speed(rng)))
        if k < 0.51:
            name = self.fresh('m')
            coord = None if rng.random() < 0.4 else self.leg_expr()
            op = call('mix_step', basic=self.frame_expr(), leg=rng.choice([0, 1, 2, 3, -2, 4]),
                      coord=coord, bind=name)
            self.frames.append(name)
            return op
        if k < 0.56:
            which = rng.random()
            if which < 0.4:
                name = self.fresh('l')
                self.legs.append(name)
                return call('current_step_leg_value', leg=rng.choice([0, 1, 2, 3, -1]), bind=name)
            if which < 0.75:
                name = self.fresh('c')
                self.frames.append(name)
                return call('current_step_all_leg_value', bind=name)
            name = self.fresh('a')
            self.nums.append(name)
            return call('current_step_all_leg_angle', bind=name)
        if k < 0.64:
            pools = [p for p in ('legs', 'frames', 'nums') if getattr(self, p)]
            if not pools:
                name = self.fresh('l')
                self.legs.append(name)
                return let_leg(name, fuzz_leg(rng))
            pool = rng.choice(pools)
            value = rng.choice([fuzz_coord(rng), rng.randint(-30, 30)])
            if pool == 'legs':
                return setitem(var(rng.choice(self.legs)), rng.randint(-3, 2), value)
            if pool == 'frames':
                return setitem(var(rng.choice(self.frames), rng.randint(-4, 3)),
                               rng.randint(-3, 2), value)
            return setitem(var(rng.choice(self.nums)), rng.randint(-12, 11),
                           rng.choice([rng.randint(-90, 90), round(rng.uniform(-90, 90), 2)]))
        if k < 0.70:
            return call('cali_helper_web', leg=rng.choice([1, 2, 3, 4, 0, 5]),
                        pos=rng.choice(CALI_POS), enter=rng.choice([0, 1]))
        if k < 0.72:
            return set_stand_position(rng.choice([0, 1, 2, -1]))
        if k < 0.74:
            attr = rng.choice(['z_current', 'stand_position', 'ready_state', 'angle'])
            value = rng.choice({'z_current': Z_VALUES, 'stand_position': SP_VALUES,
                                'ready_state': RS_VALUES, 'angle': ANGLE_VALUES}[attr])
            return ml_set(attr, value)
        if k < 0.78:
            m = rng.choice(['servo_write_all', 'servo_write_raw'])
            n = 12 if rng.random() < 0.9 else rng.choice([3, 13])
            return call(m, angles=nums([rng.choice([rng.randint(-120, 120),
                                                    round(rng.uniform(-120, 120), 3)])
                                        for _ in range(n)]))
        if k < 0.81:
            bpm = None if rng.random() < 0.6 else rng.choice([60, 240, 1000, 30])
            return call('servo_move', targets=nums([rng.randint(-90, 90) for _ in range(12)]),
                        speed=num(fuzz_speed(rng)), bpm=None if bpm is None else num(bpm))
        if k < 0.83:
            n = 12 if rng.random() < 0.9 else rng.choice([0, 3, 13])
            return call('set_offset', offsets=nums([rng.choice([rng.randint(-25, 25),
                                                               round(rng.uniform(-25, 25), 2)])
                                                    for _ in range(n)]))
        if k < 0.86:
            m = rng.choice(['calibration', 'soft_reset', 'reset', 'reset', 'reset'])
            if m != 'reset':
                return call(m)
            r = rng.random()
            if r < 0.4:
                return call('reset')
            if r < 0.7 and self.nums:
                return call('reset', list=var(rng.choice(self.nums)))
            return call('reset', list=nums([rng.randint(-90, 90) for _ in range(12)]))
        if k < 0.92:
            m = rng.choice(['coord2polar', 'polar2coord', 'limit_angle'])
            if m == 'coord2polar':
                return call(m, coord=nums(fuzz_leg(rng)))
            return call(m, angles=nums([rand_angle(rng) for _ in range(3)]))
        if k < 0.94:
            name = self.fresh('f')
            op = let_frame(name, [self.leg_expr() for _ in range(4)])
            self.frames.append(name)
            return op
        if k < 0.96:
            name = self.fresh('n')
            self.nums.append(name)
            return let_nums(name, [rng.randint(-90, 90) for _ in range(12)])
        if k < 0.97:
            return ml_state()
        return snap()


@suite
def suite_fuzz(scale):
    out = []
    for k in range(24 * scale):
        rng = random.Random(7000 + k)
        f = Fuzz(rng)
        ops = [new()]
        for _ in range(45):
            ops.append(f.op())
        ops.append(snap())
        out.append(scenario('fuzz_%d' % k, ops))
    return out


def safe_copy(sc):
    """The scenario with the safe offsets file (Picrawler.SAFE_OFFSET_FILE,
    SafeFileDB; Rust Fixes::safe_offsets_file)."""
    sc = json.loads(json.dumps(sc))
    sc['name'] += '_safe'
    for op in sc['ops']:
        if op['op'] in ('new', 'filedb_new'):
            op['safe'] = True
    return sc


@suite
def suite_safefile(scale):
    """The safe offsets file: picrawler's own Python code against the Rust
    fix, on every offsets-file and construction scenario, plus the cases
    the fix is about (links, modes, the folders it creates)."""
    out = [safe_copy(sc) for sc in suite_filedb(scale) + offsets_scenarios()
           + construction_scenarios()]
    db = 'db/x.config'
    extra = [
        scenario('safefile_link', [
            fdb_new('link.config'), fdb_get('a'), fdb_set('a', '2'), fdb_get('a'), snap()],
            {'files': [dir_entry('db'), file_entry(db, text='a = 1\n\n'),
                       symlink_entry('link.config', db)]}),
        scenario('safefile_dangling_link', [
            fdb_new('link.config'), fdb_get('a'), fdb_set('a', '2'), snap()],
            {'files': [symlink_entry('link.config', 'db/none.config')]}),
        scenario('safefile_mode_kept', [
            fdb_new(db), fdb_set('a', '2'), fdb_set('b', '3'), snap()],
            {'files': [dir_entry('db', mode=0o750),
                       file_entry(db, text='a = 1\n\n', mode=0o640)]}),
        scenario('safefile_new_folders', [
            fdb_new('n1/n2/n3/x.config'), snap(), fdb_set('a', '1'), snap()]),
        scenario('safefile_no_user', [fdb_new(db), fdb_set('a', '1'), snap()],
                 {'user': ''}),
        scenario('safefile_device', [
            fdb_new('null.config'), fdb_set('a', '1'), fdb_get('a')],
            {'files': [symlink_entry('null.config', '/dev/null')]}),
    ]
    for sc in extra:
        out.append(safe_copy(sc))
    return out


def library_copy(sc, safe):
    """The scenario on this checkout's picrawler.py instead of the reference
    (Rust: Fixes::library_fixes), which knows every action name."""
    sc = json.loads(json.dumps(sc))
    sc['name'] += '_library'
    for op in sc['ops']:
        if op['op'] == 'new':
            op['library'] = True
            op['safe'] = safe
        if op.get('m') == 'do_action' or (op.get('m') == 'move_list_get'
                                          and op['name'].isascii()):
            op.pop('unsupported', None)
    return sc


def new_default(home, sudo_user=None):
    """A robot with the default offsets file, for a user with this home."""
    return {'op': 'new', 'offset_file': None, 'env': {'HOME': home, 'SUDO_USER': sudo_user}}


def migrate(old, new, owner='pi'):
    return {'op': 'migrate', 'old': old, 'new': new, 'key': OFFSET_NAME, 'owner': owner}


def migrate_scenarios():
    """offsets_file.migrate_offsets: a calibration saved in root's home."""
    out = []
    old, home = 'root/x.config', 'user/.config'
    dst = home + '/x.config'
    one, two = offsets_line('[1.0] * 12'), offsets_line('[2.0] * 12')
    t = 1700000000 * 10 ** 9

    def add(name, files, ops):
        out.append(scenario('migrate_' + name, ops + [snap()], {'files': files}))

    def pair(old_text, new_text, old_time=t + 1000, new_time=t, **kw):
        files = [dir_entry('root'), file_entry(old, text=old_text, mtime=old_time, **kw)]
        if new_text is not None:
            files += [dir_entry(home), file_entry(dst, text=new_text, mode=0o640, mtime=new_time)]
        return files

    # what the two files hold
    texts = [None, '', HEADER, HEADER + one, one.rstrip('\n'), OFFSET_NAME, OFFSET_NAME + '\n\n',
             '#' + one, '  ' + one, 'other = 1\n\n', one.replace('\n', '\r\n'),
             one.replace('\n', '\r')]
    for k, text in enumerate(texts[1:]):
        add('old_%d' % k, pair(text, None), [migrate(old, dst)])
    for k, text in enumerate(texts):
        add('new_%d' % k, pair(HEADER + two, text), [migrate(old, dst), migrate(old, dst)])
    add('old_missing', [dir_entry('root')], [migrate(old, dst)])
    add('old_is_dir', [dir_entry(old)], [migrate(old, dst)])
    add('old_not_text', [dir_entry('root'), file_entry(old, hexdata='ff0a0a')],
        [migrate(old, dst)])
    # which one is more recent (Python compares floats: 100 ns is lost)
    for k, dt in enumerate([-10 ** 9, -1000, -100, 0, 100, 1000, 10 ** 9]):
        add('time_%d' % k, pair(two, one, old_time=t + dt), [migrate(old, dst)])
    # the same file, spelled differently
    for k, same in enumerate(['root/./x.config', 'root//x.config', 'nope/../root/x.config']):
        add('same_%d' % k, pair(two, None), [migrate(old, same)])
    # folders and links
    add('no_owner', pair(two, None), [migrate(old, 'a/b/c/x.config', owner=None)])
    add('folder_is_file', pair(two, None) + [file_entry('f')], [migrate(old, 'f/x.config')])
    add('parent_is_file', pair(two, None) + [file_entry('f')], [migrate(old, 'f/g/x.config')])
    add('new_is_dir', pair(two, None) + [dir_entry(dst)], [migrate(old, dst)])
    add('new_is_link', pair(two, None) + [
        dir_entry(home), dir_entry('real'), file_entry('real/y', text=one, mtime=t),
        symlink_entry(dst, '../../real/y')], [migrate(old, dst)])
    add('new_dangling', pair(two, None) + [dir_entry(home), symlink_entry(dst, 'gone')],
        [migrate(old, dst)])
    # which file a robot uses; an unknown SUDO_USER counts as none
    cfg = [dir_entry('h/.config'), file_entry('h/.config/.picrawler.config', text=offsets_line(
        list(range(12))))]
    for k, (path, user) in enumerate([('h', None), ('h/', None), ('h//', ''), ('./h', None),
                                      ('h', 'no-such-user-here'), ('none', None)]):
        add('default_%d' % k, cfg, [new_default(path, user), snap()])
    return out


@suite
def suite_library(scale):
    """This checkout's picrawler.py, with its own fixes, against the Rust
    port with the same fixes: every scenario that builds a robot, with the
    safe offsets file on and off in turn, plus the cases the fixes are about."""
    flat = [45, 45, -50]
    extra = migrate_scenarios()
    # the poses do_step knows, from every state the gaits leave behind
    for sp in (0, 1, 2):
        ops = [new(), set_stand_position(sp)]
        for pose in ('stand', 'sit', 'stand', 'nope'):
            for name in ('forward', 'turn_left', 'wave', 'turn right', 'push up'):
                ops += [do_step(step_name(pose)), ml_state(), do_action(name), ml_state()]
        extra.append(scenario('poses_%d' % sp, ops + [snap()]))
    # calibration on top of saved offsets of any length
    for k, offs in enumerate([list(range(-6, 6)), [19.5] * 12, [-20] * 12, [0.1] * 14,
                              [1, 2, 3] * 5, [3] * 11]):
        ops = [new(), snap()]
        for leg, pos in [(1, 'up'), (2, 'left'), (3, 'low'), (4, 'high'), (0, 'down'),
                         (-1, 'right'), (-3, 'up'), (-4, 'nope'), (5, 'nope'), (5, 'up')]:
            ops += [call('cali_helper_web', leg=leg, pos=pos, enter=e) for e in (0, 0, 1, 2)]
            ops.append(snap())
        ops += [new(), snap()]  # what a restart reads back
        extra.append(scenario('cali_offsets_%d' % k, ops, {'files': [
            dir_entry('home/pi/.config'), file_entry(OFFSET_FILE, text=offsets_line(offs))]}))
    # nothing a caller holds is shared with the robot
    extra.append(scenario('copies', [
        new(), let_leg('a', [50, 50, -33]), let_frame('f', [var('a'), nums(flat), var('a'),
                                                            nums(flat)]),
        do_step(step_frame(var('f'))), snap(), setitem(var('a'), 0, 41), snap(),
        call('mix_step', basic=var('f'), leg=1, coord=var('a'), bind='m'),
        setitem(var('m', 1), 0, 42), setitem(var('m', 0), 0, 43), snap(),
        call('mix_step', basic=var('f'), leg=1, coord=None, bind='d'),
        setitem(var('d', 1), 0, 44), snap(),
        call('do_single_leg', leg=0, coord=None, speed=num(100)),
        call('cali_helper_web', leg=1, pos='up', enter=0), snap(),
        call('set_angle', angles=[nums([0, 0, 0])] * 4, speed=num(100)),
        call('current_step_all_leg_value', bind='c'), setitem(var('c', 2), 2, -11), snap()]))
    base = (suite_gaits(scale) + suite_names(scale) + suite_controller(scale)
            + offsets_scenarios() + construction_scenarios() + suite_fuzz(scale) + extra)
    return [library_copy(sc, safe=k % 2 == 0) for k, sc in enumerate(base)]


ALL_SUITES = ['pymath', 'kinematics', 'gaits', 'names', 'controller', 'robot', 'hat',
              'filedb', 'safefile', 'library', 'fuzz']
assert sorted(ALL_SUITES) == sorted(SUITES), (ALL_SUITES, sorted(SUITES))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('suite', choices=ALL_SUITES)
    ap.add_argument('out')
    ap.add_argument('--scale', type=int, default=1)
    a = ap.parse_args()
    with open(a.out, 'w', encoding='utf-8') as f:
        json.dump(build(a.suite, a.scale), f, ensure_ascii=False)


if __name__ == '__main__':
    sys.exit(main())
