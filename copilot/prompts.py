"""The instructions sent to ChatGPT and Gemini, which the user can view and edit in Settings.

An edited prompt is saved in the data folder (prompts/<key>.md) and used instead of the built-in one;
deleting it restores the default. Edits change what the models are asked to do, never the checks:
every bullet is still validated against the user's facts in code."""
from __future__ import annotations

from . import store

INFO = {
    "writer": ("ChatGPT writer", "The instructions ChatGPT gets for every new resume. "
               "The job posting, your facts and the layout are added after them."),
    "reviewer": ("Gemini reviewer", "The instructions Gemini gets when it reviews a draft. "
                 "The writer's brief and the draft are added after them."),
    "chat": ("Chat revisions", "Added after your message when you ask ChatGPT for a change. "
             "It must contain {message}, which is replaced by what you type."),
}


def folder():
    return store.DATA / "prompts"


def default(key: str) -> str:
    if key == "writer":
        from .prompt import SYSTEM
        return SYSTEM
    if key == "reviewer":
        from .reviewer import REVIEW_SYSTEM
        return REVIEW_SYSTEM
    if key == "chat":
        from .service import CHAT_RULES
        return CHAT_RULES
    raise KeyError(key)


def get(key: str) -> str:
    f = folder() / f"{key}.md"
    if f.exists():
        text = f.read_text(encoding="utf-8").strip()
        if text:
            return text
    return default(key)


def save(key: str, text: str) -> None:
    if key not in INFO:
        raise ValueError("Unknown prompt.")
    text = text.replace("\r\n", "\n").strip()
    if not text:
        raise ValueError("The prompt can't be empty. Use Reset to go back to the default.")
    if key == "chat":
        if "{message}" not in text:
            raise ValueError("The chat prompt must contain {message}, where your request goes.")
        try:
            text.format(message="")
        except (KeyError, IndexError, ValueError):
            raise ValueError("Other curly braces in the chat prompt must be doubled, like {{ and }}.")
    if text == default(key).strip():
        return reset(key)
    folder().mkdir(exist_ok=True)
    (folder() / f"{key}.md").write_text(text + "\n", encoding="utf-8")


def reset(key: str) -> None:
    if key not in INFO:
        raise ValueError("Unknown prompt.")
    (folder() / f"{key}.md").unlink(missing_ok=True)


def listing() -> list[dict]:
    return [{"key": k, "label": label, "about": about, "text": get(k), "default": default(k),
             "custom": (folder() / f"{k}.md").exists()} for k, (label, about) in INFO.items()]
