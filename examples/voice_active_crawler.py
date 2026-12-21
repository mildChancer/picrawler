from picrawler.voice_assistant import VoiceAssistant
from picrawler import Picrawler
from picrawler.ai import AISetupError
import time
import queue
import re
import threading


class ActionStopped(Exception):
    """Raised inside a running action to stop it early."""


class StoppableCrawler(Picrawler):
    """Picrawler whose current action can be stopped between two frames."""

    def __init__(self, *args, **kwargs):
        self.stop_event = threading.Event()
        super().__init__(*args, **kwargs)

    def do_step(self, *args, **kwargs):
        if self.stop_event.is_set():
            raise ActionStopped()
        return super().do_step(*args, **kwargs)


class VoiceActiveCrawler(VoiceAssistant):

    ACTION_MAP = {
        "forward":      ("do_action", {"motion_name": "forward", "step": 1, "speed": 80}),
        "backward":     ("do_action", {"motion_name": "backward", "step": 1, "speed": 80}),
        "turn left":    ("do_action", {"motion_name": "turn left", "step": 1, "speed": 80}),
        "turn right":   ("do_action", {"motion_name": "turn right", "step": 1, "speed": 80}),
        "sit":          ("do_action", {"motion_name": "sit", "step": 1, "speed": 50}),
        "stand":        ("do_action", {"motion_name": "stand", "step": 1, "speed": 50}),
        "wave":         ("do_action", {"motion_name": "wave", "step": 1, "speed": 60}),
        "push up":      ("do_action", {"motion_name": "push_up", "step": 1, "speed": 50}),
        "dance":        ("do_action", {"motion_name": "dance", "step": 1, "speed": 80}),
        "look left":    ("do_action", {"motion_name": "look_left", "step": 1, "speed": 60}),
        "look right":   ("do_action", {"motion_name": "look_right", "step": 1, "speed": 60}),
        "look up":      ("do_action", {"motion_name": "look_up", "step": 1, "speed": 60}),
        "look down":    ("do_action", {"motion_name": "look_down", "step": 1, "speed": 60}),
    }

    def __init__(self, *args, **kwargs):
        self.action_queue = queue.Queue()
        self._action_thread = None
        self._action_running = False
        try:
            super().__init__(*args, **kwargs)
        except Exception as e:
            self._handle_init_error(e)
            raise
        self._init_crawler()

    @staticmethod
    def _handle_init_error(error):
        err_msg = str(error)
        if 'PortAudioError' in type(error).__name__ or 'query_devices' in err_msg:
            print("=" * 55)
            print("  No microphone detected!")
            print("  The voice assistant requires a microphone for")
            print("  speech recognition and wake word detection.")
            print()
            print("  Options:")
            print("  1. Connect a USB microphone to the Raspberry Pi")
            print("  2. Connect an I2S MEMS mic and enable it:")
            print("     Edit /boot/firmware/config.txt")
            print('     Uncomment: dtparam=i2s=on')
            print("=" * 55)
        else:
            print(f"VoiceActiveCrawler init failed: {err_msg}")

    def _init_crawler(self):
        try:
            self.crawler = StoppableCrawler()
            time.sleep(1)
        except Exception as e:
            raise RuntimeError(f"Failed to initialize Picrawler: {e}")

    # ── lifecycle overrides ──────────────────────────────────────────

    def on_start(self):
        self._action_running = True
        self._action_thread = threading.Thread(
            target=self._action_handler, daemon=True
        )
        self._action_thread.start()
        self.crawler.do_action("sit", speed=50)

    def before_listen(self):
        self.crawler.do_action("sit", speed=50)

    def on_wake(self):
        pass

    def on_heard(self, text):
        pass

    def before_think(self, text):
        pass

    # Spoken when the AI can't answer (its computer is asleep, the network
    # dropped, a key is wrong...). The robot then keeps listening, instead of
    # the whole program stopping on the error.
    AI_ERROR_REPLY = "Sorry, I can't reach my AI right now."

    def think(self, text, disable_image=False):
        try:
            return super().think(text, disable_image=disable_image)
        except AISetupError as e:
            print(f"\033[31mAI problem: {e}\033[m", flush=True)
            return self.AI_ERROR_REPLY

    # Where the actions start: "ACTIONS:" anywhere, or "Actions:", "ACTION:",
    # "**ACTIONS:**" and the like at the start of a line. Small local models
    # rarely keep to the exact "ACTIONS: a, b" format.
    ACTIONS_MARKER = re.compile(
        r"^[ \t*_#>-]*actions?[ \t*_]*[:：]|(?-i:\bACTIONS?)[ \t*_]*[:：]",
        re.IGNORECASE | re.MULTILINE)
    # Words that mean "no action" (the robot sits).
    NO_ACTION = {"", "none", "stop", "nothing", "no action", "n a"}

    @classmethod
    def split_actions(cls, line):
        """'Wave, push_up.' -> ['wave', 'push up']: split on commas (also
        Chinese ones), lower case, everything but letters and digits as a
        space ('push-up', '[push_up]' and '- push up' are all 'push up')."""
        actions = []
        for part in re.split(r"[,，、]", line):
            name = re.sub(r"[\W_]+", " ", part).strip().lower()
            if name not in cls.NO_ACTION:
                actions.append(name)
        return actions

    @classmethod
    def _actions_below(cls, text):
        """Take the leading lines that hold only known actions off `text`:
        ('wave, dance', the remaining text)."""
        found = []
        lines = text.split("\n")
        while lines:
            names = cls.split_actions(lines[0])
            if lines[0].strip() and not (names and all(n in cls.ACTION_MAP for n in names)):
                break
            found += names
            lines.pop(0)
        return ", ".join(found), "\n".join(lines)

    def parse_response(self, text):
        """Split the AI's reply into the words to say and the actions to do.
        The actions are the rest of the line after the marker; any text on
        later lines is still spoken. If nothing follows the marker on its
        line, the lines below it are the actions as long as they hold only
        known ones."""
        text = text.strip()
        match = self.ACTIONS_MARKER.search(text)
        if match is None:
            response_text, actions_line = text, ""
        else:
            actions_line, _, rest = text[match.end():].partition("\n")
            if not re.sub(r"[\W_]+", "", actions_line):
                actions_line, rest = self._actions_below(rest)
            parts = (text[:match.start()].strip(), rest.strip())
            response_text = "\n".join(p for p in parts if p)

        actions = self.split_actions(actions_line) or ['stop']
        for action in actions:
            self.action_queue.put(action)

        return response_text

    def before_say(self, text):
        pass

    def after_say(self, text):
        self._wait_actions_done()
        self.crawler.do_action("sit", speed=50)

    def on_finish_a_round(self):
        self._wait_actions_done()
        self.crawler.do_action("sit", speed=50)

    def on_stop(self):
        # The action thread stops taking queued actions once this flag is
        # off, and stop_event ends the running one before its next frame.
        # Only then sit: two threads must never move the robot at once.
        self._action_running = False
        if self._action_thread is not None:
            self.crawler.stop_event.set()
            self._action_thread.join(timeout=10)
            if self._action_thread.is_alive():
                print("An action is still running; not sitting down.")
                return
            self.crawler.stop_event.clear()
        self.crawler.do_action("sit", speed=50)

    # ── action dispatch ──────────────────────────────────────────────

    def _action_handler(self):
        while self._action_running:
            try:
                action = self.action_queue.get(timeout=0.5)
            except queue.Empty:
                continue
            try:
                if not self._action_running:
                    pass  # stopping: skip it
                elif action == 'stop':
                    self.crawler.do_action("sit", speed=50)
                elif action in self.ACTION_MAP:
                    method_name, kwargs = self.ACTION_MAP[action]
                    getattr(self.crawler, method_name)(**kwargs)
                else:
                    print(f"Unknown action: {action}")
            except ActionStopped:
                pass
            except Exception as e:
                # A servo or I2C error in one action must not end the action
                # thread: the robot would then wait for it forever.
                print(f"\033[31mAction '{action}' failed: {e}\033[m", flush=True)
            finally:
                self.action_queue.task_done()

    def _wait_actions_done(self):
        """Wait until every queued action has finished (not just been taken
        off the queue), so the robot never gets two movements at once."""
        q = self.action_queue
        with q.all_tasks_done:
            while (q.unfinished_tasks and self._action_thread is not None
                   and self._action_thread.is_alive()):
                q.all_tasks_done.wait(0.1)
