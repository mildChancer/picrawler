# Picrawler → Rust rewrite plan

Status: **in progress**. This file is the source of truth for the rewrite: scope,
architecture, the parity contract the tests enforce, every Python quirk we keep on
purpose, and what is done. Update the status tables in the same commit as the work.

## 1. Decisions

| Topic | Decision |
|---|---|
| Scope | Motion core **and** servo driver: kinematics, gait tables, action state machine, servo interpolation, offsets file, Robot HAT PWM-over-I2C driver, MCU reset. Voice/LLM/TTS/STT, sound, camera stay in Python. |
| Interface | Native Rust crate now; PyO3 bindings with the same `Picrawler` API later (phase 7) so the examples run unchanged. |
| Fidelity | **Match Python 2.1.4 + robot_hat 2.5.x exactly**, quirks included. Every quirk is listed in §6 with a later, opt-in fix. `eval()` name lookup is replaced by an explicit table with identical results for valid names (§7). |
| Reference | `picrawler/picrawler.py` (this repo) and `robot_hat` 2.5.x as installed by the cloud setup script, on CPython 3.13 with glibc libm. |
| Location | Cargo workspace in `rust/` of this repo. |

## 2. Architecture

```
rust/
  PLAN.md                 this file
  Cargo.toml              workspace
  picrawler/              core crate (no I/O of its own: all I/O goes through `Platform`)
    src/py/               Section 1: CPython semantics
      num.rs                Num = Python int | float, arithmetic with CPython rules
      math.rs               math.sqrt/acos/sin/cos/atan/atan2/pow, float ** 2, errno handling
      fmt.rs                float repr, list repr, round(x, n), round(x), int(x)
      parse.rs              float(str), str.strip/split semantics used by fileDB
      err.rs                PyErr (exception kind + exact CPython message)
    src/kinematics.rs     Section 2: coord2polar, polar2coord, limit, limit_angle
    src/gait.rs           Section 3: MoveList (gait tables, decorators, name lookup)
    src/cell.rs           shared mutable leg lists / number lists (Python aliasing)
    src/crawler.rs        Section 4: Picrawler state machine
    src/robot.rs          Section 5: robot_hat.Robot (servo_move, offsets, init)
    src/filedb.rs         Section 5: robot_hat.fileDB
    src/hat.rs            Section 6: I2C write dispatch + retry, PWM, Servo, i2cdetect parser
    src/platform.rs       Platform trait (I2C, GPIO, clock, stdout, shell) + SimPlatform recorder
    src/linux.rs          Section 6b (feature `linux`): real backend: i2c-dev ioctls, pinctrl, i2cdetect
  parity/                 Python-vs-Rust parity harness
    src/main.rs             `rust_oracle`: runs scenario JSON against the Rust crate
    tests/fixtures.rs       replays recorded Python outputs (cargo test, no Python needed)
    fixtures/*.json         scenarios + outputs recorded from the real Python code
    py/py_oracle.py         runs the same scenarios against the REAL picrawler + robot_hat
    py/scenarios.py         deterministic suites + seeded fuzz generators
    py/test_parity.py       pytest: run both oracles, require identical output
```

Everything that touches the outside world goes through `Platform`:

| Python call | `Platform` method | Sim (tests) | Linux backend |
|---|---|---|---|
| `smbus2.SMBus.write_*` | `i2c_write_*` | records event, can inject `OSError` | `ioctl(I2C_SLAVE)` + `ioctl(I2C_SMBUS)` like smbus2 |
| `I2C.scan()` (`i2cdetect -y 1`) | `i2c_scan` | configured list | runs `i2cdetect` and parses like robot_hat |
| `device.set_pin` (`pinctrl`/`raspi-gpio`) | `gpio_set` | records | same commands as robot_hat |
| `time.sleep`, `time.time` | `sleep`, `now` | virtual clock | real clock |
| `print` | `print` | records | stdout |
| `os.popen("sudo chmod/chown …")` | `shell` | records | `/bin/sh -c` |

## 3. Sections (port units)

Each section names the Python source it ports and the parity suites that prove it.

