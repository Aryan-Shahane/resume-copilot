"""Pick which verified facts the writer gets to see.

Deliberately simple: keyword overlap with the job description. With a few dozen
facts we send everything verified (ranked); filtering only kicks in as the fact
base grows. Swap in embeddings later if this stops being good enough.
"""
from __future__ import annotations

import re

from .models import Fact, FactBase, Resume

_WORD = re.compile(r"[a-z0-9][a-z0-9+#.\-]*[a-z0-9+#]|[a-z0-9]")
_STOP = set("""a an and are as at be by for from has have in is it of on or our the to we will with you your
this that their they who what work working team role experience ability strong skills including using
years year plus etc""".split())


def tokens(text: str) -> set[str]:
    return {t for t in _WORD.findall(text.lower()) if t not in _STOP and len(t) > 1}


def score(fact: Fact, job_tokens: set[str]) -> float:
    s = len(tokens(fact.claim) & job_tokens)
    s += 3 * len({t.lower() for t in fact.tech} & job_tokens)
    s += 2 * len({t.lower().replace("-", " ") for t in fact.tags} & job_tokens)
    return s


def select_facts(facts: FactBase, baseline: Resume, job_text: str,
                 limit: int = 40) -> list[tuple[Fact, float]]:
    job_tokens = tokens(job_text)
    verified = [f for f in facts.facts if f.status == "verified"]
    ranked = sorted(((f, score(f, job_tokens)) for f in verified), key=lambda x: -x[1])
    if len(ranked) <= limit:
        return ranked
    # Always keep facts the baseline already cites, then fill with the best matches.
    cited = {eid for _, _, b in baseline.iter_bullets() for eid in b.evidence}
    keep = [x for x in ranked if x[0].id in cited]
    rest = [x for x in ranked if x[0].id not in cited]
    return keep + rest[: max(0, limit - len(keep))]
