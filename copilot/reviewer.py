"""Independent review by a second model (Gemini) before anything reaches the PDF.

1. Gemini reads the posting on its own and lists what the role needs, so the writer can't
   hide a gap by leaving a requirement out of its table.
2. It critiques the draft: weak bullets, a stronger entry passed over, a requirement the
   facts support but the draft doesn't show, wording that goes beyond the facts.
3. The writer gets the critique and revises once.
4. The usual evidence checks then run on the revision, exactly as on any draft.

A failed review never blocks a resume: the first draft is used and the report says why.
"""
from __future__ import annotations

import json
import os
import time
import urllib.error
import urllib.request

from pydantic import BaseModel

from . import progress
from .models import ComposeOutput

API = "https://generativelanguage.googleapis.com/v1beta"
TIMEOUT = 180
FALLBACK_MODEL = "gemini-flash-lite-latest"
RETRY_WAITS = (4, 12)        # seconds between tries when Gemini is busy
BUSY = {429, 500, 503}


class ReviewIssue(BaseModel):
    where: str        # the bullet text or entry id the issue is about
    problem: str
    suggestion: str


class ReviewOut(BaseModel):
    requirements: list[str]          # read independently from the posting
    missed_requirements: list[str]   # in the posting but missing from the draft's table
    unshown_strengths: list[str]     # fact ids the draft should have used, with why
    issues: list[ReviewIssue]
    verdict: str                     # one or two sentences overall


class ReviewError(RuntimeError):
    pass


def reviewer_on() -> bool:
    return os.environ.get("COPILOT_REVIEWER", "").lower() == "gemini" and has_gemini_key()


def has_gemini_key() -> bool:
    return bool(os.environ.get("GEMINI_API_KEY"))


def reviewer_model() -> str:
    return os.environ.get("COPILOT_REVIEWER_MODEL", "gemini-flash-latest")


REVIEW_SYSTEM = """You review a tailored resume draft before it is sent. You did not write it.
Be specific and blunt; praise nothing. Every fact on the resume must come from the candidate's
fact list: never suggest adding anything that is not in it. Cite fact ids exactly as given.

Do this:
1. Read the job posting yourself and list every requirement (short phrases), essential first.
2. List requirements from your list that the draft's own requirements table omits.
3. Name facts from the list that would answer a requirement better than what the draft used.
4. For each weak bullet: vague, no result, a number buried, padded, or claiming more than its
   cited facts say. Quote the bullet in `where` and give a concrete fix that stays within the facts.
5. One- or two-sentence verdict."""


def review_prompt(brief: str, draft: ComposeOutput) -> str:
    """`brief` is the writer's own input: the posting, the candidate's facts and the layout."""
    return (f"<writer_brief>\n{brief}\n</writer_brief>\n\n"
            f"<draft>\n{draft.model_dump_json(indent=1)}\n</draft>")


def revise_prompt(original_user: str, draft: ComposeOutput, review: ReviewOut) -> str:
    return (original_user +
            "\n\n## Your first draft\n" + draft.model_dump_json(indent=1) +
            "\n\n## An independent reviewer's critique\n" + review.model_dump_json(indent=1) +
            "\n\nRevise the draft. Apply the critique where the cited facts support it, and ignore any "
            "suggestion that would need a fact not in the list. Add any missed requirements to the "
            "requirements table (as gaps if nothing supports them). Same rules and output format as before.")


def _post(url: str, body: dict, key: str) -> dict:
    req = urllib.request.Request(url, data=json.dumps(body).encode(), method="POST",
                                 headers={"Content-Type": "application/json", "x-goog-api-key": key})
    with urllib.request.urlopen(req, timeout=TIMEOUT) as r:
        return json.loads(r.read())


def _error_text(e: urllib.error.HTTPError) -> str:
    try:
        return json.loads(e.read()).get("error", {}).get("message", str(e))
    except Exception:
        return str(e)


