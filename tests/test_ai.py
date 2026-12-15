"""Tests for picrawler/ai.py against fake Ollama, OpenAI-style and Claude servers.

Run from the repository root:

    python3 -m pytest tests -q

Needs: sunfounder_voice_assistant (installed with robot_hat) and anthropic.
No real model, API key or robot hardware is used.
"""

import importlib.util
import json
import os
import socket
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

pytest.importorskip("sunfounder_voice_assistant")
pytest.importorskip("anthropic")

ROOT = Path(__file__).resolve().parents[1]

# Load picrawler/ai.py on its own: importing the picrawler package also loads
# the servo driver, which needs a Raspberry Pi.
_spec = importlib.util.spec_from_file_location("picrawler_ai", ROOT / "picrawler" / "ai.py")
ai = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ai)


# ── fake servers ─────────────────────────────────────────────────────────


class FakeServer:
    """An HTTP server whose answers each test sets, recording every request."""

    def __init__(self):
        self.requests = []
        self.routes = {}  # (method, path) -> (status, content_type, body)
        fake = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def _answer(self, method):
                length = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(length) if length else b""
                body = json.loads(raw) if raw else None
                headers = {k.lower(): v for k, v in self.headers.items()}
                fake.requests.append(
                    {"method": method, "path": self.path, "headers": headers, "body": body}
                )
                route = fake.routes.get((method, self.path.split("?")[0]))
                if route is None:
                    status, ctype, payload = 404, "application/json", json.dumps({"error": "no route"})
                else:
                    status, ctype, payload = route
                data = payload.encode() if isinstance(payload, str) else payload
                self.send_response(status)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                self._answer("GET")

            def do_POST(self):
                self._answer("POST")

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    @property
    def url(self):
        return f"http://127.0.0.1:{self.port}"

    def posts(self):
        return [r for r in self.requests if r["method"] == "POST"]

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


@pytest.fixture
def server():
    s = FakeServer()
    yield s
    s.close()


@pytest.fixture(autouse=True)
def no_proxy(monkeypatch, tmp_path):
    # Talk to the fake servers directly, never through a proxy, and keep any
    # real Claude credentials out of the tests.
    for name in ("HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy", "ALL_PROXY", "all_proxy"):
        monkeypatch.delenv(name, raising=False)
    for name in ("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_PROFILE", "ANTHROPIC_BASE_URL"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path / ".config"))
    monkeypatch.setenv("NO_PROXY", "127.0.0.1,localhost")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def ollama_stream(*pieces):
    lines = [json.dumps({"message": {"role": "assistant", "content": p}, "done": False}) for p in pieces]
    lines.append(json.dumps({"message": {"role": "assistant", "content": ""}, "done": True}))
    return "\n".join(lines) + "\n"


def openai_stream(*pieces):
    out = []
    for p in pieces:
        chunk = {"choices": [{"index": 0, "delta": {"content": p}}]}
        out.append(f"data: {json.dumps(chunk)}\n\n")
    out.append("data: [DONE]\n\n")
    return "".join(out)


def claude_stream(*pieces, stop_reason="end_turn", thinking=True):
    events = [
        ("message_start", {"type": "message_start", "message": {
            "id": "msg_test", "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
            "content": [], "stop_reason": None, "stop_sequence": None,
            "usage": {"input_tokens": 10, "output_tokens": 1}}}),
    ]
    index = 0
    if thinking:
        events += [
            ("content_block_start", {"type": "content_block_start", "index": 0,
                                     "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            ("content_block_delta", {"type": "content_block_delta", "index": 0,
                                     "delta": {"type": "signature_delta", "signature": "sig"}}),
            ("content_block_stop", {"type": "content_block_stop", "index": 0}),
        ]
        index = 1
    if pieces:
        events.append(("content_block_start", {"type": "content_block_start", "index": index,
                                               "content_block": {"type": "text", "text": ""}}))
        for p in pieces:
            events.append(("content_block_delta", {"type": "content_block_delta", "index": index,
                                                   "delta": {"type": "text_delta", "text": p}}))
        events.append(("content_block_stop", {"type": "content_block_stop", "index": index}))
    events += [
        ("message_delta", {"type": "message_delta", "delta": {"stop_reason": stop_reason, "stop_sequence": None},
                           "usage": {"output_tokens": 5}}),
        ("message_stop", {"type": "message_stop"}),
    ]
    return "".join(f"event: {name}\ndata: {json.dumps(data)}\n\n" for name, data in events)


