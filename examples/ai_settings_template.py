# AI settings for the PiCrawler voice examples (21_voice_active_crawler_ai.py,
# 22_ai_chat_test.py, 23_ai_connection_test.py).
#
# Copy this file to ai_settings.py in the same folder and edit the copy:
#
#     cp ai_settings_template.py ai_settings.py
#
# ai_settings.py is ignored by git, so an API key in it stays on your Pi.
# Without ai_settings.py the examples use the defaults below.
#
# To switch provider for one run without editing the file:
#
#     sudo PICRAWLER_AI=claude python3 21_voice_active_crawler_ai.py

# Which AI answers:
#   "ollama"            - a local Ollama server (free, works offline)
#   "openai_compatible" - another local server: LM Studio, llama.cpp, vLLM... (free)
#   "claude"            - Anthropic's Claude API (needs an API key, costs money per use)
# If the local server is down you get an error; it never switches to Claude by itself.
AI_PROVIDER = "ollama"

# ── Local AI ──────────────────────────────────────────────────────────────
# Computer running Ollama: "localhost" for this Pi, or another computer's IP
# address on your network, like "192.168.1.50". (Ollama itself must listen on
# the network for that: start it with OLLAMA_HOST=0.0.0.0.)
LOCAL_HOST = "localhost"

# Model name, as the server knows it. Pull it first: `ollama pull llama3.2:3b`.
# On the Pi itself, small models (1-3B) respond at a usable speed; a PC can run
# larger ones, like "llama3.1:8b" or "qwen2.5:14b".
LOCAL_MODEL = "llama3.2:3b"

# Only for "openai_compatible": the server's address up to /v1. Common ports:
# Lemonade 13305, LM Studio 1234, llama.cpp 8080, vLLM 8000.
# The computer can be named by IP address or by its Tailscale name, which
# works both at home and away (see remote_ai_setup.md):
#   "http://192.168.1.50:13305/v1"
#   "http://gaming-pc:13305/v1"
LOCAL_BASE_URL = ""

# Only if your local server asks for a key (Lemonade: the LEMONADE_API_KEY you
# set on the PC).
LOCAL_API_KEY = ""

# ── Claude ────────────────────────────────────────────────────────────────
# Install the library once: sudo pip3 install anthropic --break-system-packages
#
# Model: "claude-haiku-5-5" is the cheapest ($0.10 in / $0.50 out per million
# tokens). "claude-sonnet-5-5" ($2 / $10) and "claude-opus-5-5" ($4 / $20)
# are more capable and cost more.
CLAUDE_MODEL = "claude-haiku-5-5"

# Your API key from https://platform.claude.com. Leave it empty to use the
# ANTHROPIC_API_KEY environment variable instead; note that sudo doesn't pass
# your environment or your own `ant auth login` sign-in to the examples.
CLAUDE_API_KEY = ""

# How hard Claude thinks before answering: "low", "medium", "high", "xhigh"
# or "max". "low" keeps spoken replies fast and cheap.
CLAUDE_EFFORT = "low"

# Upper limit on one reply, thinking included.
CLAUDE_MAX_TOKENS = 16000

# ── Both ──────────────────────────────────────────────────────────────────
# How many recent messages the AI remembers. The robot's instructions are
# always kept on top of these.
MAX_MESSAGES = 20
