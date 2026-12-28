"""The model call. Two ways to reach a model, picked with COPILOT_WRITER:

- "chatgpt": your ChatGPT account, through OpenAI's Codex CLI (`codex login` once).
  No API key; usage counts against your ChatGPT plan's Codex limits.
- "openai":  an OpenAI API key (OPENAI_API_KEY), billed per token.

Either way the reply must match the same JSON schema, and every bullet is checked in code
afterwards, so the provider never decides what is true.
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import TypeVar

from pydantic import BaseModel

from .models import ComposeOutput

T = TypeVar("T", bound=BaseModel)
CODEX_TIMEOUT = 600
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


class WriterError(RuntimeError):
    """The model could not be called or returned nothing usable."""


def default_model() -> str:
    return os.environ.get("COPILOT_WRITER_MODEL", "gpt-5")


def has_api_key() -> bool:
    return bool(os.environ.get("OPENAI_API_KEY"))


def writer_mode() -> str:
    """chatgpt, openai, or paste (copy the prompt into any chat by hand)."""
    mode = os.environ.get("COPILOT_WRITER", "").lower()
    if mode in ("chatgpt", "openai", "paste"):
        return mode
    return "openai" if has_api_key() else "paste"


def call(system: str, user: str, model: str | None = None,
         schema: type[T] = ComposeOutput) -> tuple[T, dict]:
    """Call whichever writer is selected. Returns (parsed output, provenance)."""
    if writer_mode() == "chatgpt":
        return call_codex(system, user, schema)
    model = model or default_model()
    out, usage = call_openai(system, user, model, schema)
    return out, {"mode": "openai", "model": model, "usage": usage}


# ---------------------------------------------------------------- OpenAI API

def call_openai(system: str, user: str, model: str | None = None,
                schema: type[T] = ComposeOutput) -> tuple[T, dict]:
    """Returns the parsed structured output plus token usage. Needs OPENAI_API_KEY."""
    try:
        from openai import OpenAI
    except ImportError as e:  # pragma: no cover
        raise WriterError("The `openai` package is not installed: pip install -r requirements.txt") from e
    if not has_api_key():
        raise WriterError("No OpenAI API key is set. Add one in Settings (or .env), or use copy and paste.")

    try:
        resp = OpenAI().responses.parse(
            model=model or default_model(),
            input=[{"role": "system", "content": system}, {"role": "user", "content": user}],
            text_format=schema,
        )
    except Exception as e:  # network, auth, quota: surface the message
        raise WriterError(f"OpenAI call failed: {e}") from e
    if resp.output_parsed is None:
        raise WriterError("The model returned no structured output (it may have refused).")
    usage = resp.usage.model_dump() if getattr(resp, "usage", None) else {}
    return resp.output_parsed, usage


# ---------------------------------------------------------------- ChatGPT account (Codex CLI)

def find_codex() -> str | None:
    """The codex launcher. The packaged app may not inherit a shell's PATH, so look in the
    usual npm global folders too; COPILOT_CODEX overrides."""
    if os.environ.get("COPILOT_CODEX") and Path(os.environ["COPILOT_CODEX"]).exists():
        return os.environ["COPILOT_CODEX"]
    found = shutil.which("codex")
    if found:
        return found
    home = Path.home()
    candidates = [Path(os.environ.get("APPDATA", home / "AppData/Roaming")) / "npm",
                  home / "anaconda3", home / "miniconda3",
                  Path(os.environ.get("ProgramFiles", "C:/Program Files")) / "nodejs"]
    nvm = os.environ.get("NVM_SYMLINK")
    if nvm:
        candidates.append(Path(nvm))
    candidates += list(Path(os.environ.get("LOCALAPPDATA", home)).glob("*/nvm/.nodejs"))
    for folder in candidates:
        for name in ("codex.cmd", "codex.exe", "codex"):
            if (folder / name).exists():
                return str(folder / name)
    return None


def _run(args: list[str], **kw) -> subprocess.CompletedProcess:
    return subprocess.run(args, capture_output=True, text=True, encoding="utf-8", errors="replace",
                          creationflags=NO_WINDOW if sys.platform == "win32" else 0, **kw)


def codex_status() -> dict:
    """{installed, signed_in, path, detail} for the Settings screen."""
    path = find_codex()
    if not path:
        return {"installed": False, "signed_in": False, "path": None,
                "detail": "Codex CLI not found. Install it: npm install -g @openai/codex"}
    try:
        r = _run([path, "login", "status"], timeout=30)
    except (OSError, subprocess.TimeoutExpired) as e:
        return {"installed": True, "signed_in": False, "path": path, "detail": str(e)}
    text = (r.stdout + r.stderr).strip()
    return {"installed": True, "signed_in": r.returncode == 0, "path": path,
            "detail": text.splitlines()[-1] if text else ""}


def strict_schema(schema: type[BaseModel]) -> dict:
    """JSON schema in the strict form structured outputs expect (all fields required,
    no extra properties)."""
    from openai.lib._pydantic import to_strict_json_schema
    return to_strict_json_schema(schema)


def call_codex(system: str, user: str, schema: type[T] = ComposeOutput) -> tuple[T, dict]:
    path = find_codex()
    if not path:
        raise WriterError("Codex CLI isn't installed. Run `npm install -g @openai/codex`, then `codex login`.")
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        (work / "schema.json").write_text(json.dumps(strict_schema(schema)), encoding="utf-8")
        out_file = work / "reply.json"
        # The full prompt goes in on stdin as context; the argument is the instruction.
        # Read-only sandbox in an empty folder: the writer can't change anything on disk,
        # and nothing is saved to Codex's session history.
        args = [path, "exec", "Follow the instructions in the input exactly. Reply with only the JSON object.",
                "--output-schema", str(work / "schema.json"), "-o", str(out_file),
                "--sandbox", "read-only", "--skip-git-repo-check", "--ephemeral"]
        try:
            r = _run(args, input=f"{system}\n\n{user}", cwd=work, timeout=CODEX_TIMEOUT)
        except subprocess.TimeoutExpired as e:
            raise WriterError("ChatGPT (Codex) took longer than 10 minutes and was stopped.") from e
        except OSError as e:
            raise WriterError(f"Couldn't start Codex: {e}") from e
        reply = out_file.read_text(encoding="utf-8") if out_file.exists() else ""
        if r.returncode != 0 or not reply.strip():
            detail = (r.stderr or r.stdout).strip().splitlines()[-6:]
            hint = " Run `codex login` to sign in with your ChatGPT account." if "login" in " ".join(detail).lower() else ""
            raise WriterError("ChatGPT (Codex) failed: " + (" | ".join(detail) or f"exit {r.returncode}") + hint)
    start, end = reply.find("{"), reply.rfind("}")
    try:
        parsed = schema.model_validate_json(reply[start:end + 1])
    except Exception as e:
        raise WriterError(f"ChatGPT's reply didn't match the expected format: {e}") from e
    return parsed, {"mode": "chatgpt", "via": "codex exec"}
