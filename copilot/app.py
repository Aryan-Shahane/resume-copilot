"""Desktop app: a local web UI in its own Edge app window.

- The server listens on 127.0.0.1 only, on a random port, and every API call must carry a
  random per-launch token, so other websites and other users can't drive it.
- The window is Microsoft Edge in app mode with its own profile. When the window closes (and
  the page stops sending heartbeats), the server exits.
- All work goes through `service`, the same code the command line uses.
"""
from __future__ import annotations

import base64
import json
import logging
import os
import secrets
import subprocess
import tempfile
import threading
import time
import traceback
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlparse

import yaml

from . import service, spotlight, store
from .models import History, Layout, Resume
from .render import find_edge, find_engine, find_printer
from . import progress, reviewer
from .writer import WriterError, codex_status, default_model, has_api_key, writer_mode

UI = store.BUNDLE / "copilot" / "ui.html" if (store.BUNDLE / "copilot" / "ui.html").exists() \
    else Path(__file__).with_name("ui.html")
STATE_DIR = Path(os.environ.get("LOCALAPPDATA", Path.home())) / "ResumeCopilot"
SERVABLE = {"resume.pdf": "application/pdf", "resume.html": "text/html; charset=utf-8",
            "resume.tex": "text/plain; charset=utf-8", "changes.md": "text/plain; charset=utf-8",
            "prompt.md": "text/plain; charset=utf-8"}
log = logging.getLogger("copilot.app")


class ApiError(Exception):
    def __init__(self, message: str, status: int = 400):
        super().__init__(message)
        self.status = status


# ---------------------------------------------------------------- API

def _state() -> dict:
    refs = spotlight.load_references()
    try:
        check = service.check()
    except Exception as e:  # broken history.yaml: still open the app so it can be fixed
        check = {"error": str(e), "data": str(store.DATA)}
    mode = writer_mode()
    return {
        "check": check,
        "has_key": has_api_key(),
        "writer": mode,
        "can_write": mode == "chatgpt" or (mode == "openai" and has_api_key()),
        "model": default_model(),
        "pdf_engine": "LaTeX" if find_engine() else
                      ({"chrome": "Google Chrome", "edge": "Microsoft Edge"}[find_printer()[1]] if find_printer() else None),
        "has_gemini": reviewer.has_gemini_key(),
        "sound": os.environ.get("COPILOT_SOUND", "on") != "off",
        "reviewer": reviewer.reviewer_on(),
        "reviewer_model": reviewer.reviewer_model(),
        "references": [{"name": n, "bullets": len(spotlight.bullets_of(t)), "chars": len(t)}
                       for n, t in refs.items()],
        "stats": spotlight.style_stats(refs),
        "practices": spotlight.load_practices(),
        "applications": service.list_applications(),
        "stages": service.STAGES,
        "data": str(store.DATA),
    }


def _changes_html(app_dir: Path) -> str:
    p = app_dir / "changes.md"
    if not p.exists():
        return ""
    import markdown
    # The report embeds model-written text, so raw HTML in it is escaped, not rendered.
    md = markdown.Markdown(extensions=["tables"])
    md.preprocessors.deregister("html_block")
    md.inlinePatterns.deregister("html")
    return md.convert(p.read_text(encoding="utf-8"))


def _application(name: str) -> dict:
    d = service.app_path(name)
    meta = service.read_meta(d)
    return {
        "name": name, "meta": meta, "changes_html": _changes_html(d),
        "resume_yaml": (d / "resume.yaml").read_text(encoding="utf-8") if (d / "resume.yaml").exists() else "",
        "job": (d / "job.txt").read_text(encoding="utf-8") if (d / "job.txt").exists() else "",
        "files": [f for f in SERVABLE if (d / f).exists()],
        "paste_prompt": _paste_prompt_for(d) if "result" not in meta else "",
        "chat": service.load_chat(d),
    }


def _paste_prompt_for(d: Path) -> str:
    text = (d / "prompt.md").read_text(encoding="utf-8")
    system, _, user = text.partition("\n\n# User\n\n")
    return service.paste_prompt(service.Draft(d, system.removeprefix("# System\n\n"), user))


