"""Pick which parts of your history the writer gets to see.

Deliberately simple: keyword overlap with the job description, scored per entry.
With a modest history everything verified is sent (ranked, most relevant first);
trimming only kicks in as the history grows. Swap in embeddings later if needed.
"""
from __future__ import annotations

import re

from .models import Fact, History, HistoryEntry, Layout

_WORD = re.compile(r"[a-z0-9][a-z0-9+#.\-]*[a-z0-9+#]|[a-z0-9]")
_STOP = set("""a an and are as at be by for from has have in is it of on or our the to we will with you your
this that their they who what work working team role experience ability strong skills including using
years year plus etc""".split())


def tokens(text: str) -> set[str]:
    return {t for t in _WORD.findall(text.lower()) if t not in _STOP and len(t) > 1}


def fact_score(fact: Fact, job_tokens: set[str]) -> float:
    s = len(tokens(fact.claim + " " + (fact.details or "")) & job_tokens)
    s += 3 * len({t.lower() for t in fact.tech} & job_tokens)
    s += 2 * len({t.lower().replace("-", " ") for t in fact.tags} & job_tokens)
    return s


def verified(entry: HistoryEntry) -> HistoryEntry:
    """A copy of the entry holding only its verified facts."""
    return entry.model_copy(update={"facts": [f for f in entry.facts if f.status == "verified"]})


def select_history(history: History, layout: Layout, job_text: str,
                   max_entries: int = 25) -> list[tuple[HistoryEntry, float]]:
    """Verified entries, best match first. Entries in `include_all` sections are always kept."""
    job_tokens = tokens(job_text)
    pinned_kinds = {k for s in layout.sections if s.include_all for k in s.kinds}
    usable_kinds = {k for s in layout.sections for k in s.kinds}
    ranked = []
    for e in history.entries:
        v = verified(e)
        if e.kind not in usable_kinds or (not v.facts and e.kind not in pinned_kinds):
            continue
        ranked.append((v, sum(fact_score(f, job_tokens) for f in v.facts)))
    ranked.sort(key=lambda x: -x[1])
    pinned = [x for x in ranked if x[0].kind in pinned_kinds]
    rest = [x for x in ranked if x[0].kind not in pinned_kinds]
    return pinned + rest[: max(0, max_entries - len(pinned))]


def verified_skills(history: History) -> list[Fact]:
    return [f for f in history.skills if f.status == "verified"]
