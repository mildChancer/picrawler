"""Choose the AI behind the voice assistant: a local model or Claude.

Three providers, picked in one settings file (see examples/ai_settings_template.py):

- ``ollama``: a local Ollama server, on the Pi or another computer on the network.
- ``openai_compatible``: any local server with an OpenAI-style chat API
  (LM Studio, llama.cpp ``llama-server``, vLLM, ...).
- ``claude``: Anthropic's Claude API (needs an API key; costs money per use).

Every provider has the interface VoiceAssistant expects: ``set_instructions``,
``set_welcome``, ``set_max_messages``, ``prompt(text, image_path=None,
stream=False, **kwargs)`` and ``messages``. Each also has ``check()``, which
fails early with a clear message when the server, the model or the key is
missing.

There is no automatic fallback between providers: if the local server can't
be reached you get an error, never a silent switch to the paid API.

Example::

    from picrawler.ai import load_settings, make_llm
    settings = load_settings("ai_settings.py")
    llm = make_llm(settings)
    llm.check()
"""

import base64
import ipaddress
import os
import runpy
import socket
import sys
import time
from urllib.parse import urlsplit

__all__ = [
    "AISetupError",
    "DEFAULTS",
    "PROVIDERS",
    "Claude",
    "diagnose",
    "load_settings",
    "make_llm",
]

PROVIDERS = ("ollama", "openai_compatible", "claude")

# Every setting and its default. A settings file may set any of these; a name
# that isn't listed here is reported as a typo instead of being ignored.
DEFAULTS = {
    "AI_PROVIDER": "ollama",
    # Local AI (ollama, openai_compatible)
    "LOCAL_HOST": "localhost",
    "LOCAL_MODEL": "llama3.2:3b",
    "LOCAL_BASE_URL": "",
    "LOCAL_API_KEY": "",
    # Claude
    "CLAUDE_MODEL": "claude-haiku-5-5",
    "CLAUDE_API_KEY": "",
    "CLAUDE_EFFORT": "low",
    "CLAUDE_MAX_TOKENS": 16000,
    # Conversation memory: how many recent user/assistant messages to send.
    # The instructions are always kept on top of these.
    "MAX_MESSAGES": 20,
}

# Environment variable that overrides AI_PROVIDER for one run, e.g.
#   sudo PICRAWLER_AI=claude python3 21_voice_active_crawler_ai.py
PROVIDER_ENV = "PICRAWLER_AI"

CLAUDE_EFFORTS = ("low", "medium", "high", "xhigh", "max")


class AISetupError(RuntimeError):
    """The AI can't be used as configured (server down, model missing, no key)."""


# ── settings ─────────────────────────────────────────────────────────────


def load_settings(path=None, environ=None):
    """Read AI settings from a Python file of NAME = value lines.

    Args:
        path: The settings file. A missing file is fine: every setting then
            keeps its default (local Ollama on this Pi). ``None`` means no file.
        environ: The environment to read ``PICRAWLER_AI`` from
            (default ``os.environ``).

    Returns:
        dict: Every name in DEFAULTS with its value.

    Raises:
        ValueError: The file sets an unknown name, or a value is invalid.
    """
    settings = dict(DEFAULTS)
    if path is not None and os.path.exists(path):
        try:
            values = runpy.run_path(path)
        except SyntaxError as e:
            raise ValueError(
                f"{path}, line {e.lineno}: this line isn't valid. Text values need "
                f"quotes, like LOCAL_HOST = \"192.168.1.50\"."
            ) from e
        except Exception as e:
            raise ValueError(f"Can't read {path}: {type(e).__name__}: {e}") from e
        names = {k: v for k, v in values.items() if k.isupper() and not k.startswith("_")}
        unknown = sorted(set(names) - set(DEFAULTS))
        if unknown:
            raise ValueError(
                f"Unknown setting(s) in {path}: {', '.join(unknown)}. "
                f"Known settings: {', '.join(DEFAULTS)}"
            )
        settings.update(names)
    environ = os.environ if environ is None else environ
    override = environ.get(PROVIDER_ENV, "").strip()
    if override:
        settings["AI_PROVIDER"] = override
    _validate(settings)
    return settings


