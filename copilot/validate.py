"""Deterministic evidence checks. These outrank any model's judgment.

Errors drop the bullet (or skill); warnings keep it but flag it for you.
- error:   cited fact missing or unverified; fact from a different experience;
           number not found in the cited facts; a known technology the cited facts
           don't mention; a job-posting term the writer itself listed as a gap.
- warning: another job-posting term not found in the cited facts (heuristic); bullet too long.
"""
from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import Literal

from .models import Fact, History, HistoryEntry, evidence_text
from .spotlight import copied_phrase

Severity = Literal["error", "warning", "info"]


@dataclass
class Issue:
    severity: Severity
    message: str


_NUM = re.compile(r"\d+(?:[.,]\d+)*")
_TERM = re.compile(r"[A-Za-z][A-Za-z0-9+#./\-]*[A-Za-z0-9+#]|[A-Za-z]")
_SENTENCE_START = set(".!?:;\n•*-–—(\"'")
_COMMON_CAPS = {"I", "A", "US", "USA", "OR", "AND", "EEO", "PTO", "TBD", "BS", "MS", "PhD", "BA",
                "N/A", "LLC", "Inc", "Ltd"}


def numbers_in(text: str) -> set[str]:
    return {n.replace(",", "").rstrip(".") for n in _NUM.findall(text)}


def has_term(term: str, text: str, case_sensitive: bool = False) -> bool:
    pattern = r"(?<![A-Za-z0-9])" + re.escape(term) + r"(?![A-Za-z0-9+#])"
    return re.search(pattern, text, flags=0 if case_sensitive else re.IGNORECASE) is not None


def job_terms(job_text: str) -> set[str]:
    """Technology-looking terms from the posting: acronyms, CamelCase, C++/Node.js style
    tokens, and capitalized words that are not just starting a sentence."""
    terms: set[str] = set()
    for m in _TERM.finditer(job_text):
        tok = m.group(0).rstrip(".")
        if len(tok) < 2 or tok in _COMMON_CAPS:
            continue
        techy = (any(c.isdigit() for c in tok) or any(c in "+#" for c in tok)
                 or (any(c.isupper() for c in tok[1:]) and any(c.isalpha() for c in tok))
                 or ("." in tok[1:] and tok[0].isalpha()))
        if techy:
            terms.add(tok)
            continue
        if tok[0].isupper():
            before = job_text[: m.start()].rstrip(" \t")
            if before and before[-1] not in _SENTENCE_START:
                terms.add(tok)
    return terms


@dataclass
class EvidenceContext:
    facts: dict[str, tuple[Fact, HistoryEntry | None]]
    known_tech: set[str]          # every technology named anywhere in the history
    posting_terms: set[str]
    max_chars: int = 200
    gap_text: str = ""            # requirements the writer itself said are unsupported
    ref_shingles: set = field(default_factory=set)  # Spotlight reference resumes (copy guard)


def build_context(history: History, job_text: str, max_chars: int = 200,
                  gaps: list[str] | None = None, ref_shingles: set | None = None) -> EvidenceContext:
    idx = history.fact_index()
    known = {t for f, _ in idx.values() for t in f.tech}
    known |= {t.strip() for e in history.entries if e.tech for t in e.tech.split(",") if t.strip()}
    return EvidenceContext(facts=idx, known_tech=known, posting_terms=job_terms(job_text),
                           max_chars=max_chars, gap_text=" ".join(gaps or []),
                           ref_shingles=ref_shingles or set())


def check_evidence(ids: list[str], ctx: EvidenceContext, entry_id: str) -> list[Issue]:
    issues = []
    if not ids:
        issues.append(Issue("error", "No evidence cited."))
    for fid in ids:
        if fid not in ctx.facts:
            issues.append(Issue("error", f"Cites unknown fact '{fid}'."))
            continue
        fact, owner = ctx.facts[fid]
        if fact.status != "verified":
            issues.append(Issue("error", f"Cites unverified fact '{fid}' -- verify it in history.yaml first."))
        if owner is not None and owner.id != entry_id:
            issues.append(Issue("error", f"Cites '{fid}', which belongs to '{owner.id}', not this entry."))
    return issues


def check_text(text: str, evidence_ids: list[str], ctx: EvidenceContext) -> list[Issue]:
    """Is every number and technology in `text` backed by the cited facts?"""
    issues: list[Issue] = []
    plain = text.replace("**", "")
    source = " ".join(evidence_text(*ctx.facts[f]) for f in evidence_ids if f in ctx.facts)

    missing_nums = sorted(numbers_in(plain) - numbers_in(source))
    if missing_nums:
        issues.append(Issue("error", f"Number(s) not in the cited facts: {', '.join(missing_nums)}."))

    copied = copied_phrase(plain, ctx.ref_shingles, source)
    if copied:
        issues.append(Issue("error", f"Copies a reference resume (\"{copied}\"). Write it in your own words."))

    flagged: set[str] = set()
    for term in sorted(ctx.known_tech, key=len, reverse=True):
        # Case-sensitive in the new text so "Go"/"Data" don't match ordinary words.
        if has_term(term, plain, case_sensitive=True) and not has_term(term, source):
            flagged.add(term.lower())
            issues.append(Issue("error", f"Mentions '{term}', which the cited facts don't support."))
    for term in sorted(ctx.posting_terms):
        if term.lower() in flagged:
            continue
        if not (has_term(term, plain, case_sensitive=True) and not has_term(term, source)):
            continue
        if has_term(term, ctx.gap_text):
            issues.append(Issue("error", f"Uses '{term}', which the writer itself listed as a gap."))
        else:
            issues.append(Issue("warning", f"Uses job-posting term '{term}' that isn't in the cited facts -- confirm it's accurate."))

    if len(plain) > ctx.max_chars:
        issues.append(Issue("warning", f"Bullet is {len(plain)} characters (limit {ctx.max_chars})."))
    return issues


def skill_supported(item: str, ctx: EvidenceContext) -> bool:
    for fact, entry in ctx.facts.values():
        if fact.status != "verified":
            continue
        if any(item.lower() == t.lower() for t in fact.tech) or has_term(item, fact.claim):
            return True
        if entry and entry.tech and has_term(item, entry.tech):
            return True
    return False
