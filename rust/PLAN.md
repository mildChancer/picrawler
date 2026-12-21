# Picrawler → Rust rewrite plan

Status: **sections 1–6 ported and parity-green; Linux backend unproven on hardware.** This file is the source of truth for the rewrite: scope,
architecture, the parity contract the tests enforce, every Python quirk we keep on
purpose, and what is done. Update the status tables in the same commit as the work.

## 1. Decisions

| Topic | Decision |
|---|---|
| Scope | Motion core **and** servo driver: kinematics, gait tables, action state machine, servo interpolation, offsets file, Robot HAT PWM-over-I2C driver, MCU reset. Voice/LLM/TTS/STT, sound, camera stay in Python. |
| Interface | Native Rust crate now; PyO3 bindings with the same `Picrawler` API later (phase 7) so the examples run unchanged. |
| Fidelity | **Match Python 2.1.4 + robot_hat 2.5.x exactly**, quirks included, with `Fixes::ORIGINAL`. Every quirk is listed in §6. The ones the Python library has fixed since are fixed here too, on by default (`Fixes`). `eval()` name lookup is replaced by an explicit table with identical results for valid names (§7). |
| Reference | `rust/parity/reference/picrawler.py`, a frozen copy of `picrawler/picrawler.py` from before that library's own gait and calibration fixes (plus the `SAFE_OFFSET_FILE` hook, off in every suite but `safefile`); for the `library` suite, `picrawler/picrawler.py` itself; and `robot_hat` 2.5.x as installed by the cloud setup script, on CPython 3.13 with glibc libm. |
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
      fmt.rs                float repr, list repr
      text.rs               float(str), int(str, 16), str.strip, repr(str), universal-newline lines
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
    py/run.py               build, run both oracles per suite, compare, record fixtures
    py/test_parity.py       pytest: run both oracles, require identical output