| # | Section | Python source | Rust | Parity suites | Status |
|---|---|---|---|---|---|
| 1 | Python numeric layer | CPython `int`/`float` ops, `math`, `round`, `repr`, `float()`, `min`/`max`, `int()`, `abs` | `py::*` | `pymath_*` (≈100k values incl. ties, specials, extremes) | planned |
| 2 | Kinematics | `Picrawler.coord2polar`, `polar2coord`, `limit`, `limit_angle` | `kinematics` | `kinematics_*` | planned |
| 3 | Gaits | `Picrawler.MoveList` (16 gaits, `check_stand`, `normal_action`, `turn_angle_coord`, body helpers, `dance`, `__getitem__`) | `gait` | `gaits_*` (every gait × state × stand_position) | planned |
| 4 | Controller | `Picrawler.__init__`, `do_step`, `set_angle`, `do_action`, `add_action`, `do_single_leg`, `mix_step`, `current_step_*`, `cali_helper_web` | `crawler` | `controller_*`, `fuzz_*` | planned |
| 5 | Robot + offsets file | `robot_hat.Robot`, `robot_hat.fileDB` | `robot`, `filedb` | `robot_*`, `filedb_*` | planned |
| 6 | HAT driver | `robot_hat.Servo`, `PWM`, `I2C` (write dispatch, retry, address scan), `device.reset_mcu` | `hat`, `platform` | exact SMBus traces in every suite, `i2c_faults_*` | planned |
| 6b | Linux backend | smbus2 ioctls, `i2cdetect`, `pinctrl` | `linux` (feature) | compile-only here; **unproven until run on a Pi** | planned |
| 7 | Python bindings | public `Picrawler` API | `picrawler-py` (PyO3) | rerun the parity suites through the bindings | later |
| 8 | Quirk fixes | §6 | opt-in `Fixes` flags | new expected outputs per fix | later |
| 9 | Rust examples / CLI | `examples/*.py` motion examples | `examples/` | manual on hardware | later |

## 4. Parity contract

A scenario is a JSON list of operations (construct, call a method, mutate a list the
caller holds, snapshot). Both oracles run it from a fresh process state and must produce
**identical** JSON. "Identical" means:

1. **Values**: Python `int` vs `float` is preserved (`20` ≠ `20.0`). Floats are compared by
   bit pattern, so `-0.0` ≠ `0.0` and infinities must match. NaN equals NaN regardless of
   sign/payload (Python never exposes them through `repr`/`str`).
2. **Exceptions**: same exception type and the exact CPython 3.13 message.
3. **stdout**: every `print`ed line, in order.
4. **Hardware trace**: ordered events: every SMBus call (method, address, register, value,
   injected failure), every `i2cdetect` scan, GPIO write, `sleep` (value and int/float type)
   and shell command. Long traces are compared by count + SHA-256 + head/tail.
5. **State snapshot**: `current_coord`, `coord_temp`, `stand_position`, servo positions,
   offsets, direction, MoveList state, `step_list`, custom actions, mutable defaults, and the
   **aliasing structure** (which leg lists are the same object).
6. **Offsets file**: exact bytes, plus created directories.

Python side: `py_oracle.py` imports the real `picrawler` and `robot_hat` and fakes only the
lowest layer (`smbus2.SMBus`, `I2C.scan`, `device.set_pin`, `time.sleep/time`, `os.popen`,
stdout). Nothing above that is touched.

Why bit-exact is achievable: the Rust code evaluates every Python expression in the same
order with the same IEEE operations, calls the same glibc libm functions at run time
(`black_box` stops LLVM from constant-folding them or rewriting `pow(x, 2)` as `x*x`), and
reproduces CPython's own wrappers (special cases, `errno` checks, correctly rounded
`round`/`repr`/`float()`). Run parity on the same machine/libm as the Python reference;
on the Pi, compare against Python on that Pi.

## 5. Test layers

| Layer | Command | Needs |
|---|---|---|
| A. Rust unit tests | `cargo test` (in `rust/`) | Rust |
| B. Live differential parity | `python3 -m pytest rust/parity/py -q` | Rust, Python 3.13, robot_hat 2.5.x (+ its import deps) |
| C. Golden fixtures | `cargo test -p picrawler-parity` | Rust only (replays recorded Python outputs) |
| D. Hardware acceptance | manual on a Pi (phase 6b/9) | PiCrawler |

Regenerate fixtures after an intentional change: `python3 rust/parity/py/run.py --write-fixtures`.

## 6. Quirk register (kept on purpose; fix later behind opt-in flags)