def _save_validated(path: Path, text: str, model) -> None:
    data = yaml.safe_load(text) or {}
    model.model_validate(data["layout"] if model is Layout else data)
    if path.exists():
        path.with_suffix(".bak.yaml").write_bytes(path.read_bytes())
    path.write_text(text, encoding="utf-8")


def _open(path: Path) -> None:
    if not path.exists():
        raise ApiError(f"{path.name} doesn't exist yet.")
    if path.suffix in (".yaml", ".md", ".tex", ".txt"):
        subprocess.Popen(["notepad.exe", str(path)])
    else:
        os.startfile(str(path))  # noqa: S606 -- local file the app created


def handle(method: str, path: str, body: dict) -> object:
    parts = [unquote(p) for p in path.strip("/").split("/")][1:]  # drop "api"
    route = (method, parts[0] if parts else "")

    if route == ("GET", "state"):
        return _state()
    if route == ("POST", "heartbeat"):
        return {"ok": True}

    # ---- tailoring
    if route == ("POST", "tailor"):
        try:
            draft = service.new_application(body.get("job", ""), body.get("company") or None,
                                            body.get("title") or None, body.get("url") or None,
                                            force=bool(body.get("force")))
        except FileExistsError as e:
            raise ApiError(f"{e} Tick 'replace existing' to overwrite it.", 409)
        if body.get("mode") == "api":
            who = "ChatGPT" if writer_mode() == "chatgpt" else "The writer"
            stages = [("write", f"{who} writes a draft")]
            if reviewer.reviewer_on():
                stages += [("review", "Gemini reviews it"), ("revise", f"{who} revises")]
            stages += [("check", "Checking every bullet against your facts"), ("pdf", "Printing the PDF")]
            progress.start(stages)
            try:
                output, writer = service.run_writer(draft, body.get("model") or None)
                service.finish(draft.app_dir, output, writer)
            finally:
                progress.finish()
        return _application(draft.app_dir.name)
    if route == ("POST", "delete"):
        where = service.delete_application(body.get("app", ""))
        return {"ok": True, "where": where, "applications": service.list_applications()}
    if route == ("POST", "chat"):
        d = service.app_path(body.get("app", ""))
        who = "ChatGPT" if writer_mode() == "chatgpt" else "The writer"
        progress.start([("write", f"{who} considers your request"), ("check", "Checking every bullet against your facts"),
                        ("pdf", "Printing the PDF")])
        try:
            out = service.chat(d, body.get("message", ""), body.get("model") or None)
        finally:
            progress.finish()
        return {**out, "application": _application(d.name)}
    if route == ("GET", "progress"):
        return progress.snapshot()
    if route == ("POST", "reply"):
        d = service.app_path(body["app"])
        service.finish(d, service.parse_reply(body.get("reply", "")), {"mode": "paste"})
        return _application(d.name)

    # ---- applications
    if route == ("GET", "app") and len(parts) == 2:
        return _application(parts[1])
    if route == ("POST", "status"):
        service.set_status(service.app_path(body["app"]), body["stage"], body.get("note") or None)
        return _application(body["app"])
    if route == ("POST", "rerender"):
        d = service.app_path(body["app"])
        if body.get("resume_yaml"):
            _save_validated(d / "resume.yaml", body["resume_yaml"], Resume)
        r = service.rerender(d)
        meta = service.read_meta(d)
        meta.setdefault("result", {}).update(pdf=r.pdf_path.name if r.pdf_path else None,
                                             pages=r.pages, engine=r.engine, problems=r.problems)
        service.write_meta(d, meta)
        return _application(d.name) | {"problems": r.problems}
    if route == ("POST", "open"):
        what = body.get("what")
        if what == "data":
            os.startfile(str(store.DATA))  # noqa: S606
        elif what in ("history", "preferences"):
            _open(store.DATA / f"{what}.yaml")
        elif what in ("folder", *SERVABLE):
            d = service.app_path(body["app"])
            os.startfile(str(d)) if what == "folder" else _open(d / what)  # noqa: S606
        else:
            raise ApiError("Unknown file.")
        return {"ok": True}

    # ---- history and layout
    if route == ("GET", "raw"):
        name = parts[1] if len(parts) > 1 else ""
        if name not in ("history", "preferences"):
            raise ApiError("Unknown file.")
        return {"text": (store.DATA / f"{name}.yaml").read_text(encoding="utf-8")}
    if route == ("POST", "raw"):
        name = body.get("name")
        if name not in ("history", "preferences"):
            raise ApiError("Unknown file.")
        _save_validated(store.DATA / f"{name}.yaml", body.get("text", ""),
                        History if name == "history" else Layout)
        return _state()

    # ---- spotlight
    if route == ("POST", "reference"):
        if body.get("data"):
            raw = base64.b64decode(body["data"])
            suffix = Path(body.get("name", "x.txt")).suffix.lower() or ".txt"
            if suffix not in (".pdf", ".docx", ".txt", ".md", ".tex"):
                raise ApiError("Use a PDF, DOCX, TXT, MD or TEX file.")
            with tempfile.TemporaryDirectory() as tmp:
                p = Path(tmp) / f"upload{suffix}"
                p.write_bytes(raw)
                text = spotlight.extract_text(p)
        else:
            text = body.get("text", "")
        if len(text.strip()) < 200:
            raise ApiError("That doesn't look like a resume (too little text). Scanned PDFs have no text; paste it instead.")
        spotlight.add_reference(body.get("name") or "reference", text)
        return _state()
    if route == ("POST", "unreference"):
        spotlight.remove_reference(body.get("name", ""))
        return _state()
    if route == ("POST", "learn"):
        if body.get("mode") == "paste":
            return {"paste_prompt": service.learn_paste_prompt()}
        return service.learn_practices(body.get("model") or None) | {"state": _state()}
    if route == ("POST", "learn_reply"):
        return service.save_learned(service.parse_practices_reply(body.get("reply", ""))) | {"state": _state()}
    if route == ("POST", "practices"):
        spotlight.save_practices([str(p) for p in body.get("practices", [])])
        return _state()

    # ---- settings
    if route == ("GET", "codex"):
        return codex_status()
    if route == ("POST", "settings"):
        if body.get("writer") in ("chatgpt", "openai", "paste"):
            store.save_env_value("COPILOT_WRITER", body["writer"])
        if "api_key" in body:
            store.save_env_value("OPENAI_API_KEY", body["api_key"].strip())
        if body.get("model"):
            store.save_env_value("COPILOT_WRITER_MODEL", body["model"].strip())
        if "gemini_key" in body:
            key = body["gemini_key"].strip()
            if key:
                problem = reviewer.test_key(key)
                if problem:
                    raise ApiError(f"Gemini didn't accept that key: {problem}")
                store.save_env_value("GEMINI_API_KEY", key)
                store.save_env_value("COPILOT_REVIEWER", "gemini")   # a new key turns the review on
            else:
                store.save_env_value("GEMINI_API_KEY", "")
        if "sound" in body:
            store.save_env_value("COPILOT_SOUND", "on" if body["sound"] else "off")
        if "reviewer" in body:
            store.save_env_value("COPILOT_REVIEWER", "gemini" if body["reviewer"] else "off")
        return _state()

    raise ApiError("Not found.", 404)