def claude_message(text, stop_reason="end_turn"):
    content = [{"type": "thinking", "thinking": "", "signature": "sig"}]
    if text:
        content.append({"type": "text", "text": text})
    return json.dumps({
        "id": "msg_test", "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
        "content": content, "stop_reason": stop_reason, "stop_sequence": None,
        "usage": {"input_tokens": 10, "output_tokens": 5},
    })


def collect(gen):
    return "".join(p for p in gen if p)


# ── settings ─────────────────────────────────────────────────────────────


def test_defaults_without_file(tmp_path):
    s = ai.load_settings(str(tmp_path / "missing.py"), environ={})
    assert s == ai.DEFAULTS
    assert s["AI_PROVIDER"] == "ollama"
    assert s["LOCAL_HOST"] == "localhost"
    assert s["CLAUDE_MODEL"] == "claude-haiku-5-5"


def test_template_matches_defaults():
    # The template documents every setting with its default value.
    values = ai.load_settings(str(ROOT / "examples" / "ai_settings_template.py"), environ={})
    assert values == ai.DEFAULTS


def test_file_and_env_override(tmp_path):
    p = tmp_path / "ai_settings.py"
    p.write_text('AI_PROVIDER = "ollama"\nLOCAL_HOST = "192.168.1.50"\n_private = 1\nhelper = 2\n')
    s = ai.load_settings(str(p), environ={})
    assert s["LOCAL_HOST"] == "192.168.1.50"
    s = ai.load_settings(str(p), environ={"PICRAWLER_AI": "claude"})
    assert s["AI_PROVIDER"] == "claude"
    assert s["LOCAL_HOST"] == "192.168.1.50"


@pytest.mark.parametrize("text, match", [
    ('LOCAL_MODLE = "x"\n', "Unknown setting.*LOCAL_MODLE"),
    ('AI_PROVIDER = "gpt"\n', "AI_PROVIDER is 'gpt'"),
    ('AI_PROVIDER = "openai_compatible"\n', "needs LOCAL_BASE_URL"),
    ('CLAUDE_EFFORT = "extreme"\n', "CLAUDE_EFFORT"),
    ('MAX_MESSAGES = 0\n', "MAX_MESSAGES"),
    ('CLAUDE_MAX_TOKENS = "lots"\n', "CLAUDE_MAX_TOKENS"),
])
def test_bad_settings(tmp_path, text, match):
    p = tmp_path / "ai_settings.py"
    p.write_text(text)
    with pytest.raises(ValueError, match=match):
        ai.load_settings(str(p), environ={})


def test_bad_env_provider(tmp_path):
    with pytest.raises(ValueError, match="AI_PROVIDER is 'cloud'"):
        ai.load_settings(None, environ={"PICRAWLER_AI": "cloud"})


# ── history trimming ─────────────────────────────────────────────────────


def test_trim_keeps_instructions_and_starts_with_user():
    msgs = [{"role": "system", "content": "rules"}]
    for i in range(6):
        msgs += [{"role": "user", "content": f"u{i}"}, {"role": "assistant", "content": f"a{i}"}]
    kept = ai._trim(msgs, 5)
    assert kept[0] == {"role": "system", "content": "rules"}
    assert [m["content"] for m in kept[1:]] == ["u4", "a4", "u5", "a5"]


def test_trim_keeps_greeting_until_cut():
    msgs = [{"role": "system", "content": "rules"}, {"role": "assistant", "content": "hi"}]
    assert ai._trim(msgs, 5) == msgs


# ── Ollama ───────────────────────────────────────────────────────────────


def make_ollama(server, **settings):
    llm = ai.make_llm({"AI_PROVIDER": "ollama", "LOCAL_MODEL": "llama3.2:3b", **settings})
    # The fake server listens on a random port instead of 11434.
    llm.url = f"{server.url}/api/chat"
    llm.server = server.url
    return llm