| ID | Python behaviour reproduced |
|---|---|
| Q1 | `turn_right` frames 2–4 use `TURN_X1` as leg 4's **y** coordinate. |
| Q2 | `do_action` alternates `stand_position` only for the exact names `forward`, `backward`, `turn left`, `turn right`, `turn left angle`, `turn right angle`; underscore spellings run the gait but do not alternate. |
| Q3 | `do_step("stand")`/`("sit")` use frames precomputed in `__init__`: `"stand"` always includes the `ready` frame (6 frames), while `do_action("stand")` yields 5 after construction. |
| Q4 | Construction evaluates `move_list['stand']` then `['sit']`, leaving the MoveList in the sit state with `ready_state = 1`. |
| Q5 | `cali_helper_web` always raises `TypeError` (`list.copy(None)`) after its second `do_step`; the `enter == 1` branch (saving offsets) is unreachable. |
| Q6 | `cali_helper_web` edits `current_coord` legs **in place**, so the edit leaks into whatever those lists alias: `step_list` frames after `do_step("stand"/"sit")`, custom actions, caller lists, the `do_single_leg` default. |
| Q7 | Mutable defaults `[50, 50, -33]` of `do_single_leg` and `mix_step` are shared process-wide. |
| Q8 | `current_step_all_leg_value()` is a shallow copy (legs alias internal state); `current_step_leg_value()` copies the leg. |
| Q9 | `coord2polar` appends every (scaled) coordinate to `coord_temp`; direct calls grow it without bound. |
| Q10 | `set_angle`: if any angle is clamped, `current_coord` is recomputed with `polar2coord` (rounded to 4 dp); if that raises, it prints `re : <msg>` and keeps the old value. The servos move either way. |
| Q11 | `limit_angle` reports NaN as clamped (`NaN != NaN`). |
| Q12 | `u = max(30, min(91.58, u))` turns NaN into `91.58` (Python min/max ordering). |
| Q13 | `servo_move`: `max(absdelta)` ignores NaN unless it comes first, then `int(NaN)` raises `ValueError`, after partial servo writes. |
| Q14 | `Robot.__init__` writes initial angles without `direction`; later moves apply it. `Picrawler.direction` is set after those writes. |
| Q15 | `fileDB.get` never looks at the file's last line; a matching line without `=` returns the default. |
| Q16 | `fileDB.set` rewrites the file with universal newlines (CRLF→LF) and appends `name = value\n\n` when missing. |
| Q17 | `set_offset` clamps with ints, so clamped offsets are written as `20`, not `20.0`. |
| Q18 | `device.set_pin` raises `NameError: name 'error' is not defined` when neither `pinctrl` nor `raspi-gpio` exists, so `Picrawler()` fails off-Pi. |
| Q19 | `Robot.calibration()` makes `servo_positions` the same list as `calibrate_position`, so later moves change it; `reset(list)` adopts the caller's list. |
| Q20 | `servo_move(bpm=…)` can compute `max_step == 0` → `ZeroDivisionError`. |
| Q21 | Failed I2C writes are retried 5 times, then silently ignored. |
| Q22 | Unknown action with `step ≥ 1` sets `move_list.stand_position`, then prints `No such action` once; `step ≤ 0` prints nothing; the default custom slot `'my action'` is `None` → `TypeError`. |
| Q23 | Gait frames mix ints and floats; types flow into `current_coord`, return values and the offsets file. |
| Q24 | `fileDB` creates the directory with `os.makedirs(mode=0o754)` (leaf only) and runs `sudo chmod 774 <file>` / `sudo chown -R <user>:<user> <dir>` through a shell, unquoted. |
| Q25 | Every servo scans the bus and picks the first present of `0x14, 0x15, 0x16`, else `0x14`. |
| Q26 | Speed is clamped with `max(0, speed)` then `min(100, speed)` (NaN speed → `0`). |

## 7. Contract boundaries (documented deviations)

| ID | Boundary |
|---|---|
| D1 | A leg is exactly 3 numbers (type-enforced). Python raises `ValueError` on unpack otherwise. |
| D2 | Ints must stay within `i64`; beyond that Rust returns `PyExc::Unsupported` (Python uses bigints). Inputs are expected within ±2^53. |
| D3 | Action names: the 16 gaits (with Python's space→underscore rule) and custom actions behave identically; other plain identifiers fall back exactly like Python's `AttributeError`. Names Python would resolve to other `MoveList` attributes, evaluate as expressions, reject as syntax, or NFKC-normalise (non-ASCII) return `PyExc::Unsupported`. |
| D4 | NaN sign/payload is not compared. |
| D5 | Messages follow CPython 3.13 (3.14 rewords some `math` errors). |
| D6 | Non-ASCII text in the offsets file is rejected with `ValueError`; Python's `float()` may accept Unicode digits. |
| D7 | Aliasing: the handle API (`LegCell`, `SharedList`) reproduces Python list identity; the value API copies (= a Python caller that never mutates returned lists). |
| D8 | Outer lists (frames, step lists, custom action lists) are copied on input; Python keeps the caller's list object in `add_action`. |
| D9 | Unobservable internals are not modelled: PWM `_freq`, the module-global `timer` table, loggers, `last_move_time`. |
| D10 | The default offsets path (`~/.config/.picrawler.config`) is resolved on first use, not at import. |
| D11 | Process-wide Python state (mutable defaults) is process-wide in Rust too; `reset_mutable_defaults()` exists for test isolation. |

## 8. Phases and status

| Phase | Content | Status |
|---|---|---|
| 0 | Plan, workspace, parity harness | in progress |
| 1–6 | Sections 1–6 with parity suites green | in progress |
| 6b | Linux backend: written + compiled; needs a Pi run (servo sweep, calibration file round trip, MCU reset) | planned |
| 7 | PyO3 bindings: proxy list types that keep Python identity semantics; rerun parity through them | later |
| 8 | Opt-in quirk fixes (§6), each with its own expected outputs | later |
| 9 | Rust motion examples and CLI | later |

## 9. Risks

- **libm differences**: results are bit-exact only against Python using the same libm. Cross-compiled binaries are fine (no compile-time folding); compare on the target.
- **robot_hat drift**: parity is pinned to robot_hat 2.5.x as installed by the setup script; a robot_hat update can legitimately break parity. Rerun layer B after updating it.
- **Hardware backend** is unproven until phase 6b acceptance on a real Pi.
