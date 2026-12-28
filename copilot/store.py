"""Reading and writing the YAML files that hold everything."""
from __future__ import annotations

import hashlib
import os
import shutil
import sys
from pathlib import Path

import yaml

from .models import History, Layout, Resume

ROOT = Path(__file__).resolve().parent.parent
# Inside the packaged app, bundled files (templates, sample data) are unpacked here.
BUNDLE = Path(getattr(sys, "_MEIPASS", ROOT))
FROZEN = getattr(sys, "frozen", False)


def _documents() -> Path:
    """The Documents folder Explorer shows (often redirected to OneDrive)."""
    if sys.platform == "win32":
        try:
            import ctypes
            from ctypes import wintypes
            buf = ctypes.create_unicode_buffer(wintypes.MAX_PATH)
            if ctypes.windll.shell32.SHGetFolderPathW(None, 5, None, 0, buf) == 0:  # CSIDL_PERSONAL
                return Path(buf.value)
        except Exception:
            pass
    return Path.home() / "Documents"


HOME = _documents() / "ResumeCopilot"


def _data_dir() -> Path:
    """The one folder holding history.yaml, preferences.yaml, references/, applications/ and .env.

    $COPILOT_DATA wins. Then Documents/ResumeCopilot (always, for the packaged app; for the
    CLI, if it exists). Then a git-ignored `data.local/` if it exists. Then the `data/` sample.
    """
    if os.environ.get("COPILOT_DATA"):
        return Path(os.environ["COPILOT_DATA"]).expanduser().resolve()
    if FROZEN or HOME.is_dir():
        return HOME
    local = ROOT / "data.local"
    return local if local.is_dir() else ROOT / "data"


DATA = _data_dir()
APPLICATIONS = DATA / "applications"
REFERENCES = DATA / "references"
PRACTICES = DATA / "practices.yaml"
ENV_FILE = DATA / ".env"
TEMPLATES = BUNDLE / "templates"


def ensure_data() -> bool:
    """First run: seed the data folder with the sample files. Returns True if it seeded."""
    seeded = False
    DATA.mkdir(parents=True, exist_ok=True)
    for name in ("history.yaml", "preferences.yaml"):
        if not (DATA / name).exists():
            shutil.copyfile(BUNDLE / "data" / name, DATA / name)
            seeded = True
    REFERENCES.mkdir(exist_ok=True)
    APPLICATIONS.mkdir(exist_ok=True)
    return seeded


def load_env() -> None:
    """Minimal .env loader (KEY=VALUE lines); real environment variables win."""
    for path in (ENV_FILE, ROOT / ".env"):
        if not path.exists():
            continue
        for line in path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, value = line.split("=", 1)
            os.environ.setdefault(key.strip(), value.strip().strip('"').strip("'"))


def save_env_value(key: str, value: str) -> None:
    """Set KEY=value in the data folder's .env (and in this process)."""
    lines = ENV_FILE.read_text(encoding="utf-8").splitlines() if ENV_FILE.exists() else []
    lines = [ln for ln in lines if not ln.strip().startswith(f"{key}=")]
    if value:
        lines.append(f"{key}={value}")
        os.environ[key] = value
    else:
        os.environ.pop(key, None)
    ENV_FILE.write_text("\n".join(lines) + ("\n" if lines else ""), encoding="utf-8")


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
