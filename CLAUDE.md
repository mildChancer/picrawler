# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project overview

Picrawler is a Python library for controlling a 4-legged spider robot (SunFounder PiCrawler) on Raspberry Pi. The library handles inverse kinematics, gait generation, and servo control. Version 2.1.4.

## Build / install

Build uses `pyproject.toml` (setuptools, no `setup.py`). Install via pip:

```bash
sudo pip3 install ~/picrawler --break-system-packages
```

For development iteration:

```bash
sudo pip3 uninstall picrawler --break -y && sudo pip3 install . --break --no-deps --no-build-isolation
```

Tests: `python3 -m pytest tests -q` covers `picrawler/picrawler.py` (with a stand-in for `robot_hat`), `picrawler/ai.py`, `picrawler/offsets_file.py` and `examples/voice_active_crawler.py` only; the Rust port has its own tests under `rust/`. No linter or type-checker is configured. Dependencies: `robot_hat` (installed separately from source, 2.5.x branch), `readchar`.

## Architecture

```
picrawler/
  __init__.py          # Exports Picrawler class + __version__
  picrawler.py         # Core library (~650 lines)
  llm.py               # Re-exports LLM classes from robot_hat.llm
  ai.py                # Provider-agnostic AI: local (Ollama / OpenAI-compatible) or Claude
  offsets_file.py      # SafeFileDB: safe saving of the servo offsets file
  voice_assistant.py   # Re-exports VoiceAssistant from robot_hat.voice_assistant
  stt.py               # Re-exports STT from robot_hat.stt
  tts.py               # Re-exports TTS from robot_hat.tts
  version.py           # Version string (2.1.4)
examples/              # Numbered demo scripts (0-23; 0-20 matching online course)
  voice_active_crawler.py     # VoiceActiveCrawler class (base, not numbered)
  secret.py                   # API keys (git-ignored, create it yourself)
```

**`picrawler/picrawler.py`** — The single-file core:

- **`Picrawler(Robot)`** — Main class, extends `robot_hat.Robot`. Drives 12 servos (3 per leg × 4 legs) via PWM pins defined in `PIN_LIST`.
  - `coord2polar(coord)` / `polar2coord(angles)` — Inverse and forward kinematics converting between Cartesian leg-tip coordinates (x,y,z) and servo angles (alpha/beta/gamma).
  - `do_step(_step, speed)` — Execute one gait frame: either a list of 4 coordinate-tuples, or a named key into `self.step_list`. Returns the servo angles. `stand`/`sit` also update the tracked pose (`z_current`) and follow `stand_position`.
  - `do_action(motion_name, step, speed)` — Repeat a named MoveList action `step` times. Names accept spaces or underscores.
  - `set_angle(angles_list, speed)` — Low-level servo angle write with limit clamping.
  - `cali_helper_web(leg, pos, enter)` — Per-leg calibration adjustment, persists offsets to `~/.config/.picrawler.config`.

- **`Picrawler.MoveList(dict)`** — Inner class defining all gait patterns as `@property` methods. Each property returns a list of frames, where each frame is 4 `[x, y, z]` leg-tip coordinates. Key gaits: `stand`, `sit`, `forward`, `backward`, `turn_left`, `turn_right`, `wave`, `dance`, `push_up`, `look_left/right/up/down`, `turn_left_angle`, `turn_right_angle`. Uses two decorators:
  - `@check_stand` — Auto-prepends `stand` frames if the robot isn't standing.
  - `@normal_action(mode)` — Swaps leg order based on `stand_position` toggle (0 or 1), alternating the supporting vs. lifting legs each cycle.

- Leg ordering in coordinate lists: `[leg0, leg1, leg2, leg3]`.

## Key physical constants

Defined in `MoveList`: `LENGTH_SIDE = 77` (body width), `X_DEFAULT = 45`, `Y_DEFAULT = 45`, `Z_DEFAULT = -50` (standing height), `Z_UP = -30` (sitting/lifted height). All in mm.

