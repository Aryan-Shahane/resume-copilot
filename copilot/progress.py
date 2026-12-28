"""What the pipeline is doing right now, so the app can show it while you wait.

One job runs at a time (it's a single-user desktop app), so this is a small shared record:
the planned stages, which one is current, and when each started. The UI polls it.
"""
from __future__ import annotations

import threading
import time

_lock = threading.Lock()
_state: dict = {"active": False}


def start(stages: list[tuple[str, str]]) -> None:
    """stages: [(key, label)] in the order they'll run."""
    with _lock:
        _state.clear()
        _state.update(active=True, started=time.time(), current=None, done=[], note="",
                      stages=[{"key": k, "label": label} for k, label in stages], stage_started=time.time())


def stage(key: str, note: str = "") -> None:
    with _lock:
        if not _state.get("active"):
            return
        if _state.get("current") and _state["current"] != key:
            _state["done"].append(_state["current"])
        _state.update(current=key, note=note, stage_started=time.time())


def note(text: str) -> None:
    with _lock:
        if _state.get("active"):
            _state["note"] = text


def skip(key: str) -> None:
    """A planned stage that won't run (e.g. no revision was needed)."""
    with _lock:
        if _state.get("active"):
            _state.setdefault("skipped", []).append(key)


def finish() -> None:
    with _lock:
        _state["active"] = False


def snapshot() -> dict:
    with _lock:
        s = dict(_state)
    if s.get("active"):
        now = time.time()
        s["elapsed"] = round(now - s["started"])
        s["stage_elapsed"] = round(now - s["stage_started"])
    return s