_TEXT_SETTINGS = (
    "AI_PROVIDER", "LOCAL_HOST", "LOCAL_MODEL", "LOCAL_BASE_URL", "LOCAL_API_KEY",
    "CLAUDE_MODEL", "CLAUDE_API_KEY", "CLAUDE_EFFORT",
)


def _is_ipv6(host):
    try:
        return ipaddress.ip_address(host).version == 6
    except ValueError:
        return False


def _url_host(host):
    """A host name as it goes in a URL (IPv6 addresses need brackets)."""
    return f"[{host}]" if _is_ipv6(host) else host


def _validate(settings):
    for name in _TEXT_SETTINGS:
        if not isinstance(settings[name], str):
            raise ValueError(
                f"{name} must be text in quotes, like {name} = \"...\", "
                f"not {settings[name]!r}"
            )
    provider = settings["AI_PROVIDER"]
    if provider not in PROVIDERS:
        raise ValueError(
            f"AI_PROVIDER is {provider!r}; use one of: {', '.join(PROVIDERS)}"
        )
    if provider == "openai_compatible" and not settings["LOCAL_BASE_URL"]:
        raise ValueError(
            "AI_PROVIDER 'openai_compatible' needs LOCAL_BASE_URL, for example "
            "'http://192.168.1.50:13305/v1' (Lemonade) or "
            "'http://192.168.1.50:1234/v1' (LM Studio)"
        )
    host = settings["LOCAL_HOST"].strip()
    if provider == "ollama" and (
        not host or "/" in host or (":" in host and not _is_ipv6(host))
    ):
        raise ValueError(
            f"LOCAL_HOST is {settings['LOCAL_HOST']!r}; give only the computer's name "
            f"or IP address, like \"192.168.1.50\". Ollama's port (11434) is added "
            f"for you."
        )
    url = settings["LOCAL_BASE_URL"]
    if url:
        parts = urlsplit(url)
        try:
            parts.port
            bad_port = False
        except ValueError:
            bad_port = True
        if parts.scheme not in ("http", "https") or not parts.hostname or bad_port:
            raise ValueError(
                f"LOCAL_BASE_URL is {url!r}; write the whole address with http:// and "
                f"the port, like \"http://192.168.1.50:13305/v1\""
            )
    if provider != "claude" and not settings["LOCAL_MODEL"].strip():
        raise ValueError("LOCAL_MODEL is empty; set the model name the server uses")
    if provider == "claude" and not settings["CLAUDE_MODEL"].strip():
        raise ValueError("CLAUDE_MODEL is empty; for example \"claude-haiku-5-5\"")
    if settings["CLAUDE_EFFORT"] not in CLAUDE_EFFORTS:
        raise ValueError(
            f"CLAUDE_EFFORT is {settings['CLAUDE_EFFORT']!r}; use one of: "
            f"{', '.join(CLAUDE_EFFORTS)}"
        )
    for name in ("MAX_MESSAGES", "CLAUDE_MAX_TOKENS"):
        value = settings[name]
        if not isinstance(value, int) or isinstance(value, bool) or value < 1:
            raise ValueError(f"{name} must be a whole number of at least 1, not {value!r}")


def make_llm(settings=None):
    """Build the language model the settings ask for.

    Args:
        settings: A dict from ``load_settings`` (default: all defaults).

    Returns:
        An object VoiceAssistant accepts as its ``llm``.
    """
    if settings is None:
        settings = dict(DEFAULTS)
    else:
        settings = {**DEFAULTS, **settings}
    _validate(settings)
    provider = settings["AI_PROVIDER"]
    if provider == "claude":
        return Claude(
            model=settings["CLAUDE_MODEL"],
            api_key=settings["CLAUDE_API_KEY"] or None,
            effort=settings["CLAUDE_EFFORT"],
            max_tokens=settings["CLAUDE_MAX_TOKENS"],
            max_messages=settings["MAX_MESSAGES"],
        )
    if provider == "ollama":
        cls = _local_classes()[0]
        return cls(
            ip=settings["LOCAL_HOST"].strip(),
            model=settings["LOCAL_MODEL"],
            api_key=settings["LOCAL_API_KEY"] or "ollama",
            max_messages=settings["MAX_MESSAGES"],
        )
    cls = _local_classes()[1]
    return cls(
        base_url=settings["LOCAL_BASE_URL"].rstrip("/"),
        model=settings["LOCAL_MODEL"],
        api_key=settings["LOCAL_API_KEY"] or "local",
        max_messages=settings["MAX_MESSAGES"],
    )