# ---------------------------------------------------------------- HTTP

class Server(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.token = secrets.token_urlsafe(24)
        self.last_beat = time.time()

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.server_port}/?t={self.token}"


class Handler(BaseHTTPRequestHandler):
    server: Server

    def log_message(self, fmt, *args):  # quiet; errors go to the log file
        pass

    def _send(self, status: int, body: bytes, ctype: str, extra: dict | None = None) -> None:
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def _json(self, status: int, obj: object) -> None:
        self._send(status, json.dumps(obj, default=str).encode(), "application/json")

    def _allowed(self, token: str | None) -> bool:
        host_ok = self.headers.get("Host") == f"127.0.0.1:{self.server.server_port}"
        return host_ok and token is not None and secrets.compare_digest(token, self.server.token)

    def do_GET(self):
        u = urlparse(self.path)
        q = parse_qs(u.query)
        if u.path == "/":
            if not self._allowed((q.get("t") or [None])[0]):
                return self._send(403, b"Forbidden", "text/plain")
            html = UI.read_text(encoding="utf-8").replace("__TOKEN__", self.server.token)
            return self._send(200, html.encode(), "text/html; charset=utf-8",
                              {"Content-Security-Policy": "default-src 'self'; style-src 'self' 'unsafe-inline'; "
                                                          "script-src 'unsafe-inline'; frame-src 'self'; "
                                                          "img-src 'self' data:"})
        if u.path.startswith("/file/"):
            if not self._allowed((q.get("t") or [None])[0]):
                return self._send(403, b"Forbidden", "text/plain")
            try:
                _, _, name, fname = u.path.split("/", 3)
                d = service.app_path(unquote(name))
                if fname not in SERVABLE or not (d / fname).exists():
                    raise FileNotFoundError(fname)
            except (ValueError, FileNotFoundError):
                return self._send(404, b"Not found", "text/plain")
            extra = {"Content-Security-Policy": "default-src 'none'; style-src 'unsafe-inline'"} \
                if fname.endswith(".html") else {}
            return self._send(200, (d / fname).read_bytes(), SERVABLE[fname], extra)
        if u.path.startswith("/api/"):
            return self._api("GET", u.path, {})
        self._send(404, b"Not found", "text/plain")

    def do_POST(self):
        u = urlparse(self.path)
        if not u.path.startswith("/api/"):
            return self._send(404, b"Not found", "text/plain")
        length = int(self.headers.get("Content-Length") or 0)
        if length > 30_000_000:
            return self._json(413, {"error": "Too large."})
        try:
            body = json.loads(self.rfile.read(length) or b"{}")
        except json.JSONDecodeError:
            return self._json(400, {"error": "Bad JSON."})
        self._api("POST", u.path, body if isinstance(body, dict) else {})

    def _api(self, method: str, path: str, body: dict) -> None:
        if not self._allowed(self.headers.get("X-Token")):
            return self._json(403, {"error": "Forbidden."})
        self.server.last_beat = time.time()
        try:
            self._json(200, handle(method, path, body))
        except ApiError as e:
            self._json(e.status, {"error": str(e)})
        except (WriterError, ValueError, KeyError, FileNotFoundError, yaml.YAMLError) as e:
            self._json(400, {"error": _friendly(e)})
        except Exception as e:
            log.error("unhandled error on %s %s\n%s", method, path, traceback.format_exc())
            self._json(500, {"error": f"Unexpected error: {e}. Details are in {store.DATA / 'app.log'}."})


