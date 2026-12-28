"""Turn the writer's selection into a resume, checking every bullet against the history.

The writer chooses entries and writes bullets; this module decides what actually
lands. Bullets that fail evidence checks are dropped and reported. Layout limits
are enforced here rather than trusted to the model.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Literal

from .models import (Bullet, ComposeOutput, Entry, History, HistoryEntry, Layout, Resume,
                     Section, SkillGroup)
from .validate import EvidenceContext, Issue, check_evidence, check_text, skill_supported

Status = Literal["kept", "dropped"]


@dataclass
class BulletResult:
    text: str
    evidence: list[str]
    status: Status = "kept"
    issues: list[Issue] = field(default_factory=list)


@dataclass
class EntryResult:
    section_id: str
    entry_id: str
    heading: str
    reason: str
    status: Status = "kept"
    issues: list[Issue] = field(default_factory=list)
    bullets: list[BulletResult] = field(default_factory=list)


@dataclass
class SkillResult:
    label: str
    kept: list[str]
    dropped: list[str]


@dataclass
class Composition:
    resume: Resume
    entries: list[EntryResult]
    skills: list[SkillResult]
    left_out: list[HistoryEntry]           # usable entries the writer didn't pick
    layout_issues: list[Issue]


def _errors(issues: list[Issue]) -> bool:
    return any(i.severity == "error" for i in issues)


def _approved_bullets(entry: HistoryEntry, limit: int) -> list[BulletResult]:
    """Fallback for always-included entries the writer skipped: your approved wording."""
    out = [BulletResult(f.bullet, [f.id]) for f in entry.facts if f.status == "verified" and f.bullet]
    return out[:limit]


def compose(history: History, layout: Layout, out: ComposeOutput, ctx: EvidenceContext,
            resume_id: str) -> Composition:
    results: list[EntryResult] = []
    layout_issues: list[Issue] = []
    sections: list[Section] = []
    used: set[str] = set()
    proposed = {s.section_id: s for s in out.sections}

    for unknown in set(proposed) - {s.id for s in layout.sections if s.kind == "entries"}:
        layout_issues.append(Issue("error", f"Writer used unknown section '{unknown}'; ignored."))

    for sl in layout.sections:
        if sl.kind == "skills":
            continue
        section = Section(id=sl.id, title=sl.title)
        picks = list(proposed[sl.id].entries) if sl.id in proposed else []

        for pick in picks:
            entry = history.entry(pick.entry_id)
            res = EntryResult(sl.id, pick.entry_id, entry.heading if entry else pick.entry_id, pick.reason)
            results.append(res)
            if entry is None:
                res.issues.append(Issue("error", f"No entry '{pick.entry_id}' in history."))
            elif entry.kind not in sl.kinds:
                res.issues.append(Issue("error", f"'{entry.kind}' entries don't belong in {sl.title}."))
            elif entry.id in used:
                res.issues.append(Issue("error", "Already used in another section."))
            elif not sl.include_all and sl.max_entries is not None and len(section.entries) >= sl.max_entries:
                res.issues.append(Issue("error", f"Over the limit of {sl.max_entries} entries for {sl.title}."))
            if _errors(res.issues):
                res.status = "dropped"
                continue

            for b in pick.bullets:
                br = BulletResult(b.text, list(b.evidence))
                br.issues += check_evidence(b.evidence, ctx, entry.id)
                br.issues += check_text(b.text, b.evidence, ctx)
                kept_so_far = sum(x.status == "kept" for x in res.bullets)
                if not _errors(br.issues) and kept_so_far >= sl.max_bullets:
                    br.issues.append(Issue("error", f"Over the limit of {sl.max_bullets} bullets per entry."))
                if _errors(br.issues):
                    br.status = "dropped"
                res.bullets.append(br)

            kept = [b for b in res.bullets if b.status == "kept"]
            if not kept and not sl.include_all:
                res.status = "dropped"
                res.issues.append(Issue("error", "No bullets survived the evidence checks."))
                continue
            used.add(entry.id)
            section.entries.append(_render_entry(entry, kept))

        if sl.include_all:   # add anything the writer forgot, using approved wording
            for entry in history.entries:
                if entry.kind in sl.kinds and entry.id not in used:
                    res = EntryResult(sl.id, entry.id, entry.heading, "Always included (added automatically).",
                                      bullets=_approved_bullets(entry, sl.max_bullets))
                    results.append(res)
                    used.add(entry.id)
                    section.entries.append(_render_entry(entry, res.bullets))
        sections.append(section)

    skill_results: list[SkillResult] = []
    skills_layout = next((s for s in layout.sections if s.kind == "skills"), None)
    if skills_layout:
        groups = []
        for i, g in enumerate(out.skills):
            kept = [x for x in g.items if skill_supported(x, ctx)]
            dropped = [x for x in g.items if x not in kept]
            skill_results.append(SkillResult(g.label, kept, dropped))
            if kept and len(groups) < skills_layout.max_groups:
                groups.append(SkillGroup(id=f"skills-{i + 1}", label=g.label, items=kept))
        if len(out.skills) > skills_layout.max_groups:
            layout_issues.append(Issue("warning", f"Writer proposed {len(out.skills)} skill groups; "
                                                  f"kept the first {skills_layout.max_groups}."))
        sections.append(Section(id=skills_layout.id, title=skills_layout.title, kind="skills", groups=groups))

    # Keep the layout's section order.
    order = {s.id: i for i, s in enumerate(layout.sections)}
    sections.sort(key=lambda s: order[s.id])
    usable = {k for s in layout.sections for k in s.kinds}
    left_out = [e for e in history.entries if e.kind in usable and e.id not in used
                and any(f.status == "verified" for f in e.facts)]
    resume = Resume(id=resume_id, header=history.profile, sections=sections)
    return Composition(resume, results, skill_results, left_out, layout_issues)


def _render_entry(entry: HistoryEntry, bullets: list[BulletResult]) -> Entry:
    return Entry(id=entry.id, heading=entry.heading, subheading=entry.subheading,
                 location=entry.location, dates=entry.dates, tech=entry.tech,
                 bullets=[Bullet(id=f"{entry.id}-b{i}", text=b.text, evidence=b.evidence)
                          for i, b in enumerate(bullets, 1)])