def test_ollama_streams_and_sends_think(server):
    server.routes[("POST", "/api/chat")] = (200, "application/x-ndjson", ollama_stream("Hello", " there"))
    llm = make_ollama(server)
    llm.set_instructions("Be a spider.")
    assert collect(llm.prompt("hi", stream=True, think=False, image_path=None)) == "Hello there"
    body = server.posts()[0]["body"]
    assert body["model"] == "llama3.2:3b"
    assert body["stream"] is True
    assert body["think"] is False
    assert body["messages"] == [
        {"role": "system", "content": "Be a spider."},
        {"role": "user", "content": "hi"},
    ]
    assert llm.messages[-1] == {"role": "assistant", "content": "Hello there"}


def test_ollama_keeps_instructions_over_many_turns(server):
    server.routes[("POST", "/api/chat")] = (200, "application/x-ndjson", ollama_stream("ok"))
    llm = make_ollama(server, MAX_MESSAGES=4)
    llm.set_instructions("Be a spider.")
    for i in range(10):
        collect(llm.prompt(f"turn {i}", stream=True))
    sent = server.posts()[-1]["body"]["messages"]
    assert sent[0] == {"role": "system", "content": "Be a spider."}
    assert [m["content"] for m in sent[1:]] == ["turn 8", "ok", "turn 9"]
    assert len(llm.messages) == 1 + 4


def test_ollama_image_format(server, tmp_path):
    server.routes[("POST", "/api/chat")] = (200, "application/x-ndjson", ollama_stream("a cat"))
    img = tmp_path / "img.jpeg"
    img.write_bytes(b"\xff\xd8fake")
    llm = make_ollama(server)
    collect(llm.prompt("what is this", stream=True, image_path=str(img)))
    msg = server.posts()[0]["body"]["messages"][-1]
    assert msg["content"] == "what is this"
    assert msg["images"] == ["/9hmYWtl"]


def test_ollama_check_ok_and_missing_model(server):
    server.routes[("GET", "/api/tags")] = (200, "application/json", json.dumps(
        {"models": [{"name": "llama3.2:3b", "model": "llama3.2:3b"}, {"name": "qwen2.5:latest"}]}))
    make_ollama(server).check()
    make_ollama(server, LOCAL_MODEL="qwen2.5").check()
    with pytest.raises(ai.AISetupError, match=r"ollama pull mistral"):
        make_ollama(server, LOCAL_MODEL="mistral").check()


def test_ollama_server_down_is_clear_and_does_not_fall_back(server):
    llm = make_ollama(server)
    port = free_port()
    llm.url = f"http://127.0.0.1:{port}/api/chat"
    llm.server = f"http://127.0.0.1:{port}"
    llm.set_instructions("Be a spider.")
    with pytest.raises(ai.AISetupError, match="nothing accepts connections on port.*no automatic fallback"):
        llm.prompt("hi", stream=True)
    # The failed message isn't left in the history.
    assert llm.messages == [{"role": "system", "content": "Be a spider."}]
    with pytest.raises(ai.AISetupError, match="nothing accepts connections"):
        llm.check()


def test_ollama_model_error_is_raised(server):
    server.routes[("POST", "/api/chat")] = (404, "application/json", json.dumps({"error": "model 'x' not found"}))
    llm = make_ollama(server)
    with pytest.raises(Exception, match="model 'x' not found"):
        collect(llm.prompt("hi", stream=True))


def test_ollama_default_address():
    llm = ai.make_llm({"AI_PROVIDER": "ollama", "LOCAL_HOST": "192.168.1.50"})
    assert llm.url == "http://192.168.1.50:11434/api/chat"
    assert llm.server == "http://192.168.1.50:11434"


# ── OpenAI-compatible ────────────────────────────────────────────────────


def make_openai(server, **settings):
    return ai.make_llm({
        "AI_PROVIDER": "openai_compatible",
        "LOCAL_BASE_URL": f"{server.url}/v1/",
        "LOCAL_MODEL": "qwen2.5-7b-instruct",
        **settings,
    })


def test_openai_compatible_streams_without_think(server):
    server.routes[("POST", "/v1/chat/completions")] = (200, "text/event-stream", openai_stream("Hi", "!"))
    llm = make_openai(server)
    llm.set_instructions("Be a spider.")
    assert collect(llm.prompt("hello", stream=True, think=False)) == "Hi!"
    req = server.posts()[0]
    assert req["path"] == "/v1/chat/completions"
    assert req["headers"]["authorization"] == "Bearer local"
    assert "think" not in req["body"]
    assert req["body"]["messages"][0] == {"role": "system", "content": "Be a spider."}


