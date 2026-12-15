"""Check, step by step, that the Pi can reach the AI set in ai_settings.py.

Each step is printed with OK or FAILED, and the first failure says what to
fix. Useful when the AI runs on another computer, at home or over Tailscale:

    sudo python3 23_ai_connection_test.py

For Claude, add --chat to also ask for a one-word test reply (costs a tiny
amount); for a local AI the test reply is always included.
"""

import os
import sys

from picrawler.ai import diagnose, load_settings

HERE = os.path.dirname(os.path.abspath(__file__))

try:
    settings = load_settings(os.path.join(HERE, "ai_settings.py"))
except ValueError as e:
    sys.exit(f"FAILED  Settings: {e}")

chat = True if "--chat" in sys.argv[1:] else None
all_ok = True
for ok, step, detail in diagnose(settings, chat=chat):
    print(f"{'OK    ' if ok else 'FAILED'}  {step}: {detail}", flush=True)
    all_ok = all_ok and ok

print("")
print("Everything works." if all_ok else "Fix the failed step above, then run this again.")
sys.exit(0 if all_ok else 1)