# ── reaching a server over the network ──────────────────────────────────

# How long to wait for the AI computer to accept a connection. A computer
# that is off, asleep or not on Tailscale would otherwise stall the robot for
# about two minutes before the error shows.
CONNECT_TIMEOUT = 5

_TAILSCALE_NET = ipaddress.ip_network("100.64.0.0/10")


def _host_port(url):
    parts = urlsplit(url)
    port = parts.port or (443 if parts.scheme == "https" else 80)
    return parts.hostname or "", port


def _looks_like_tailscale(host):
    if host.endswith(".ts.net"):
        return True
    try:
        return ipaddress.ip_address(host) in _TAILSCALE_NET
    except ValueError:
        return False


def _network_hint(host):
    hint = ""
    if _looks_like_tailscale(host) or "." not in host:
        hint = (
            " If you connect over Tailscale, check that it is on and signed in on "
            "both the Pi and the AI computer: run `tailscale status` on the Pi."
        )
    return hint


def _connect(host, port, timeout=CONNECT_TIMEOUT):
    """Open and close a TCP connection, raising AISetupError with the reason."""
    where = f"{host}:{port}"
    try:
        infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    except socket.gaierror as e:
        raise AISetupError(
            f"Can't find a computer named '{host}'. Check LOCAL_HOST or "
            f"LOCAL_BASE_URL.{_network_hint(host)}"
        ) from e
    last = OSError("no address found")
    for family, socktype, proto, _, addr in infos:
        try:
            with socket.socket(family, socktype, proto) as s:
                s.settimeout(timeout)
                s.connect(addr)
            return
        except OSError as e:
            last = e
    if isinstance(last, socket.timeout):
        raise AISetupError(
            f"The AI computer at {where} didn't answer within {timeout} seconds. "
            f"It may be off or asleep, or its firewall may be blocking port {port}."
            f"{_network_hint(host)}"
        ) from last
    if isinstance(last, ConnectionRefusedError):
        raise AISetupError(
            f"The computer at {host} is reachable, but nothing accepts connections "
            f"on port {port}. Is the AI server running, and is it set to accept "
            f"connections from other devices (Lemonade: `lemonade config set "
            f"host=0.0.0.0`; Ollama: OLLAMA_HOST=0.0.0.0)?"
        ) from last
    raise AISetupError(
        f"Can't connect to {where}: {last}.{_network_hint(host)}"
    ) from last


def _server_url(settings):
    if settings["AI_PROVIDER"] == "ollama":
        return f"http://{_url_host(settings['LOCAL_HOST'].strip())}:11434"
    return settings["LOCAL_BASE_URL"].rstrip("/")


def diagnose(settings, chat=None):
    """Check each step from the Pi to the AI, stopping at the first problem.

    Args:
        settings: A dict from ``load_settings``.
        chat: Also ask for a one-word test reply. ``None`` means yes for a
            local AI and no for Claude, where a reply costs a little money.

    Yields:
        (ok, step, detail) for each step checked.
    """
    settings = {**DEFAULTS, **settings}
    provider = settings["AI_PROVIDER"]
    if chat is None:
        chat = provider != "claude"

    if provider == "claude":
        yield True, "Settings", f"Claude API, model {settings['CLAUDE_MODEL']}"
        try:
            llm = make_llm(settings)
            llm.check()
        except AISetupError as e:
            yield False, "API key and model", str(e)
            return
        yield True, "API key and model", "the key works and the model exists"
    else:
        url = _server_url(settings)
        host, port = _host_port(url)
        yield True, "Settings", f"{provider} server at {url}, model {settings['LOCAL_MODEL']}"

        try:
            infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
        except socket.gaierror:
            yield False, "Find the AI computer", (
                f"Can't find a computer named '{host}'. Check the name or IP "
                f"address in your settings.{_network_hint(host)}"
            )
            return
        addresses = sorted({info[4][0] for info in infos})
        detail = f"'{host}' is {', '.join(addresses)}"
        if any(_looks_like_tailscale(a) for a in addresses):
            detail += " (a Tailscale address)"
        yield True, "Find the AI computer", detail

        try:
            _connect(host, port)
        except AISetupError as e:
            yield False, "Connect", str(e)
            return
        yield True, "Connect", f"port {port} accepts connections"

        try:
            llm = make_llm(settings)
            llm.check()
        except AISetupError as e:
            yield False, "Server and model", str(e)
            return
        yield True, "Server and model", f"the server answers and has '{settings['LOCAL_MODEL']}'"

    if not chat:
        return
    try:
        start = time.monotonic()
        reply = "".join(
            piece for piece in llm.prompt("Reply with only the word: ready", stream=True) if piece
        ).strip()
        seconds = time.monotonic() - start
    except Exception as e:  # any failure here is the answer the user needs
        yield False, "Test reply", f"{type(e).__name__}: {e}"
        return
    if not reply:
        yield False, "Test reply", "the model answered with no text"
        return
    shown = reply if len(reply) <= 80 else reply[:77] + "..."
    yield True, "Test reply", f"{shown!r} in {seconds:.1f} s"