def test_openai_compatible_api_key(server):
    server.routes[("POST", "/v1/chat/completions")] = (200, "text/event-stream", openai_stream("ok"))
    llm = make_openai(server, LOCAL_API_KEY="secret-local")
    collect(llm.prompt("hello", stream=True))
    assert server.posts()[0]["headers"]["authorization"] == "Bearer secret-local"


def test_openai_compatible_check(server, capsys):
    server.routes[("GET", "/v1/models")] = (200, "application/json", json.dumps(
        {"data": [{"id": "qwen2.5-7b-instruct"}]}))
    make_openai(server).check()
    assert capsys.readouterr().err == ""
    make_openai(server, LOCAL_MODEL="other").check()
    assert "doesn't list a model named 'other'" in capsys.readouterr().err


def test_openai_compatible_check_http_error(server):
    server.routes[("GET", "/v1/models")] = (500, "text/plain", "boom")
    with pytest.raises(ai.AISetupError, match="HTTP 500"):
        make_openai(server).check()


# ── Claude ───────────────────────────────────────────────────────────────


def make_claude(server, api_key="test-key", **kwargs):
    llm = ai.Claude(api_key=api_key, base_url=server.url, **kwargs)
    llm.client = llm.client.with_options(max_retries=0)
    return llm


def test_make_llm_claude_settings():
    llm = ai.make_llm({"AI_PROVIDER": "claude", "CLAUDE_API_KEY": "k", "CLAUDE_EFFORT": "medium",
                       "CLAUDE_MAX_TOKENS": 2000, "MAX_MESSAGES": 6})
    assert isinstance(llm, ai.Claude)
    assert (llm.model, llm.effort, llm.max_tokens, llm.max_messages) == ("claude-haiku-5-5", "medium", 2000, 6)


def test_claude_stream_request_shape(server):
    server.routes[("POST", "/v1/messages")] = (200, "text/event-stream", claude_stream("Hello", " human"))
    llm = make_claude(server)
    llm.set_instructions("Be a spider.")
    llm.set_welcome("Hi, I'm Buddy.")
    out = collect(llm.prompt("hi", stream=True, think=False, image_path=None))
    assert out == "Hello human"
    req = server.posts()[0]
    assert req["path"] == "/v1/messages"
    auth = req["headers"]
    assert auth.get("x-api-key") == "test-key" or auth.get("authorization") == "Bearer test-key"
    body = req["body"]
    assert body["model"] == "claude-haiku-5-5"
    assert body["system"] == "Be a spider."
    assert body["output_config"] == {"effort": "low"}
    assert body["max_tokens"] == 16000
    assert body["stream"] is True
    assert body["messages"] == [{"role": "user", "content": "hi"}]
    for absent in ("thinking", "temperature", "top_p", "top_k", "think"):
        assert absent not in body
    assert llm.messages == [{"role": "user", "content": "hi"}, {"role": "assistant", "content": "Hello human"}]


def test_claude_history_trim_and_instructions(server):
    server.routes[("POST", "/v1/messages")] = (200, "text/event-stream", claude_stream("ok"))
    llm = make_claude(server, max_messages=4)
    llm.set_instructions("Be a spider.")
    for i in range(10):
        collect(llm.prompt(f"turn {i}", stream=True))
    body = server.posts()[-1]["body"]
    assert body["system"] == "Be a spider."
    assert [m["content"] for m in body["messages"]] == ["turn 8", "ok", "turn 9"]
    assert body["messages"][0]["role"] == "user"


def test_claude_non_stream(server):
    server.routes[("POST", "/v1/messages")] = (200, "application/json", claude_message("Plain reply"))
    llm = make_claude(server)
    assert llm.prompt("hi") == "Plain reply"
    assert "stream" not in server.posts()[0]["body"] or server.posts()[0]["body"]["stream"] is False
    assert llm.messages[-1] == {"role": "assistant", "content": "Plain reply"}