## Voice assistant integration (new in 2.5)

`VoiceActiveCrawler` extends `robot_hat.voice_assistant.VoiceAssistant` to provide wake-word-driven AI conversation with action execution. It follows the same pattern as pidog's `VoiceActiveDog`.

### Lifecycle (inherited from VoiceAssistant)

Each conversation round: `before_listen` → wait for wake word → `on_wake` → record speech → `on_heard` → `before_think` → send to LLM → `parse_response` → `before_say` → TTS speaks → `after_say` → `on_finish_a_round`.

`parse_response(text)` splits the LLM response at the actions marker (`ACTIONS:` anywhere, or `Actions:`/`ACTION:`/`**ACTIONS:**` at a line start, since small local models drift from the format). Text before it and on later lines is spoken; the rest of the marker's line is comma-separated action names (`split_actions` lowercases, turns `_`, `-` and other punctuation into spaces; `none` means sit); if that line is empty, the lines below it are used as long as they hold only known actions. They are dispatched to `Picrawler.do_action()`. Actions run on a background thread so they don't block TTS. `Picrawler` has no lock, so the main thread only moves the robot after `_wait_actions_done` (which waits for `task_done`, not an empty queue) or after `on_stop` has stopped the running action between two frames (`StoppableCrawler`) and joined the action thread; an exception in one action is printed and the thread carries on. `after_say` is never called by SunFounder's `VoiceAssistant.main`; `on_finish_a_round` does the waiting and sitting.

### Supported actions

`forward`, `backward`, `turn left`, `turn right`, `sit`, `stand`, `wave`, `push up`, `dance`, `look left`, `look right`, `look up`, `look down` — mapped in `VoiceActiveCrawler.ACTION_MAP`.

### LLM backends

Re-exported from `robot_hat.llm`: `OpenAI`, `Ollama`, `Doubao`, `DeepSeek`, `Gemini`, `Grok`, `Qwen`. Each takes provider-specific kwargs (api_key, model, ip for Ollama, etc.).

### Choosing local AI or Claude (`picrawler/ai.py`)

`load_settings(path)` reads `examples/ai_settings.py` (git-ignored; copy `examples/ai_settings_template.py`), `make_llm(settings)` builds the provider, and `llm.check()` fails early with a plain-language `AISetupError`. `PICRAWLER_AI=ollama|openai_compatible|claude` overrides the provider for one run.

- `ollama` (default, `localhost`, `llama3.2:3b`) and `openai_compatible` (LM Studio, llama.cpp, vLLM via `LOCAL_BASE_URL`) wrap SunFounder's LLM classes. The wrappers keep the system instructions when history is trimmed (the base class drops them after `max_messages`; its Ollama class never trims) and drop the `think` field for OpenAI-style servers.
- `claude` uses the official `anthropic` SDK (optional dependency `picrawler[claude]`), default model `claude-haiku-5-5`, `output_config.effort` from `CLAUDE_EFFORT` (default `low`), no sampling parameters. History holds text only (no thinking blocks), so trimming old turns is safe. Failed or refused turns are rolled back.
- No automatic fallback: an unreachable local server is an error, never a switch to the paid API.
- AI errors (unreachable server, HTTP error replies, a connection dropped mid-answer, refused key) all become `AISetupError` and roll back the failed turn. `VoiceActiveCrawler.think` catches `AISetupError`, prints it, speaks `AI_ERROR_REPLY` and keeps listening; SunFounder's `VoiceAssistant.run` would otherwise stop the program on the first error.
- Local providers open a TCP connection (5 s timeout) before each request, so an asleep or offline AI computer fails fast with a reason instead of stalling. `diagnose(settings)` yields each step (name lookup, connect, server and model, test reply) for `examples/23_ai_connection_test.py`.

