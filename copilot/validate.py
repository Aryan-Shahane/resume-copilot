"""Deterministic evidence checks. These outrank any model's judgment.

Errors block an edit from being applied; warnings let it through but flag it.
- error:   cited fact missing or unverified; number not found in the evidence;
           a known technology the cited facts don't mention; bad target or order.
           a job-posting term the writer itself listed as an unmet requirement.
- warning: a job-posting term not found in the evidence (heuristic); bullet too long.
"""
from __future__ import annotations

import re
from dataclasses import dataclass
from typing import Literal

from .models import Edit, Fact, Resume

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


def _has_term(term: str, text: str, case_sensitive: bool = False) -> bool:
    pattern = r"(?<![A-Za-z0-9])" + re.escape(term) + r"(?![A-Za-z0-9+#])"
    flags = 0 if case_sensitive else re.IGNORECASE
    return re.search(pattern, text, flags=flags) is not None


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
    facts: dict[str, Fact]
    known_tech: set[str]          # every technology named anywhere in the fact base or baseline
    posting_terms: set[str]
    max_chars: int = 200
    gap_text: str = ""            # requirements the writer itself said are unsupported


def build_context(facts: dict[str, Fact], baseline: Resume, job_text: str,
                  max_chars: int = 200, gaps: list[str] | None = None) -> EvidenceContext:
    known = {t for f in facts.values() for t in f.tech}
    known |= {i for s in baseline.sections for g in s.groups for i in g.items}
    return EvidenceContext(facts=facts, known_tech=known, posting_terms=job_terms(job_text),
                           max_chars=max_chars, gap_text=" ".join(gaps or []))


def check_evidence_ids(ids: list[str], ctx: EvidenceContext) -> list[Issue]:
    issues = []
    if not ids:
        issues.append(Issue("error", "No evidence cited."))
    for fid in ids:
        fact = ctx.facts.get(fid)
        if fact is None:
            issues.append(Issue("error", f"Cites unknown fact '{fid}'."))
        elif fact.status != "verified":
            issues.append(Issue("error", f"Cites unverified fact '{fid}' -- verify it in facts.yaml first."))
    return issues


def check_text(text: str, evidence_ids: list[str], ctx: EvidenceContext,
               original: str = "") -> list[Issue]:
    """Is every number and technology in `text` backed by the cited facts (or the original bullet)?"""
    issues: list[Issue] = []
    plain = text.replace("**", "")
    source = " ".join(ctx.facts[f].evidence_text() for f in evidence_ids if f in ctx.facts)
    source += " " + original.replace("**", "")

    missing_nums = sorted(numbers_in(plain) - numbers_in(source))
    if missing_nums:
        issues.append(Issue("error", f"Number(s) not in the cited evidence: {', '.join(missing_nums)}."))

    flagged: set[str] = set()
    for term in sorted(ctx.known_tech, key=len, reverse=True):
        # Case-sensitive in the new text so "Go"/"Data" don't match ordinary words.
        if _has_term(term, plain, case_sensitive=True) and not _has_term(term, source):
            flagged.add(term.lower())
            issues.append(Issue("error", f"Mentions '{term}', which the cited facts don't support."))
    for term in sorted(ctx.posting_terms):
        if term.lower() in flagged:
            continue
        if not (_has_term(term, plain, case_sensitive=True) and not _has_term(term, source)):
            continue
        if _has_term(term, ctx.gap_text):
            issues.append(Issue("error", f"Uses '{term}', which the writer itself listed as a gap."))
        else:
            issues.append(Issue("warning", f"Uses job-posting term '{term}' that isn't in the cited evidence -- confirm it's accurate."))

    if len(plain) > ctx.max_chars:
        issues.append(Issue("warning", f"Bullet is {len(plain)} characters (limit {ctx.max_chars})."))
    return issues


def check_skills(items: list[str], ctx: EvidenceContext, existing: list[str]) -> list[Issue]:
    supported = {i.lower() for i in existing}
    for f in ctx.facts.values():
        if f.status == "verified":
            supported |= {t.lower() for t in f.tech}
    bad = [i for i in items if i.lower() not in supported
           and not any(_has_term(i, f.claim) for f in ctx.facts.values() if f.status == "verified")]
    return [Issue("error", f"Skill(s) not backed by any verified fact: {', '.join(bad)}.")] if bad else []


def check_edit_shape(edit: Edit) -> list[Issue]:
    needs = {"rewrite_bullet": "text", "add_bullet": "text", "reorder_entries": "order",
             "reorder_bullets": "order", "set_skills": "items"}.get(edit.op)
    if needs and not getattr(edit, needs):
        return [Issue("error", f"'{edit.op}' needs a non-empty '{needs}'.")]
    return []