def test_claude_image(server, tmp_path):
    server.routes[("POST", "/v1/messages")] = (200, "text/event-stream", claude_stream("a cat"))
    img = tmp_path / "img_input.jpeg"
    img.write_bytes(b"\xff\xd8fake")
    llm = make_claude(server)
    collect(llm.prompt("what is this", stream=True, image_path=str(img)))
    content = server.posts()[0]["body"]["messages"][0]["content"]
    assert content == [
        {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "/9hmYWtl"}},
        {"type": "text", "text": "what is this"},
    ]
    with pytest.raises(ValueError, match="jpeg, png, gif or webp"):
        llm.prompt("x", image_path=str(tmp_path / "img.bmp"))


def test_claude_refusal_is_forgotten(server, capsys):
    server.routes[("POST", "/v1/messages")] = (200, "text/event-stream", claude_stream(stop_reason="refusal"))
    llm = make_claude(server)
    assert collect(llm.prompt("bad request", stream=True)) == ""
    assert llm.messages == []
    assert "declined" in capsys.readouterr().err


@pytest.mark.parametrize("status, match", [
    (401, "rejected the API key"),
    (404, "doesn't know the model"),
    (429, "rate limit"),
    (500, "Claude API error 500"),
])
def test_claude_errors_explained_and_rolled_back(server, status, match):
    err = {"type": "error", "error": {"type": "x", "message": "nope"}}
    server.routes[("POST", "/v1/messages")] = (status, "application/json", json.dumps(err))
    llm = make_claude(server)
    with pytest.raises(ai.AISetupError, match=match):
        collect(llm.prompt("hi", stream=True))
    assert llm.messages == []


def test_claude_broken_sign_in(server, monkeypatch, tmp_path):
    # A profile that points at a missing config, as a broken `ant auth login` would.
    monkeypatch.setenv("ANTHROPIC_CONFIG_DIR", str(tmp_path / "anthropic"))
    monkeypatch.setenv("ANTHROPIC_PROFILE", "default")
    with pytest.raises(ai.AISetupError, match="Claude sign-in problem"):
        make_claude(server, api_key=None)
    with pytest.raises(ai.AISetupError, match="Claude sign-in problem"):
        ai.make_llm({"AI_PROVIDER": "claude"})
    assert server.requests == []


def test_claude_unreachable(server):
    llm = ai.Claude(api_key="k", base_url=f"http://127.0.0.1:{free_port()}")
    llm.client = llm.client.with_options(max_retries=0)
    with pytest.raises(ai.AISetupError, match="Can't reach the Claude API"):
        llm.prompt("hi")


def test_claude_check(server):
    server.routes[("GET", "/v1/models/claude-haiku-5-5")] = (200, "application/json", json.dumps({
        "id": "claude-haiku-5-5", "type": "model", "display_name": "Claude Haiku 5.5",
        "created_at": "2026-01-01T00:00:00Z"}))
    make_claude(server).check()
    assert server.requests[-1]["method"] == "GET"
    with pytest.raises(ai.AISetupError, match="doesn't know the model 'claude-nope'"):
        make_claude(server, model="claude-nope").check()


def test_claude_without_key(server):
    llm = make_claude(server, api_key=None)
    with pytest.raises(ai.AISetupError, match="No Claude API key found"):
        llm.check()
    with pytest.raises(ai.AISetupError, match="No Claude API key found"):
        collect(llm.prompt("hi", stream=True))
    assert llm.messages == []
    assert server.requests == []


# ── remote connection checks ─────────────────────────────────────────────


def lemonade_settings(server, **extra):
    # Lemonade serves an OpenAI-style API under /v1.
    return {"AI_PROVIDER": "openai_compatible", "LOCAL_BASE_URL": f"{server.url}/v1",
            "LOCAL_MODEL": "Qwen3-4B-GGUF", **extra}


def lemonade_routes(server, models=("Qwen3-4B-GGUF",), reply=("ready",)):
    server.routes[("GET", "/v1/models")] = (200, "application/json", json.dumps(
        {"object": "list", "data": [{"id": m, "object": "model"} for m in models]}))
    server.routes[("POST", "/v1/chat/completions")] = (200, "text/event-stream", openai_stream(*reply))


def test_diagnose_all_ok(server):
    lemonade_routes(server)
    steps = list(ai.diagnose(lemonade_settings(server)))
    assert [s[1] for s in steps] == ["Settings", "Find the AI computer", "Connect", "Server and model", "Test reply"]
    assert all(ok for ok, _, _ in steps), steps
    assert "'ready'" in steps[-1][2]
    assert server.posts()[0]["body"]["messages"] == [{"role": "user", "content": "Reply with only the word: ready"}]


