"""Reading and writing the YAML files that hold everything."""
from __future__ import annotations

import hashlib
import os
from pathlib import Path

import yaml

from .models import FactBase, Resume

ROOT = Path(__file__).resolve().parent.parent
DATA = ROOT / "data"
BASELINES = DATA / "baselines"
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


def load_facts() -> FactBase:
    return FactBase.model_validate(read_yaml(DATA / "facts.yaml"))


def load_preferences() -> dict:
    p = DATA / "preferences.yaml"
    return read_yaml(p) if p.exists() else {}


def resolve_resume_path(name_or_path: str) -> Path:
    """Accept a baseline name ('general_swe') or a path to any resume YAML."""
    p = Path(name_or_path)
    if p.suffix in (".yaml", ".yml") and p.exists():
        return p
    candidate = BASELINES / f"{name_or_path}.yaml"
    if candidate.exists():
        return candidate
    raise FileNotFoundError(f"No baseline named '{name_or_path}' in {BASELINES} and no such file.")


def load_resume(name_or_path: str) -> Resume:
    return Resume.model_validate(read_yaml(resolve_resume_path(name_or_path)))


def save_resume(resume: Resume, path: Path) -> None:
    write_yaml(path, resume.model_dump(exclude_none=True))


def file_sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()[:12]
