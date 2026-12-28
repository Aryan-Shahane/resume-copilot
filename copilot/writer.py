"""The model call. Kept tiny so providers can be swapped."""
from __future__ import annotations

import os
from typing import TypeVar

from pydantic import BaseModel

from .models import ComposeOutput

T = TypeVar("T", bound=BaseModel)


class WriterError(RuntimeError):
    """The model could not be called or returned nothing usable."""


def default_model() -> str:
    return os.environ.get("COPILOT_WRITER_MODEL", "gpt-5")


def has_api_key() -> bool:
    return bool(os.environ.get("OPENAI_API_KEY"))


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