def test_diagnose_no_chat(server):
    lemonade_routes(server)
    steps = list(ai.diagnose(lemonade_settings(server), chat=False))
    assert steps[-1][1] == "Server and model" and steps[-1][0]
    assert server.posts() == []


def test_diagnose_unknown_name():
    steps = list(ai.diagnose({"AI_PROVIDER": "openai_compatible",
                              "LOCAL_BASE_URL": "http://no-such-pc.invalid:13305/v1"}))
    ok, step, detail = steps[-1]
    assert (ok, step) == (False, "Find the AI computer")
    assert "no-such-pc.invalid" in detail


def test_diagnose_nothing_listening():
    steps = list(ai.diagnose({"AI_PROVIDER": "openai_compatible",
                              "LOCAL_BASE_URL": f"http://127.0.0.1:{free_port()}/v1"}))
    ok, step, detail = steps[-1]
    assert (ok, step) == (False, "Connect")
    assert "lemonade config set host=0.0.0.0" in detail


def test_diagnose_asleep_over_tailscale(monkeypatch):
    # A Tailscale address whose computer doesn't answer.
    def fake_getaddrinfo(host, port, *a, **k):
        return [(socket.AF_INET, socket.SOCK_STREAM, 6, "", ("100.101.102.103", port))]

    class SilentSocket:
        def __init__(self, *a):
            pass
        def __enter__(self):
            return self
        def __exit__(self, *a):
            return False
        def settimeout(self, t):
            self.t = t
        def connect(self, addr):
            raise socket.timeout("timed out")

    monkeypatch.setattr(ai.socket, "getaddrinfo", fake_getaddrinfo)
    monkeypatch.setattr(ai.socket, "socket", SilentSocket)
    steps = list(ai.diagnose({"AI_PROVIDER": "openai_compatible",
                              "LOCAL_BASE_URL": "http://gaming-pc:13305/v1"}))
    assert steps[1][2].endswith("(a Tailscale address)")
    ok, step, detail = steps[-1]
    assert (ok, step) == (False, "Connect")
    assert "didn't answer within 5 seconds" in detail
    assert "tailscale status" in detail


def test_prompt_fails_fast_when_asleep(server, monkeypatch):
    lemonade_routes(server)
    llm = ai.make_llm(lemonade_settings(server))

    def no_answer(host, port, timeout=ai.CONNECT_TIMEOUT):
        raise ai.AISetupError(f"The AI computer at {host}:{port} didn't answer within {timeout} seconds.")

    monkeypatch.setattr(ai, "_connect", no_answer)
    with pytest.raises(ai.AISetupError, match="didn't answer.*no automatic fallback"):
        llm.prompt("hi", stream=True)
    assert llm.messages == []
    assert server.posts() == []


def test_diagnose_wrong_api_key(server):
    server.routes[("GET", "/v1/models")] = (401, "application/json", json.dumps({"error": "unauthorized"}))
    steps = list(ai.diagnose(lemonade_settings(server, LOCAL_API_KEY="wrong")))
    ok, step, detail = steps[-1]
    assert (ok, step) == (False, "Server and model")
    assert "LEMONADE_API_KEY" in detail
    assert server.requests[-1]["headers"]["authorization"] == "Bearer wrong"


def test_diagnose_model_missing_is_warning_then_reply(server, capsys):
    lemonade_routes(server, models=("Llama-3.2-3B-Instruct-GGUF",))
    steps = list(ai.diagnose(lemonade_settings(server)))
    assert all(ok for ok, _, _ in steps)
    assert "doesn't list a model named 'Qwen3-4B-GGUF'" in capsys.readouterr().err


def test_diagnose_empty_reply(server):
    lemonade_routes(server, reply=())
    ok, step, detail = list(ai.diagnose(lemonade_settings(server)))[-1]
    assert (ok, step) == (False, "Test reply")