# ── conversation history ─────────────────────────────────────────────────


def _trim(messages, limit):
    """Keep every system message and the newest ``limit`` other messages.

    When old messages are cut, the kept part starts at a user message, so half
    of an old exchange isn't left behind. An opening greeting stays until then.
    """
    system = [m for m in messages if m.get("role") == "system"]
    rest = [m for m in messages if m.get("role") != "system"]
    if len(rest) > limit:
        rest = rest[len(rest) - limit:]
        while rest and rest[0].get("role") != "user":
            rest.pop(0)
    return system + rest


# ── local providers ──────────────────────────────────────────────────────

_LOCAL = None


def _local_classes():
    """Define the local providers on first use.

    They build on SunFounder's LLM classes, which are imported only when a
    local provider is chosen.
    """
    global _LOCAL
    if _LOCAL is not None:
        return _LOCAL

    try:
        import requests
        from sunfounder_voice_assistant.llm import LLM, Ollama
    except ImportError as e:
        raise AISetupError(
            f"A local AI needs SunFounder's voice assistant library, which comes "
            f"with robot_hat ({e}). Install robot_hat as in the PiCrawler guide."
        ) from e

    class _LocalMixin:
        # SunFounder's base class drops the oldest message once the history is
        # full, and the oldest is the system instructions; its Ollama class
        # never trims at all. Here the instructions always stay and only old
        # chat turns are dropped.
        def __init__(self, *args, max_messages=DEFAULTS["MAX_MESSAGES"], **kwargs):
            super().__init__(*args, max_messages=sys.maxsize, **kwargs)
            self.history_limit = max_messages

        def set_max_messages(self, max_messages):
            self.history_limit = max_messages

        def add_message(self, role, content, image_path=None):
            super().add_message(role, content, image_path)
            self.messages[:] = _trim(self.messages, self.history_limit)

        def set_instructions(self, instructions):
            # Replace earlier instructions instead of stacking them.
            self.messages[:] = [m for m in self.messages if m.get("role") != "system"]
            self.messages.insert(0, {"role": "system", "content": instructions})

        def _request_kwargs(self, kwargs):
            return kwargs

        def chat(self, stream=False, **kwargs):
            # SunFounder's class reads an error reply as an empty answer, or
            # fails on an error it can't parse; say what the server said.
            response = super().chat(stream, **kwargs)
            if response.status_code in (401, 403):
                raise AISetupError(
                    f"The AI server at {self.url} refused the API key (HTTP "
                    f"{response.status_code}). Set LOCAL_API_KEY to the same value "
                    f"as the server's key (Lemonade: LEMONADE_API_KEY)."
                )
            if response.status_code >= 400:
                raise AISetupError(
                    f"The AI server at {self.url} answered HTTP "
                    f"{response.status_code}: {response.text[:300]}"
                )
            return response

        def _guard(self, pieces, before):
            # Turn a dropped connection, or an error the server sends in the
            # middle of an answer, into AISetupError and forget the turn.
            try:
                yield from pieces
            except requests.RequestException as e:
                self.messages[:] = before
                raise AISetupError(
                    f"Lost the connection to the AI server at {self.url} while it "
                    f"was answering ({type(e).__name__})."
                ) from e
            except Exception as e:
                if type(e) is not Exception:  # SunFounder raises plain Exception
                    raise
                self.messages[:] = before
                raise AISetupError(f"The AI server at {self.url} reported: {e}") from e

        def prompt(self, msg, image_path=None, stream=False, **kwargs):
            # Fail within seconds if the AI computer is off, asleep or offline.
            try:
                _connect(*_host_port(self.url))
            except AISetupError as e:
                raise AISetupError(
                    f"{e} (Not switching to Claude: there is no automatic fallback.)"
                ) from e.__cause__
            if isinstance(msg, list):
                msg = list(msg)  # don't change the caller's list
            before = list(self.messages)
            try:
                result = super().prompt(
                    msg, image_path=image_path, stream=stream,
                    **self._request_kwargs(kwargs),
                )
            except requests.RequestException as e:
                self.messages[:] = before
                raise AISetupError(
                    f"Can't reach the local AI server at {self.url}. "
                    f"Is it running, and is the address right? "
                    f"(Not switching to Claude: there is no automatic fallback.)"
                ) from e
            except AISetupError:
                self.messages[:] = before
                raise
            if stream:
                return self._guard(result, before)
            return result

        def _get(self, url):
            _connect(*_host_port(url))
            try:
                r = requests.get(url, headers=self._auth_headers(), timeout=10)
            except requests.RequestException as e:
                raise AISetupError(
                    f"Can't reach the local AI server at {url}. Is it running, "
                    f"and is the address right?"
                ) from e
            if r.status_code in (401, 403):
                raise AISetupError(
                    f"The AI server at {url} refused the API key (HTTP "
                    f"{r.status_code}). Set LOCAL_API_KEY to the same value as the "
                    f"server's key (Lemonade: LEMONADE_API_KEY)."
                )
            if r.status_code != 200:
                raise AISetupError(
                    f"The local AI server at {url} answered HTTP {r.status_code}: "
                    f"{r.text[:200]}"
                )
            try:
                data = r.json()
            except ValueError as e:
                raise AISetupError(f"The server at {url} didn't answer with JSON.") from e
            return data if isinstance(data, dict) else {}

        def _auth_headers(self):
            return {"Authorization": f"Bearer {self.api_key}"} if self.api_key else {}

    class LocalOllama(_LocalMixin, Ollama):
        """A model served by Ollama (``ollama serve``), on this Pi or on the network."""

        def __init__(self, ip="localhost", model=None, api_key="ollama", **kwargs):
            super().__init__(ip=_url_host(ip), model=model, api_key=api_key, **kwargs)
            self.server = f"http://{_url_host(ip)}:11434"

        def check(self):
            """Make sure the server answers and has the model pulled."""
            data = self._get(f"{self.server}/api/tags")
            names = set()
            for m in data.get("models") or []:
                if not isinstance(m, dict):
                    continue
                for key in ("name", "model"):
                    if m.get(key):
                        names.add(m[key])
            wanted = {self.model, f"{self.model}:latest"} if ":" not in self.model else {self.model}
            if not names & wanted:
                have = ", ".join(sorted(names)) or "none"
                raise AISetupError(
                    f"Ollama at {self.server} doesn't have the model '{self.model}'. "
                    f"Run `ollama pull {self.model}` on that computer. "
                    f"Models it has: {have}"
                )

    class LocalOpenAICompatible(_LocalMixin, LLM):
        """A model served with an OpenAI-style chat API (LM Studio, llama.cpp, vLLM...)."""

        def _request_kwargs(self, kwargs):
            # VoiceAssistant sends think=False for Ollama; other servers may
            # reject the unknown field, so it is left out here.
            return {k: v for k, v in kwargs.items() if k != "think"}

        def check(self):
            """Make sure the server answers; warn if it doesn't list the model."""
            data = self._get(f"{self.base_url}/models")
            ids = [m.get("id") for m in data.get("data") or [] if isinstance(m, dict)]
            if ids and self.model not in ids:
                # llama.cpp serves whatever model it was started with and lists
                # it under its file name, so this is only a warning.
                print(
                    f"Warning: the server at {self.base_url} doesn't list a model "
                    f"named '{self.model}'. It lists: {', '.join(map(str, ids))}",
                    file=sys.stderr,
                )

    _LOCAL = (LocalOllama, LocalOpenAICompatible)
    return _LOCAL