def _friendly(e: Exception) -> str:
    if isinstance(e, KeyError):
        return f"Missing field: {e}"
    if isinstance(e, FileNotFoundError):
        return f"Not found: {e}"
    msg = str(e)
    return msg if len(msg) < 1500 else msg[:1500] + "..."


# ---------------------------------------------------------------- launch

def _open_window(url: str) -> subprocess.Popen | None:
    edge = find_edge()
    if not edge:
        webbrowser.open(url)
        return None
    profile = STATE_DIR / "window"
    profile.mkdir(parents=True, exist_ok=True)
    return subprocess.Popen([edge, f"--app={url}", f"--user-data-dir={profile}", "--no-first-run",
                             "--no-default-browser-check", "--window-size=1320,900"])


def run() -> int:
    store.ensure_data()
    store.load_env()
    logging.basicConfig(filename=store.DATA / "app.log", level=logging.INFO,
                        format="%(asctime)s %(levelname)s %(message)s")
    server = Server()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    log.info("serving on port %s, data %s", server.server_port, store.DATA)
    proc = _open_window(server.url)
    started = time.time()
    # Exit when the window is gone: its process ended and the page went quiet, or no
    # heartbeat for 3 minutes (background tabs only tick about once a minute).
    while True:
        time.sleep(2)
        quiet = time.time() - server.last_beat
        window_closed = proc is not None and proc.poll() is not None and time.time() - started > 5
        if (window_closed and quiet > 10) or quiet > 180:
            break
    server.shutdown()
    log.info("window closed; exiting")
    return 0