def test_diagnose_claude_skips_paid_reply(server, monkeypatch):
    calls = []

    class FakeClaude:
        def check(self):
            calls.append("check")

        def prompt(self, *a, **k):
            calls.append("prompt")
            return iter(["ready"])

    monkeypatch.setattr(ai, "make_llm", lambda settings: FakeClaude())
    steps = list(ai.diagnose({"AI_PROVIDER": "claude"}))
    assert [s[1] for s in steps] == ["Settings", "API key and model"]
    assert calls == ["check"]
    steps = list(ai.diagnose({"AI_PROVIDER": "claude"}, chat=True))
    assert steps[-1][:2] == (True, "Test reply")
    assert calls == ["check", "check", "prompt"]


@pytest.mark.parametrize("host, expected", [
    ("100.64.0.1", True), ("100.127.255.254", True), ("100.128.0.1", False),
    ("192.168.1.50", False), ("my-pc.tail1234.ts.net", True), ("my-pc", False),
])
def test_tailscale_detection(host, expected):
    assert ai._looks_like_tailscale(host) is expected


# ── review fixes ─────────────────────────────────────────────────────────


def test_chat_wrong_key_is_clear_and_rolled_back(server):
    # Lemonade-style error: "error" is a string, which SunFounder's class
    # failed on with a TypeError.
    server.routes[("POST", "/v1/chat/completions")] = (401, "application/json", json.dumps({"error": "Invalid API key"}))
    llm = make_openai(server, LOCAL_API_KEY="wrong")
    with pytest.raises(ai.AISetupError, match="refused the API key.*LEMONADE_API_KEY"):
        llm.prompt("hi", stream=True)
    assert llm.messages == []


def test_chat_http_error_page_is_not_a_silent_empty_reply(server):
    server.routes[("POST", "/v1/chat/completions")] = (502, "text/html", "<html>Bad Gateway</html>")
    llm = make_openai(server)
    with pytest.raises(ai.AISetupError, match="HTTP 502.*Bad Gateway"):
        llm.prompt("hi", stream=True)
    assert llm.messages == []


def test_chat_model_error_rolled_back(server):
    server.routes[("POST", "/v1/chat/completions")] = (404, "application/json", json.dumps({"error": {"message": "model m not found"}}))
    llm = make_openai(server)
    llm.set_instructions("Be a spider.")
    with pytest.raises(ai.AISetupError, match="HTTP 404.*model m not found"):
        llm.prompt("hi", stream=True)
    assert llm.messages == [{"role": "system", "content": "Be a spider."}]


def test_ollama_error_inside_stream_rolled_back(server):
    body = json.dumps({"message": {"content": "Hel"}}) + "\n" + json.dumps({"error": "out of memory"}) + "\n"
    server.routes[("POST", "/api/chat")] = (200, "application/x-ndjson", body)
    llm = make_ollama(server)
    with pytest.raises(ai.AISetupError, match="reported: out of memory"):
        collect(llm.prompt("hi", stream=True))
    assert llm.messages == []


def test_connection_lost_mid_answer(server, monkeypatch):
    import requests
    server.routes[("POST", "/v1/chat/completions")] = (200, "text/event-stream", openai_stream("a", "b"))
    llm = make_openai(server)

    def broken(self, response):
        yield "a"
        raise requests.exceptions.ChunkedEncodingError("connection dropped")

    monkeypatch.setattr(type(llm), "_stream_response", broken)
    with pytest.raises(ai.AISetupError, match="Lost the connection.*ChunkedEncodingError"):
        collect(llm.prompt("hi", stream=True))
    assert llm.messages == []


def test_other_errors_in_stream_are_not_hidden(server, monkeypatch):
    server.routes[("POST", "/v1/chat/completions")] = (200, "text/event-stream", openai_stream("a"))
    llm = make_openai(server)

    def buggy(self, response):
        yield "a"
        raise KeyError("bug")

    monkeypatch.setattr(type(llm), "_stream_response", buggy)
    with pytest.raises(KeyError):
        collect(llm.prompt("hi", stream=True))


def test_prompt_list_does_not_change_callers_list(server):
    server.routes[("POST", "/v1/chat/completions")] = (200, "text/event-stream", openai_stream("ok"))
    llm = make_openai(server)
    mine = [{"role": "user", "content": "x"}]
    collect(llm.prompt(mine, stream=True))
    assert mine == [{"role": "user", "content": "x"}]
    assert llm.messages[-1] == {"role": "assistant", "content": "ok"}


