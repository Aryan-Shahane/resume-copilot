"""The writer model call. Kept tiny so providers can be swapped (Gemini reviewer comes next)."""
from __future__ import annotations

import os

from .models import ComposeOutput


def default_model() -> str:
    return os.environ.get("COPILOT_WRITER_MODEL", "gpt-5")


def call_openai(system: str, user: str, model: str | None = None) -> tuple[ComposeOutput, dict]:
    """Returns the parsed resume composition plus token usage. Needs OPENAI_API_KEY."""
    try:
        from openai import OpenAI
    except ImportError as e:  # pragma: no cover
        raise SystemExit("The `openai` package is not installed: pip install -r requirements.txt") from e
    if not os.environ.get("OPENAI_API_KEY"):
        raise SystemExit("OPENAI_API_KEY is not set. Put it in .env, or use --dry-run / --reply.")

    client = OpenAI()
    resp = client.responses.parse(
        model=model or default_model(),
        input=[{"role": "system", "content": system}, {"role": "user", "content": user}],
        text_format=ComposeOutput,
    )
    if resp.output_parsed is None:
        raise SystemExit("The model returned no structured output (it may have refused).")
    usage = resp.usage.model_dump() if getattr(resp, "usage", None) else {}
    return resp.output_parsed, usage