```

Everything that touches the outside world goes through `Platform`:

| Python call | `Platform` method | Sim (tests) | Linux backend |
|---|---|---|---|
| `smbus2.SMBus(bus)` | `smbus_open` | records, can inject `OSError` | `open(/dev/i2c-N)` + `ioctl(I2C_FUNCS)` like smbus2 |
| `SMBus.write_word_data` | `smbus_write_word_data` | records, can inject `OSError` | `ioctl(I2C_SLAVE)` (cached) + `ioctl(I2C_SMBUS)` |
| `utils.command_exists` / `command_path` | `command_exists` / `command_path` | configured | `which` / shutil.which rules |
| `utils.run_command` (`i2cdetect`, `pinctrl`) | `run_command` | configured scan outputs | `/bin/sh -c`, stdout+stderr |
| `os.popen("sudo chmod/chown …")` | `popen` | records | `/bin/sh -c`, reaped in the background |
| `time.sleep`, `time.time` | `sleep`, `time` | virtual clock | real clock |
| `print` | `stdout` | records | stdout |
| `robot_hat.robot.User` | `user_name` | configured | `$SUDO_USER` or `$LOGNAME` via the shell |

Parsing `i2cdetect` output, the retry loop, PWM registers, MCU reset and the offsets
file logic live in the core crate, so the simulator exercises them exactly.

## 3. Sections (port units)

Each section names the Python source it ports and the parity suites that prove it.

| # | Section | Python source | Rust | Parity suites | Status |
|---|---|---|---|---|---|
| 1 | Python numeric layer | CPython `int`/`float` ops, `math`, `round`, `repr`, `float()`, `int(s, 16)`, `str.strip`, `min`/`max`, `int()`, `abs` | `py::*` | `pymath` (17k ops: ties, specials, extremes, random bit patterns; `--scale 5`: 68k) | **done, parity green** |
| 2 | Kinematics | `Picrawler.coord2polar`, `polar2coord`, `limit`, `limit_angle` | `kinematics` | `kinematics` | **done, parity green** |
| 3 | Gaits | `Picrawler.MoveList` (16 gaits, `check_stand`, `normal_action`, `turn_angle_coord`, body helpers, `dance`, `__getitem__`) | `gait` | `gaits` (every gait × random MoveList states), `names` (D3) | **done, parity green** |
| 4 | Controller | `Picrawler.__init__`, `do_step`, `set_angle`, `do_action`, `add_action`, `do_single_leg`, `mix_step`, `current_step_*`, `cali_helper_web` | `crawler` | `controller`, `fuzz` | **done, parity green** |
| 5 | Robot + offsets file | `robot_hat.Robot`, `robot_hat.fileDB` | `robot`, `filedb` | `robot`, `filedb` | **done, parity green** |
| 6 | HAT driver | `robot_hat.Servo`, `PWM`, `I2C` (write dispatch, retry, address scan), `device.reset_mcu` | `hat`, `platform` | exact SMBus traces in every suite, `hat` (fault injection, scan outputs, GPIO tools) | **done, parity green** |
| 6b | Linux backend | smbus2 ioctls, `i2cdetect`, `pinctrl` | `linux` (feature) | reviewed against smbus2, robot_hat and CPython 3.13; unit tests (`cargo test -p picrawler --features linux`); clippy clean for aarch64, armv7, armv6 (gnueabihf) and aarch64-musl; kernel struct layouts asserted at compile time; **unproven until run on a Pi** | written, reviewed |
| 7 | Python bindings | public `Picrawler` API | `picrawler-py` (PyO3) | rerun the parity suites through the bindings | later |
| 8 | Quirk fixes | §6 | `Fixes` flags, on by default; `Fixes::ORIGINAL` for parity | Python's own fixed code as the oracle (`safefile`, `library`) | **done, parity green** |
| 9 | Rust examples / CLI | `examples/*.py` motion examples | `examples/` | manual on hardware | later |

## 4. Parity contract

A scenario is a JSON list of operations (construct, call a method, mutate a list the
caller holds, snapshot). Both oracles run it from a fresh process state and must produce
**identical** JSON. "Identical" means:

1. **Values**: Python `int` vs `float` is preserved (`20` ≠ `20.0`). Floats are compared by
   bit pattern, so `-0.0` ≠ `0.0` and infinities must match. NaN equals NaN regardless of
   sign/payload (Python never exposes them through `repr`/`str`). Results are compared as
   canonical JSON text (sorted keys), never with Python `==`, which would let `true` match `1`.
   Both oracles must answer every scenario, in order, with one result per op; a missing or
   extra result is an error, not a skipped comparison.
2. **Exceptions**: same exception type and the exact CPython 3.13 message.
3. **stdout**: every `print`ed line, in order.
4. **Hardware trace**: ordered events: every SMBus call (method, address, register, value,
   injected failure), every `i2cdetect` scan, GPIO write, `sleep` (value and int/float type)
   and shell command. Long traces are compared by count + SHA-256 + head/tail.
5. **State snapshot**: `current_coord`, `coord_temp`, `stand_position`, servo positions,
   offsets, direction, MoveList state, `step_list`, custom actions, mutable defaults, and the
   **aliasing structure** (which leg lists are the same object).
6. **Offsets file**: exact bytes, plus created directories.

Python side: `py_oracle.py` imports the reference `picrawler.py` (see §1; the `library` suite uses
this checkout's `picrawler.py`), this checkout's `offsets_file.py` and the real `robot_hat`, and
fakes only the lowest layer: the `SMBus` object, `command_exists`/`command_path`/`run_command`,
`os.popen`, `time.sleep`/`time.time`, `robot_hat.robot.User` and stdout. Nothing above that is
touched. Both oracles use the real file system for the offsets file, in a private directory per
scenario (its path is written `$TMP` in outputs), under umask 022.

Ops the generator flags `"unsupported": true` are outside the contract (§7). Rust may answer
them with `Unsupported`, which ends the comparison of that scenario; if Rust answers anything
else, it must equal Python. Flags are derived from Python's own behaviour (action names by
evaluating them like `MoveList.__getitem__` does), never from the Rust tables.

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
| B. Live differential parity | `python3 -m pytest rust/parity/py -q` or `python3 rust/parity/py/run.py [suite…] [--scale N]` | Rust, Python 3.13, robot_hat 2.5.x (+ its import deps) |
| C. Golden fixtures | `cargo test -p picrawler-parity` (part of `cargo test`) | Rust only (replays recorded Python outputs) |
| D. Hardware acceptance | manual on a Pi (phase 6b/9) | PiCrawler |

Regenerate fixtures after an intentional change: `python3 rust/parity/py/run.py --write-fixtures`.
Fixtures keep each op's Python result (a 64-bit hash when the result is over 512 bytes) and the
count + hash of its events, so layer C checks everything layer B does; use layer B to see a
full diff. The fixture suites run one at a time because the mutable defaults are process-wide
(D11).

Suites: `pymath`, `kinematics`, `gaits`, `names`, `controller`, `robot`, `hat`, `filedb`,
`safefile`, `library`, `fuzz`: 1,622 scenarios and 34,843 ops at `--scale 1`, all identical. `pymath` includes `repr`
of every power of two, ±2^-1074 to ±2^1023. A `--scale 5` run of
`pymath`, `kinematics`, `gaits` and `fuzz` (about 88k ops, made before the `pymath` random
counts were halved) was identical too.

**Mutation check.** The harness was itself tested by injecting 14 deliberate bugs into the
Rust port one at a time (Q1 "fixed", IK clamp 91.58→91.59, max dps 428→429, I2C retries 5→4,
fileDB reading the last line, the calibration clamp box, the `chmod` command text, the MCU
reset sleep, the "No such action" text, `str.strip` missing U+0085, `min` tie order, `round`
ties, the `math domain error` text, `repr` tie rounding). Layer B caught all 14 (the clamp box
only after `controller_cali_box` was added); layer C was checked with one of them (max dps), which 5 fixture suites caught.

**Harness self-tests** (`rust/parity/py/test_harness.py`, part of layer B): the comparison
must report bool-vs-int and int-vs-float differences, missing, extra or reordered results
(an earlier `zip()` silently compared only what both sides returned, so a Rust run with no
results at all passed), and `Unsupported` outside flagged ops; `--keep` must refuse to empty a
directory it did not make. Each check was confirmed by breaking it on purpose. The fixture
test (layer C) checks the same counts and order.

**Bugs the parity run found and fixed**: float `repr` rounded the 17th digit of an exact
decimal tie away from even (Rust's shortest-digit formatter); CPython rounds it to even.

**Bugs the number-layer review found and fixed**:
- float `repr` printed a decimal that does not round-trip at 45 powers of two (90 values with
  the sign), e.g. 2**-24 gave `5.960464477539062e-08` for CPython's `5.960464477539063e-08`:
  just above a power of two the gap to the next float down is half the gap up, so the closest
  decimal of that length can belong to the neighbour. `repr` of every power of two is now in
  the `pymath` suite.
- `float()` and `int(s, 16)` returned `Unsupported` for text with DEL (U+007F), which CPython
  rejects with `ValueError` (it ends the text there with `?`).
- `int(s, 16)` returned `Unsupported` for invalid text with more than 16 hex digits (e.g. a
  trailing `_`), where CPython raises `ValueError`; the text is now checked before its size.
  An i2cdetect cell like that is skipped by `scan()`, as in Python.
- A fuzz of 18,103 `float()` and `int(s, 16)` strings (signs, dots, exponents, underscores,
  `inf`/`nan` spellings, NUL, DEL, whitespace) then matched CPython on every one, apart from
  valid hex numbers beyond 64 bits (D2).

**The safe offsets file (`safefile` suite, phase 8).** Q24 and Q27 are fixed on both sides:
picrawler's own `picrawler/offsets_file.py` (`SafeFileDB`, used by `Picrawler` unless
`Picrawler.SAFE_OFFSET_FILE = False`) and the Rust `FileDb` with `safe` (on through
`Fixes::default()`). Every other suite runs the original (`SAFE_OFFSET_FILE = False`,
`Fixes::ORIGINAL`). `safefile` reruns every `filedb`, offsets and construction scenario with the
fix on both sides, plus symbolic links, kept modes, new folders, no user and a device: the
Python fix is the oracle for the Rust one. Saving writes `.<name>.XXXXXX` next to the real file
(links resolved), copies its mode and owner, fsyncs, renames it over the file and fsyncs the
folder; a path that is not a regular file, or a folder that refuses a new file (EACCES/EPERM),
is written in place as before. The fix-up is a `Platform::fix_owner` call (an event in the
simulation, `filedb::fix_owner_os` on Linux): mode and owner for the file, opened with
`O_NOFOLLOW` and changed only if it is a regular file, and the owner for the folders that
`makedirs` just created; the group is the one named like the user, else the user's own group;
errors are ignored; no shell, no `sudo`. Both sides' unit tests (`tests/test_offsets_file.py`,
`cargo test -p picrawler --lib filedb`) do the real calls (ownership as root), a failed save
(a mocked full card in Python, `RLIMIT_FSIZE` in a child process in Rust, a killed process in
Python) and check that robot_hat's own `fileDB` empties the file in the same case. Nine
deliberate breaks of the fix (in-place save, following links, not tracking new folders, not
checking for a regular file, the `Picrawler` hook, …) were each caught. Error texts that
name the temporary file differ between the two (its random part).

**The library's own fixes (`library` suite, phase 8).** `Fixes::library_fixes` (on by default)
is one switch, because Python has these fixes as one version of `picrawler.py`. Ops flagged
`"library": true` run this checkout's `picrawler/picrawler.py` instead of the reference, so each
combination of the two `Fixes` flags has a real Python counterpart. `library` reruns every
`gaits`, `names`, `controller`, `robot` and `fuzz` scenario that way, with the safe offsets file
on and off in turn, plus: named poses from every state the gaits leave, calibration on top of
saved offsets of 11 to 15 values, copies a caller holds, `migrate_offsets` (contents, times,
links, folders) and the default file for several `HOME`s. The home of a real `sudo` user is
covered by unit tests, as a scenario would write there. **When you change `picrawler.py`, this
suite fails until `crawler.rs`/`gait.rs` follow**; then record the fixtures again. 21 deliberate
breaks of the ported fixes were each caught by the unit tests or the recorded `library` results.

## 6. Quirk register (kept on purpose, unless marked fixed)

| ID | Python behaviour reproduced |
|---|---|
| Q1 | `turn_right` frames 2–4 use `TURN_X1` as leg 4's **y** coordinate. **Fixed** (`library_fixes`): `TURN_Y1`. |
| Q2 | `do_action` alternates `stand_position` only for the exact names `forward`, `backward`, `turn left`, `turn right`, `turn left angle`, `turn right angle`; underscore spellings run the gait but do not alternate. **Fixed** (`library_fixes`): `_` and a space are the same. |
| Q3 | `do_step("stand")`/`("sit")` use frames precomputed in `__init__`: `"stand"` always includes the `ready` frame (6 frames), while `do_action("stand")` yields 5 after construction. **Fixed** (`library_fixes`) as far as the state goes: the frames are still the precomputed ones, but they follow `stand_position == 1` and set `z_current`; `do_step` returns the servo angles. |
| Q4 | Construction evaluates `move_list['stand']` then `['sit']`, leaving the MoveList in the sit state with `ready_state = 1`. |
| Q5 | `cali_helper_web` always raises `TypeError` (`list.copy(None)`) after its second `do_step`; the `enter == 1` branch (saving offsets) is unreachable. **Fixed** (`library_fixes`): it saves, adding to the offset already there. |
| Q6 | `cali_helper_web` edits `current_coord` legs **in place**, so the edit leaks into whatever those lists alias: `step_list` frames after `do_step("stand"/"sit")`, custom actions, caller lists, the `do_single_leg` default. **Fixed** (`library_fixes`): legs are copied when stored. |
| Q7 | Mutable defaults `[50, 50, -33]` of `do_single_leg` and `mix_step` are shared process-wide. **Fixed** (`library_fixes`) in effect: nothing writes to them any more. |
| Q8 | `current_step_all_leg_value()` is a shallow copy (legs alias internal state); `current_step_leg_value()` copies the leg. **Fixed** (`library_fixes`): the legs are copied. |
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
| Q22 | Unknown action with `step ≥ 1` sets `move_list.stand_position`, then prints `No such action` once; `step ≤ 0` prints nothing; the default custom slot `'my action'` is `None` → `TypeError`. **Fixed** (`library_fixes`): an empty custom slot prints `No such action` too. |
| Q23 | Gait frames mix ints and floats; types flow into `current_coord`, return values and the offsets file. |
| Q24 | `fileDB` creates the directory with `os.makedirs(mode=0o754)` (leaf only) and runs `sudo chmod 774 <file>` / `sudo chown -R <user>:<user> <dir>` through a shell, unquoted. **Hazard:** a path with spaces or shell characters splits into several words, and `chown -R` runs as root on each of them; `<dir>` for the default path is the whole of `~/.config`. First candidate for a phase 8 fix (quote the path, chown only the file). **Fixed** (on by default; see "The safe offsets file" in §5): the owner and mode of the file only, plus folders just created, by direct calls. |
| Q25 | Every servo scans the bus and picks the first present of `0x14, 0x15, 0x16`, else `0x14`. |
| Q26 | Speed is clamped with `max(0, speed)` then `min(100, speed)` (NaN speed → `0`). |
| Q27 | `fileDB.set` empties the file and rewrites it in place (no temporary file and rename): a power cut, crash or full SD card during the write loses every saved offset, and a full card raises `OSError` after the file is already empty. `fileDB.get` on a missing file creates it empty (no header). Phase 8 candidate: write a temporary file and rename it. **Fixed** (on by default): temporary file, fsync, rename. |

## 7. Contract boundaries (documented deviations)

| ID | Boundary |
|---|---|
| D1 | A leg is exactly 3 numbers (type-enforced). Python raises `ValueError` on unpack otherwise. |
| D2 | Ints are `i128`; a result outside it returns `PyExc::Unsupported` (Python uses bigints). `int / int` where either operand is not exactly representable as a float (|x| > 2^53 and inexact) is `Unsupported` (CPython divides those exactly). `int ** int` with an exponent beyond `u32`, `round(x, n<0)`, `int(s, 16)` beyond `i64`, and a negative float to a fractional power (Python returns a complex) are `Unsupported`. |
| D3 | Action names: the 16 gaits (with Python's space→underscore rule) and custom actions behave identically; other plain identifiers fall back exactly like Python's `AttributeError`. Names Python would resolve to other `MoveList` attributes, evaluate as expressions, reject as syntax, or NFKC-normalise (non-ASCII) return `PyExc::Unsupported`. With `library_fixes` there is no such boundary: any other name is no action (`MoveList[name]` raises `KeyError`). |
| D4 | NaN sign/payload is not compared. |
| D5 | Messages follow CPython 3.13 (3.14 rewords some `math` errors). |
| D6 | Text conversions need no Unicode database: Unicode whitespace is handled exactly (`strip`, `float()`, `int(s, 16)`), DEL ends the text as in CPython, but any other non-ASCII character in a number (Python accepts Unicode digits) and `repr()` of non-ASCII text in an error message return `Unsupported`. |
| D7 | Aliasing: the handle API (`LegCell`, `SharedList`) reproduces Python list identity; the value API copies (= a Python caller that never mutates returned lists). |
| D8 | Outer lists (frames, step lists, custom action lists) are copied on input; Python keeps the caller's list object in `add_action`. |
| D9 | Unobservable internals are not modelled: PWM `_freq`, the module-global `timer` table, loggers, `last_move_time`. The `ZeroDivisionError` a zero prescaler/period would raise is kept. |
| D10 | The default offsets path (`~/.config/.picrawler.config`) is resolved on first use, not at import. With `library_fixes` it is in the home of the user who ran `sudo`. |
| D11 | Process-wide Python state (mutable defaults) is process-wide in Rust too; `reset_mutable_defaults()` exists for test isolation. |
| D12 | Pins are integer channels; robot_hat's `"P<n>"` strings and float channels are not accepted. |
| D13 | The offsets file must be valid UTF-8 for `fileDB.set` (Python raises `UnicodeDecodeError`, Rust `Unsupported`); `get` falls back to the default in both. Read, write and close failures are the same `OSError`s as Python's. A NUL byte in its path is `Unsupported`. `migrate_offsets` treats a file that is not UTF-8 as holding no calibration; Python does too, unless the bad bytes come after the calibration line and past the first 8 KB, where it raises. |
| D14 | Gait frames and custom actions hold leg lists only; other Python objects inside a frame (tuples, numbers, dicts) are not representable. |
| D15 | Linux backend: shell output, the user name or a `command_path` result that is not valid UTF-8 is `Unsupported` (Python raises `UnicodeDecodeError` or returns surrogates). The fire-and-forget `os.popen` sends the command's stdout to `/dev/null`; Python closes the dropped pipe, so a command that prints would get `SIGPIPE` there (the `sudo chmod`/`chown` it runs print nothing). |

## 8. Phases and status

| Phase | Content | Status |
|---|---|---|
| 0 | Plan, workspace, parity harness | done |
| 1–6 | Sections 1–6 with parity suites green | done |
| 6b | Linux backend: written, reviewed, unit-tested and checked for the Pi targets; needs a Pi run (servo sweep, calibration file round trip, MCU reset) | written, unproven |
| 7 | PyO3 bindings: proxy list types that keep Python identity semantics; rerun parity through them | later |
| 8 | Quirk fixes (§6), on by default, tested against Python's own fixed code: Q24 + Q27 (`safe_offsets_file`), and everything `picrawler/picrawler.py` fixed (`library_fixes`: Q1, Q2, Q3, Q5–Q8, Q22, the offsets file in the `sudo` user's home) | done; the other quirks are kept |
| 9 | Rust motion examples and CLI | later |

## 9. Risks

- **libm differences**: results are bit-exact only against Python using the same libm. Cross-compiled binaries are fine (no compile-time folding); compare on the target.
- **robot_hat drift**: parity is pinned to robot_hat 2.5.x as installed by the setup script; a robot_hat update can legitimately break parity. Rerun layer B after updating it.
- **Hardware backend** is unproven until phase 6b acceptance on a real Pi.