# ── Claude ───────────────────────────────────────────────────────────────

_IMAGE_TYPES = {
    "jpg": "image/jpeg",
    "jpeg": "image/jpeg",
    "png": "image/png",
    "gif": "image/gif",
    "webp": "image/webp",
}


class Claude:
    """Claude through Anthropic's official Python SDK.

    Args:
        model: Claude model ID (default ``claude-haiku-5-5``, the cheapest).
        api_key: API key. ``None`` lets the SDK find credentials itself
            (``ANTHROPIC_API_KEY``, or a profile from ``ant auth login``).
        effort: How hard the model thinks: low, medium, high, xhigh or max.
            ``low`` keeps spoken replies quick and cheap.
        max_tokens: Upper limit on one reply, thinking included.
        max_messages: How many recent user/assistant messages to send.
        base_url: Another API address (used by the tests).
        debug: Print the requests that are sent.
    """

    def __init__(
        self,
        model=DEFAULTS["CLAUDE_MODEL"],
        api_key=None,
        effort=DEFAULTS["CLAUDE_EFFORT"],
        max_tokens=DEFAULTS["CLAUDE_MAX_TOKENS"],
        max_messages=DEFAULTS["MAX_MESSAGES"],
        base_url=None,
        debug=False,
    ):
        try:
            import anthropic
        except ImportError as e:
            raise AISetupError(
                "Claude needs the anthropic package. Install it with: "
                "sudo pip3 install anthropic --break-system-packages"
            ) from e
        self._anthropic = anthropic
        self.model = model
        kwargs = {}
        if api_key:
            kwargs["api_key"] = api_key
        if base_url:
            kwargs["base_url"] = base_url
        try:
            self.client = anthropic.Anthropic(**kwargs)
        except anthropic.CredentialsError as e:
            raise AISetupError(self._explain(e)) from e
        self.effort = effort
        self.max_tokens = max_tokens
        self.max_messages = max_messages
        self.debug_enabled = debug
        self.instructions = None
        self.welcome = None
        # Only user and assistant text is kept. Earlier thinking is not sent
        # back, which keeps requests small and lets old turns be dropped.
        self.messages = []

    # The same setters SunFounder's LLM classes have.

    def set_instructions(self, instructions):
        self.instructions = instructions

    def set_welcome(self, welcome):
        # A conversation sent to Claude must start with a user message, so the
        # greeting is kept here but not sent.
        self.welcome = welcome

    def set_max_messages(self, max_messages):
        self.max_messages = max_messages

    def set_model(self, model):
        self.model = model

    def set_api_key(self, api_key):
        self.client = self.client.with_options(api_key=api_key)

    def debug(self, msg):
        if self.debug_enabled:
            print(f"Debug: {msg}", flush=True)

    def add_message(self, role, content, image_path=None):
        if role not in ("user", "assistant"):
            raise ValueError("role must be 'user' or 'assistant'")
        if image_path is not None:
            content = [self._image_block(image_path), {"type": "text", "text": content}]
        self.messages.append({"role": role, "content": content})
        self.messages[:] = _trim(self.messages, self.max_messages)

    @staticmethod
    def _image_block(image_path):
        ext = image_path.rsplit(".", 1)[-1].lower()
        media_type = _IMAGE_TYPES.get(ext)
        if media_type is None:
            raise ValueError(
                f"Claude accepts jpeg, png, gif or webp images, not '{image_path}'"
            )
        with open(image_path, "rb") as f:
            data = base64.standard_b64encode(f.read()).decode("ascii")
        return {
            "type": "image",
            "source": {"type": "base64", "media_type": media_type, "data": data},
        }

    def _params(self):
        messages = list(self.messages)
        # Claude's conversation must start with a user message.
        while messages and messages[0].get("role") != "user":
            messages.pop(0)
        params = {
            "model": self.model,
            "max_tokens": self.max_tokens,
            "messages": messages,
            "output_config": {"effort": self.effort},
        }
        if self.instructions:
            params["system"] = self.instructions
        return params

    def prompt(self, msg, image_path=None, stream=False, think=None, **kwargs):
        """Send a message and get Claude's reply.

        Args:
            msg: The user's text, or a whole list of messages to send instead
                of the stored conversation.
            image_path: An image to send with the text (jpeg, png, gif, webp).
            stream: Return a generator of text pieces instead of one string.
            think: Accepted for VoiceAssistant (``disable_think``) and ignored:
                ``effort`` sets how much Claude thinks.
            **kwargs: Ignored; SunFounder's classes pass extras to their APIs.

        Returns:
            str, or a generator of str when ``stream`` is true.
        """
        if kwargs:
            self.debug(f"Ignoring options Claude doesn't take: {sorted(kwargs)}")
        before = list(self.messages)
        if isinstance(msg, str):
            self.add_message("user", msg, image_path)
        elif isinstance(msg, list):
            self.messages = list(msg)
        else:
            raise ValueError("Prompt must be a string or a list of messages")
        if stream:
            return self._stream(before)
        return self._complete(before)

    def _stream(self, before):
        params = self._params()
        self.debug(f"Claude request: model={self.model} messages={len(params['messages'])}")
        pieces = []
        try:
            with self.client.messages.stream(**params) as s:
                for text in s.text_stream:
                    pieces.append(text)
                    yield text
                final = s.get_final_message()
        except (self._anthropic.APIError, self._anthropic.CredentialsError, TypeError) as e:
            self.messages = before
            raise AISetupError(self._explain(e)) from e
        self._finish(final, "".join(pieces), before)

    def _complete(self, before):
        params = self._params()
        self.debug(f"Claude request: model={self.model} messages={len(params['messages'])}")
        try:
            final = self.client.messages.create(**params)
        except (self._anthropic.APIError, self._anthropic.CredentialsError, TypeError) as e:
            self.messages = before
            raise AISetupError(self._explain(e)) from e
        text = "".join(b.text for b in final.content if b.type == "text")
        return self._finish(final, text, before)

    def _finish(self, final, text, before):
        if final.stop_reason == "refusal":
            # Forget the declined turn, so it isn't sent again with every
            # later message.
            print("Claude declined to answer this request.", file=sys.stderr)
            self.messages = before
            return ""
        if text:
            self.add_message("assistant", text)
        return text

    def _explain(self, e):
        a = self._anthropic
        if isinstance(e, TypeError):
            if "authentication" not in str(e):
                raise e
            # The SDK found no API key and no `ant auth login` profile.
            return (
                "No Claude API key found. Set CLAUDE_API_KEY in your AI settings "
                "file, or set ANTHROPIC_API_KEY. (Examples run with sudo, which "
                "doesn't see your own login or environment.)"
            )
        if isinstance(e, a.CredentialsError):
            return (
                f"Claude sign-in problem: {e} Set CLAUDE_API_KEY in your AI "
                f"settings file instead, or run `ant auth login` again."
            )
        if isinstance(e, a.AuthenticationError):
            return (
                "Claude rejected the API key. Check CLAUDE_API_KEY in your AI "
                "settings file."
            )
        if isinstance(e, a.PermissionDeniedError):
            return "This Claude API key isn't allowed to use that model."
        if isinstance(e, a.NotFoundError):
            return f"Claude doesn't know the model '{self.model}'. Check CLAUDE_MODEL."
        if isinstance(e, a.RateLimitError):
            return "Claude's rate limit was reached. Wait a little and try again."
        if isinstance(e, a.APIConnectionError):
            return (
                "Can't reach the Claude API. Check the Pi's internet connection. "
                "(Claude needs internet; a local model doesn't.)"
            )
        if isinstance(e, a.APIStatusError):
            return f"Claude API error {e.status_code}: {e.message}"
        return f"Claude API error: {e}"

    def check(self):
        """Make sure there is a working key and the model exists.

        Looking up a model costs nothing.
        """
        try:
            self.client.models.retrieve(self.model)
        except (self._anthropic.APIError, self._anthropic.CredentialsError, TypeError) as e:
            raise AISetupError(self._explain(e)) from e

    def print_stream(self, stream):
        for piece in stream:
            if piece:
                print(piece, end="", flush=True)
        print("")
