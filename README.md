# Picrawler

Picrawler Python library and examples for Raspberry Pi.

Quick Links:

- [Picrawler](#picrawler)
  - [Docs](#docs)
  - [Installation](#installation)
    - [install tool](#install-tool)
    - [robot-hat library](#robot-hat-library)
    - [vilib library](#vilib-library)
    - [picrawler library](#picrawler-library)
  - [About SunFounder](#about-sunfounder)
  - [Contact us](#contact-us)

----------------------------------------------

## Docs

- <https://docs.sunfounder.com/projects/pi-crawler/en/latest/>

----------------------------------------------

## Installation

- <https://docs.sunfounder.com/projects/pi-crawler/en/latest/python/python_start/install_all_modules.html>

### install tool

```bash
sudo apt install git python3-pip python3-setuptools python3-smbus
```

### robot-hat library

```bash
cd ~/
git clone -b 2.5.x --depth=1 https://github.com/sunfounder/robot-hat.git
cd robot-hat
sudo python3 install.py
```

### vilib library

```bash
cd ~/
git clone --depth=1 https://github.com/sunfounder/vilib.git
cd vilib
sudo python3 install.py
```

### picrawler library

```bash
cd ~/
git clone --depth=1 https://github.com/sunfounder/picrawler.git
sudo pip3 install ~/picrawler --break-system-packages
```

#### Leaner copy on the Pi (optional)

A full clone is fine: `pip3 install` only installs the `picrawler/` folder (about 120 KB), so
the tests (`tests/`) and the Rust port (`rust/`) are never part of what the robot runs. They
just take about 4 MB in `~/picrawler`.

To leave them out of the folder as well, clone only what the robot needs: the library,
the examples, the control app and the files at the top level (including `pyproject.toml`,
which `pip3 install` needs). This uses git's sparse checkout (Raspberry Pi OS Bookworm or
newer):

```bash
cd ~/
git clone --depth=1 --filter=blob:none --sparse https://github.com/mildChancer/picrawler.git
cd picrawler
git sparse-checkout set picrawler examples picrawler-control
sudo pip3 install ~/picrawler --break-system-packages
```

`git pull` updates it as usual and keeps skipping `tests/` and `rust/`. To slim down a full
clone you already have, run the `git sparse-checkout set` line inside it. To get everything
back:

```bash
cd ~/picrawler
git sparse-checkout disable
```

----------------------------------------------

## Examples

Run examples with `sudo` (required for GPIO/servo access):

```bash
sudo python3 ~/picrawler/examples/1_move.py
```

| # | Example | Description |
|---|---------|-------------|
| 0 | `0_calibration.py` | Servo calibration helper |
| 1 | `1_move.py` | Basic movement control |
| 2 | `2_keyboard_control.py` | W/A/S/D keyboard control |
| 3 | `3_sound_effect.py` | Play sound effects |
| 4 | `4_avoid.py` | Obstacle avoidance with ultrasonic |
| 5 | `5_display.py` | Camera / computer vision display |
| 6 | `6_record_video.py` | Record video from camera |
| 7 | `7_bull_fight.py` | Bull fight interactive game |
| 8 | `8_treasure_hunt.py` | Treasure hunt game |
| 9 | `9_do_step.py` | Custom step coordinate control |
| 10 | `10_do_single_leg.py` | Adjust single leg posture |
| 11 | `11_record_new_step.py` | Record custom steps via keyboard |
| 12 | `12_twist.py` | Twist / body rotation |
| 13 | `13_emotional_robot.py` | Emotional expression robot |
| 14 | `14_preset_actions.py` | Pose demonstration (wave, nod, etc.) |
| 15 | `15_stt.py` | Speech-to-text demo |
| 16 | `16_tts.py` | Text-to-speech demo |
| 17 | `17_online_llm_test.py` | Text chat with an online LLM |
| 18 | `18_voice_active_crawler_gpt.py` | Voice AI with OpenAI GPT |
| 19 | `19_voice_active_crawler_doubao.py` | Voice AI with Doubao (Chinese) |
| 20 | `20_voice_active_crawler_ollama.py` | Voice AI with Ollama (local) |
| 21 | `21_voice_active_crawler_ai.py` | Voice AI with a local model or Claude, set in `ai_settings.py` |
| 22 | `22_ai_chat_test.py` | Text chat to test `ai_settings.py` |
| 23 | `23_ai_connection_test.py` | Step-by-step check of the AI connection |
| | `servo_zeroing.py` | Servo zeroing utility (not numbered) |

### API keys

Examples 17, 18 and 19 read their API key from `examples/secret.py`. This file is
not part of the repository (git ignores it), so create it yourself with the keys you need:

```python
OPENAI_API_KEY = "your-openai-key"   # examples 17 and 18
DOUBAO_API_KEY = "your-doubao-key"   # example 19
```

Examples 21 to 23 read `examples/ai_settings.py` instead: copy `examples/ai_settings_template.py`
to that name and edit it. To run the model on another computer, see
[examples/remote_ai_setup.md](examples/remote_ai_setup.md).

----------------------------------------------

## About SunFounder

SunFounder is a technology company focused on Raspberry Pi and Arduino open source community development. Committed to the promotion of open source culture, we strives to bring the fun of electronics making to people all around the world and enable everyone to be a maker. Our products include learning kits, development boards, robots, sensor modules and development tools. In addition to high quality products, SunFounder also offers video tutorials to help you make your own project. If you have interest in open source or making something cool, welcome to join us!

----------------------------------------------

## Contact us

website:
    www.sunfounder.com

E-mail:
    service@sunfounder.com, support@sunfounder.com
