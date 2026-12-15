"""Chat with the configured AI by keyboard, to test ai_settings.py.

No microphone, speaker or servos are used, so this is a quick way to check
that the local server or the Claude key works before running the voice example:

    sudo python3 22_ai_chat_test.py
    sudo PICRAWLER_AI=claude python3 22_ai_chat_test.py
"""

import os
import sys

from picrawler.ai import AISetupError, load_settings, make_llm

HERE = os.path.dirname(os.path.abspath(__file__))
try:
    settings = load_settings(os.path.join(HERE, "ai_settings.py"))
    provider = settings["AI_PROVIDER"]
    model = settings["CLAUDE_MODEL"] if provider == "claude" else settings["LOCAL_MODEL"]
    print(f"AI: {provider}, model {model}")
    llm = make_llm(settings)
    llm.check()
except (AISetupError, ValueError) as e:
    sys.exit(f"AI setup problem: {e}")

llm.set_instructions("You are a helpful assistant. Keep answers short.")
print("Type a message, or press Ctrl+C to quit.")

while True:
    try:
        text = input(">>> ").strip()
    except (EOFError, KeyboardInterrupt):
        print("")
        break
    if not text:
        continue
    try:
        llm.print_stream(llm.prompt(text, stream=True))
    except AISetupError as e:
        print(f"AI problem: {e}")
