"""Tests for examples/voice_active_crawler.py: reply parsing and the
action thread. The voice assistant, the AI and the robot are stand-ins, so
these run anywhere (no microphone, servos or model)."""

import importlib.util
import sys
import threading
import time
import types
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent


class FakeCrawler:
    """Records actions; each takes `duration` seconds and notes whether two
    ever ran at the same time (Picrawler has no lock)."""

    def __init__(self, duration=0.0, fail_on=()):
        self.duration = duration
        self.fail_on = set(fail_on)
        self.done = []
        self.active = 0
        self.overlap = False
        self.lock = threading.Lock()

    def do_action(self, motion_name, step=1, speed=50):
        with self.lock:
            self.active += 1
            if self.active > 1:
                self.overlap = True
        try:
            time.sleep(self.duration)
            if motion_name in self.fail_on:
                raise OSError(121, "Remote I/O error")
            self.done.append(motion_name)
        finally:
            with self.lock:
                self.active -= 1


@pytest.fixture
def vac(monkeypatch):
    class FakeVoiceAssistant:
        def __init__(self, *args, **kwargs):
            pass

        def think(self, text, disable_image=False):
            return text

    class AISetupError(Exception):
        pass

    pkg = types.ModuleType("picrawler")
    pkg.Picrawler = FakeCrawler
    va = types.ModuleType("picrawler.voice_assistant")
    va.VoiceAssistant = FakeVoiceAssistant
    ai = types.ModuleType("picrawler.ai")
    ai.AISetupError = AISetupError
    monkeypatch.setitem(sys.modules, "picrawler", pkg)
    monkeypatch.setitem(sys.modules, "picrawler.voice_assistant", va)
    monkeypatch.setitem(sys.modules, "picrawler.ai", ai)
    spec = importlib.util.spec_from_file_location(
        "vac", ROOT / "examples" / "voice_active_crawler.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def make(vac, crawler):
    """A VoiceActiveCrawler with `crawler` as its robot, action thread
    started (what VoiceAssistant.run does through on_start)."""
    va = vac.VoiceActiveCrawler.__new__(vac.VoiceActiveCrawler)
    import queue
    va.action_queue = queue.Queue()
    va._action_thread = None
    va._action_running = False
    va.crawler = crawler
    va.on_start()
    crawler.done.clear()  # on_start sits
    return va


def run_round(va, reply):
    """What VoiceAssistant.main does with one reply (minus the speech)."""
    text = va.parse_response(reply)
    va.on_finish_a_round()
    return text


def finish(va, timeout=5):
    va.on_stop()
    if va._action_thread is not None:
        va._action_thread.join(timeout)


# ── parsing ──────────────────────────────────────────────────────────────


@pytest.mark.parametrize("reply, spoken, actions", [
    # the format the instructions ask for
    ("Hi there!\nACTIONS: wave, dance", "Hi there!", ["wave", "dance"]),
    ("Okay.\nACTIONS: forward", "Okay.", ["forward"]),
    # no actions: sit
    ("Just talking.", "Just talking.", ["sit"]),
    ("Hmm.\nACTIONS: ", "Hmm.", ["sit"]),
    ("Hmm.\nACTIONS: none", "Hmm.", ["sit"]),
    # what small local models write instead
    ("Hi!\nACTIONS: wave,dance", "Hi!", ["wave", "dance"]),
    ("Hi!\nACTIONS:wave", "Hi!", ["wave"]),
    ("Hi!\nActions: Wave, Push Up.", "Hi!", ["wave", "push_up"]),
    ("Hi!\n**ACTIONS:** wave", "Hi!", ["wave"]),
    ("Hi!\nACTIONS: [\"wave\", \"look_left\"]", "Hi!", ["wave", "look_left"]),
    ("Hi!\nACTION: sit", "Hi!", ["sit"]),
    ("Sure! ACTIONS: dance", "Sure!", ["dance"]),
    # text after the actions line is still spoken
    ("Hi!\nACTIONS: wave\nHave fun!", "Hi!\nHave fun!", ["wave"]),
    # "actions" in ordinary text is not the marker
    ("My favourite actions: dancing and waving.\nACTIONS: dance",
     "My favourite actions: dancing and waving.", ["dance"]),
])
def test_parse_response(vac, reply, spoken, actions):
    # `actions` are the motion names do_action gets (ACTION_MAP)
    crawler = FakeCrawler()
    va = make(vac, crawler)
    try:
        assert run_round(va, reply) == spoken
        assert crawler.done == actions + ["sit"]  # sit after the round
    finally:
        finish(va)


def test_unknown_actions_are_skipped(vac, capsys):
    crawler = FakeCrawler()
    va = make(vac, crawler)
    try:
        run_round(va, "Hi!\nACTIONS: fly, wave")
        assert crawler.done == ["wave", "sit"]
        assert "Unknown action: fly" in capsys.readouterr().out
    finally:
        finish(va)


# ── the action thread ────────────────────────────────────────────────────


def test_round_waits_for_the_last_action_to_finish(vac):
    # The robot must not sit while the last action is still moving.
    crawler = FakeCrawler(duration=0.4)
    va = make(vac, crawler)
    try:
        run_round(va, "Watch!\nACTIONS: dance")
        assert crawler.done == ["dance", "sit"]
        assert not crawler.overlap
    finally:
        finish(va)


def test_a_failing_action_does_not_hang_the_robot(vac, capsys):
    # A servo error in one action used to kill the action thread; the next
    # round then waited for the queue forever.
    crawler = FakeCrawler(fail_on={"wave"})
    va = make(vac, crawler)
    try:
        worker = threading.Thread(target=run_round, args=(va, "Hi!\nACTIONS: wave, dance"))
        worker.start()
        worker.join(5)
        assert not worker.is_alive(), "on_finish_a_round never returned"
        assert crawler.done == ["dance", "sit"]
        assert "Remote I/O error" in capsys.readouterr().out
        run_round(va, "Again!\nACTIONS: forward")
        assert crawler.done[-2:] == ["forward", "sit"]
    finally:
        finish(va)


def test_stop_waits_for_the_current_action(vac):
    # Ctrl-C: sit only after the running action ends; queued ones are dropped.
    crawler = FakeCrawler(duration=0.3)
    va = make(vac, crawler)
    va.parse_response("Hi!\nACTIONS: dance, wave, forward")
    time.sleep(0.1)  # dance is running
    va.on_stop()
    assert crawler.done == ["dance", "sit"]
    assert not crawler.overlap
    assert not va._action_thread.is_alive()