Tests: `python3 -m pytest tests -q` (fake Ollama, OpenAI-style and Claude servers; needs `sunfounder_voice_assistant` and `anthropic`, no Pi).

## Running examples

All examples must run on the Raspberry Pi with `sudo` (required by `robot_hat` for GPIO/servo access). Examples are numbered to match the online course at <https://docs.sunfounder.com/projects/pi-crawler/en/latest/python/play_with_python.html>.

```bash
# Core course examples (0-13)
sudo python3 examples/0_calibration.py       # Servo calibration
sudo python3 examples/1_move.py              # Basic movement
sudo python3 examples/2_keyboard_control.py  # W/A/S/D control
sudo python3 examples/3_sound_effect.py      # Sound effects
sudo python3 examples/4_avoid.py             # Obstacle avoidance
sudo python3 examples/5_display.py           # Camera display
sudo python3 examples/7_bull_fight.py        # Bull fight game
sudo python3 examples/9_do_step.py           # Custom step control

# Extended examples (14)
sudo python3 examples/14_preset_actions.py   # Pose demonstration

# STT/TTS demos (15-16)
sudo python3 examples/15_stt.py              # Speech-to-text
sudo python3 examples/16_tts.py              # Text-to-speech

# Voice AI (17-23)
sudo python3 examples/17_online_llm_test.py              # Text chat with OpenAI
sudo python3 examples/18_voice_active_crawler_gpt.py     # OpenAI GPT-4o
sudo python3 examples/19_voice_active_crawler_doubao.py  # Doubao (Chinese)
sudo python3 examples/20_voice_active_crawler_ollama.py  # Local Ollama
sudo python3 examples/21_voice_active_crawler_ai.py      # Local AI or Claude, per ai_settings.py
sudo python3 examples/22_ai_chat_test.py                 # Text chat to test ai_settings.py
sudo python3 examples/23_ai_connection_test.py           # Step-by-step check of the AI connection
```

`examples/remote_ai_setup.md` walks through running the model on a Windows PC (Lemonade) and reaching it from the Pi over Tailscale.

Create `examples/secret.py` with `OPENAI_API_KEY` (17, 18) and/or `DOUBAO_API_KEY` (19) before running examples 17-19. Examples 21-23 read `examples/ai_settings.py` instead.

## Calibration data

Servo offset calibration is stored at `~/.config/.picrawler.config` in the home of the user who runs the program, also under `sudo` (via `SUDO_USER`). A calibration that older versions saved in root's home is copied over on start (`offsets_file.migrate_offsets`; not when `OFFSET_FILE` is set to another path). The file is read/written by `robot_hat.Robot` via the `db` parameter passed to `super().__init__()`.

`Picrawler` makes `Robot.__init__` build `picrawler.offsets_file.SafeFileDB` instead of robot_hat's `fileDB` (same format and results). Saving writes a temporary file next to it, fsyncs and renames it, so a power cut or full SD card can't empty the file. The ownership fix-up changes the mode and owner of the offsets file itself, plus any folders it just created, with direct system calls (no `sudo chown -R` of `~/.config` through a shell; symbolic links are not followed). `Picrawler.SAFE_OFFSET_FILE = False` restores the original.

## Rust port and the Python it is compared with

The Rust port (`rust/`, plan in `rust/PLAN.md`) matches two versions of the Python, chosen by `crawler::Fixes`: by default the current `picrawler/picrawler.py`, and with `Fixes::ORIGINAL` a frozen copy from before the gait and calibration fixes, `rust/parity/reference/picrawler.py` (don't edit it). The parity suite `library` compares against the current library, the others against the copy. **So a behaviour change in `picrawler/picrawler.py` needs the same change in `rust/picrawler/src/crawler.rs` or `gait.rs`**, then `python3 rust/parity/py/run.py --write-fixtures`. `tests/test_picrawler.py` compares the two Python versions with each other.