@pytest.mark.parametrize("models", [None, ["junk"], [{"name": None}]])
def test_ollama_check_odd_model_lists(server, models):
    server.routes[("GET", "/api/tags")] = (200, "application/json", json.dumps({"models": models}))
    with pytest.raises(ai.AISetupError, match="doesn't have the model"):
        make_ollama(server).check()


@pytest.mark.parametrize("text, match", [
    ('LOCAL_HOST = 192.168.1.50\n', r"line 1.*need quotes"),
    ('LOCAL_HOST = undefined_name\n', r"Can't read .*NameError"),
    ('LOCAL_HOST = "192.168.1.50:11434"\n', "only the computer's name"),
    ('LOCAL_HOST = "http://pc"\n', "only the computer's name"),
    ('LOCAL_HOST = ""\n', "only the computer's name"),
    ('AI_PROVIDER = "openai_compatible"\nLOCAL_BASE_URL = "gaming-pc:13305/v1"\n', "with http://"),
    ('AI_PROVIDER = "openai_compatible"\nLOCAL_BASE_URL = "http://pc:port/v1"\n', "with http://"),
    ('AI_PROVIDER = "openai_compatible"\nLOCAL_BASE_URL = 13305\n', "must be text in quotes"),
    ('LOCAL_MODEL = " "\n', "LOCAL_MODEL is empty"),
    ('AI_PROVIDER = "claude"\nCLAUDE_MODEL = ""\n', "CLAUDE_MODEL is empty"),
    ('CLAUDE_API_KEY = None\n', "must be text in quotes"),
])
def test_more_bad_settings(tmp_path, text, match):
    p = tmp_path / "ai_settings.py"
    p.write_text(text)
    with pytest.raises(ValueError, match=match):
        ai.load_settings(str(p), environ={})


def test_good_hosts_accepted(tmp_path):
    for host in ("192.168.1.50", "gaming-pc", "gaming-pc.tail1234.ts.net", "fd7a:115c:a1e0::1"):
        ai._validate({**ai.DEFAULTS, "LOCAL_HOST": host})
    # Claude doesn't use LOCAL_HOST, so it isn't checked there.
    ai._validate({**ai.DEFAULTS, "AI_PROVIDER": "claude", "LOCAL_HOST": ""})


def test_ipv6_ollama_address():
    llm = ai.make_llm({"AI_PROVIDER": "ollama", "LOCAL_HOST": "fd7a:115c:a1e0::1"})
    assert llm.url == "http://[fd7a:115c:a1e0::1]:11434/api/chat"
    assert ai._server_url({**ai.DEFAULTS, "LOCAL_HOST": "fd7a:115c:a1e0::1"}) == "http://[fd7a:115c:a1e0::1]:11434"
    assert ai._host_port(llm.url) == ("fd7a:115c:a1e0::1", 11434)


def test_robot_keeps_going_when_ai_fails(monkeypatch):
    # Load examples/voice_active_crawler.py with stand-ins for the parts that
    # need a Pi (servos, microphone); the AI error handling is what's tested.
    import sys
    import types

    class FakeVoiceAssistant:
        def __init__(self, *a, **k):
            pass

        def think(self, text, disable_image=False):
            raise ai.AISetupError("The AI computer at pc:13305 didn't answer within 5 seconds.")

    pkg = types.ModuleType("picrawler")
    pkg.Picrawler = object
    pkg.__path__ = []
    va = types.ModuleType("picrawler.voice_assistant")
    va.VoiceAssistant = FakeVoiceAssistant
    monkeypatch.setitem(sys.modules, "picrawler", pkg)
    monkeypatch.setitem(sys.modules, "picrawler.voice_assistant", va)
    monkeypatch.setitem(sys.modules, "picrawler.ai", ai)
    spec = importlib.util.spec_from_file_location("vac", ROOT / "examples" / "voice_active_crawler.py")
    vac = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(vac)

    crawler = vac.VoiceActiveCrawler.__new__(vac.VoiceActiveCrawler)
    assert crawler.think("hello") == vac.VoiceActiveCrawler.AI_ERROR_REPLY

    # Other errors are bugs, not AI trouble, and still surface.
    def buggy(self, text, disable_image=False):
        raise KeyError("bug")

    monkeypatch.setattr(FakeVoiceAssistant, "think", buggy)
    with pytest.raises(KeyError):
        crawler.think("hello")