def call_gemini(system: str, user: str, schema: type[BaseModel] = ReviewOut,
                model: str | None = None) -> BaseModel:
    key = os.environ.get("GEMINI_API_KEY", "")
    if not key:
        raise ReviewError("No Gemini API key is set.")
    primary = model or reviewer_model()
    body = {"systemInstruction": {"parts": [{"text": system}]},
            "contents": [{"role": "user", "parts": [{"text": user}]}],
            "generationConfig": {"responseMimeType": "application/json",
                                 "responseJsonSchema": schema.model_json_schema()}}
    data = _post_with_retry(primary, body, key)
    try:
        text = "".join(p.get("text", "") for p in data["candidates"][0]["content"]["parts"])
        return schema.model_validate_json(text[text.find("{"): text.rfind("}") + 1])
    except Exception as e:
        reason = (data.get("promptFeedback") or {}).get("blockReason") or \
                 (data.get("candidates") or [{}])[0].get("finishReason", "")
        raise ReviewError(f"Gemini's reply wasn't usable{f' ({reason})' if reason else ''}: {e}") from e


def _post_with_retry(primary: str, body: dict, key: str) -> dict:
    """Busy (429/5xx): wait and retry, then try the lighter model once before giving up."""
    models = [primary] + ([FALLBACK_MODEL] if primary != FALLBACK_MODEL else [])
    last = ""
    for m in models:
        for attempt in range(len(RETRY_WAITS) + 1 if m == primary else 1):
            try:
                return _post(f"{API}/models/{m}:generateContent", body, key)
            except urllib.error.HTTPError as e:
                last = f"({e.code}) {_error_text(e)}"
                if e.code not in BUSY:
                    raise ReviewError(f"Gemini refused the request {last}") from e
                if m == primary and attempt < len(RETRY_WAITS):
                    progress.note(f"Gemini is busy; trying again in {RETRY_WAITS[attempt]} seconds…")
                    time.sleep(RETRY_WAITS[attempt])
                elif m == primary:
                    progress.note("Gemini is still busy; switching to its lighter model…")
            except (urllib.error.URLError, TimeoutError, OSError) as e:
                raise ReviewError(f"Couldn't reach Gemini: {e}") from e
    raise ReviewError(f"Gemini is busy right now, so the first draft was used {last}")


def test_key(key: str) -> str | None:
    """None if the key works, else the reason."""
    req = urllib.request.Request(f"{API}/models?pageSize=1", headers={"x-goog-api-key": key})
    try:
        urllib.request.urlopen(req, timeout=30).read()
        return None
    except urllib.error.HTTPError as e:
        return _error_text(e)
    except Exception as e:
        return str(e)


def review_and_revise(system: str, user: str, draft: ComposeOutput,
                      rewrite) -> tuple[ComposeOutput, dict]:
    """Returns (output to use, review record). `rewrite(system, user)` calls the writer."""
    record: dict = {"reviewer": "gemini", "model": reviewer_model()}
    try:
        from .prompts import get
        review = call_gemini(get("reviewer"), review_prompt(user, draft))
    except ReviewError as e:
        record["error"] = str(e)
        return draft, record
    record["review"] = review.model_dump()
    if not (review.issues or review.missed_requirements or review.unshown_strengths):
        record["revised"] = False
        return draft, record
    try:
        revised = rewrite(system, revise_prompt(user, draft, review))
    except Exception as e:
        record["revised"] = False
        record["error"] = f"Revision failed, first draft used: {e}"
        return draft, record
    record["revised"] = True
    return revised, record


def report_section(record: dict | None) -> list[str]:
    if not record:
        return []
    lines = ["## Gemini review", ""]
    if record.get("error") and "review" not in record:
        return lines + [f"⚠️ The review didn't run, so this is the writer's first draft. {record['error']}", ""]
    r = record["review"]
    lines += [f"**Verdict:** {r['verdict']}", "",
              "The writer revised the draft with this critique, and the revision went through the same evidence "
              "checks." if record.get("revised") else "No revision was needed.", ""]
    if record.get("error"):
        lines += [f"⚠️ {record['error']}", ""]
    if r["missed_requirements"]:
        lines += ["**Requirements the first draft left out:**", ""] + [f"- {x}" for x in r["missed_requirements"]] + [""]
    if r["unshown_strengths"]:
        lines += ["**Facts it said were underused:**", ""] + [f"- {x}" for x in r["unshown_strengths"]] + [""]
    if r["issues"]:
        lines += ["**Critique:**", ""]
        for i in r["issues"]:
            lines += [f"- *{i['where']}*: {i['problem']} → {i['suggestion']}"]
        lines.append("")
    return lines
