"""Reading and writing the YAML files that hold everything."""
from __future__ import annotations

import hashlib
import os
from pathlib import Path

import yaml

from .models import History, Layout, Resume

ROOT = Path(__file__).resolve().parent.parent


def _data_dir() -> Path:
    """Where history.yaml and preferences.yaml live.

    $COPILOT_DATA wins; otherwise a git-ignored `data.local/` if it exists (your real
    data); otherwise the committed `data/` sample.
    """
    if os.environ.get("COPILOT_DATA"):
        return Path(os.environ["COPILOT_DATA"]).expanduser().resolve()
    local = ROOT / "data.local"
    return local if local.is_dir() else ROOT / "data"


DATA = _data_dir()
APPLICATIONS = ROOT / "applications"
TEMPLATES = ROOT / "templates"


def load_env(path: Path = ROOT / ".env") -> None:
    """Minimal .env loader (KEY=VALUE lines); real environment variables win."""
    if not path.exists():
        return
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        os.environ.setdefault(key.strip(), value.strip().strip('"').strip("'"))


def read_yaml(path: Path) -> dict:
    with open(path, encoding="utf-8") as f:
        return yaml.safe_load(f) or {}


def write_yaml(path: Path, data: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        yaml.safe_dump(data, f, sort_keys=False, allow_unicode=True, width=120)


def load_history() -> History:
    return History.model_validate(read_yaml(DATA / "history.yaml"))


def load_preferences() -> dict:
    p = DATA / "preferences.yaml"
    return read_yaml(p) if p.exists() else {}


def load_layout(prefs: dict | None = None) -> Layout:
    prefs = load_preferences() if prefs is None else prefs
    return Layout.model_validate(prefs["layout"])


def load_resume(path: Path) -> Resume:
    return Resume.model_validate(read_yaml(path))


def save_resume(resume: Resume, path: Path) -> None:
    write_yaml(path, resume.model_dump(exclude_none=True))


def file_sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()[:12]
