"""Data models: your history, the page layout, the rendered resume, and the writer's output."""
from __future__ import annotations

from typing import Iterator, Literal

from pydantic import BaseModel

# ---------------------------------------------------------------- history
# history.yaml is the overview of everything you've done. It is broader than any
# one resume; the writer picks what's relevant for each job.


class Fact(BaseModel):
    """One claim you can defend in an interview."""

    id: str
    claim: str
    tech: list[str] = []
    metrics: list[str] = []         # exact metric strings; bullets may only use numbers found here
    details: str | None = None      # longer context the writer may draw on (scope, how, why)
    bullet: str | None = None       # your approved wording, reused when it fits
    evidence: str | None = None     # where the proof lives; never sent to a model
    status: Literal["verified", "unverified"] = "unverified"
    tags: list[str] = []


class Contact(BaseModel):
    text: str
    url: str | None = None


class Header(BaseModel):
    name: str
    contacts: list[Contact] = []


class HistoryEntry(BaseModel):
    """A job, research position, project, degree... with the facts that belong to it."""

    id: str
    kind: str                       # matched against layout section `kinds`
    heading: str
    subheading: str | None = None
    location: str | None = None
    dates: str | None = None
    tech: str | None = None         # e.g. a project's "Python, FastAPI, Redis" line
    facts: list[Fact] = []

    def context(self) -> str:
        return " ".join(x for x in (self.heading, self.subheading, self.tech) if x)


class History(BaseModel):
    profile: Header
    entries: list[HistoryEntry]
    skills: list[Fact] = []         # skills not tied to one entry (coursework, self-taught...)

    def fact_index(self) -> dict[str, tuple[Fact, HistoryEntry | None]]:
        idx: dict[str, tuple[Fact, HistoryEntry | None]] = {}
        for e in self.entries:
            for f in e.facts:
                idx[f.id] = (f, e)
        for f in self.skills:
            idx[f.id] = (f, None)
        return idx

    def entry(self, entry_id: str) -> HistoryEntry | None:
        return next((e for e in self.entries if e.id == entry_id), None)

    def all_ids(self) -> list[str]:
        ids = [e.id for e in self.entries]
        ids += [f.id for e in self.entries for f in e.facts]
        ids += [f.id for f in self.skills]
        return ids


def evidence_text(fact: Fact, entry: HistoryEntry | None) -> str:
    """All text a bullet citing this fact may legitimately draw from."""
    parts = [fact.claim, fact.details or "", fact.bullet or "", *fact.tech, *fact.metrics, *fact.tags]
    if entry:
        parts.append(entry.context())
    return " ".join(parts)


# ---------------------------------------------------------------- layout

class SectionLayout(BaseModel):
    id: str
    title: str
    kind: Literal["entries", "skills"] = "entries"
    kinds: list[str] = []           # which history entry kinds may go here
    include_all: bool = False       # e.g. education: every matching entry, always
    max_entries: int | None = None
    max_bullets: int = 3
    max_groups: int = 3             # skills sections


class Layout(BaseModel):
    max_pages: int = 1
    max_bullet_chars: int = 200
    sections: list[SectionLayout]

    def section(self, section_id: str) -> SectionLayout | None:
        return next((s for s in self.sections if s.id == section_id), None)


# ---------------------------------------------------------------- rendered resume
# What the template renders. Tailoring produces one of these per application,
# saved as resume.yaml so you can hand-edit and re-render it.

class Bullet(BaseModel):
    id: str
    text: str
    evidence: list[str] = []


class Entry(BaseModel):
    id: str
    heading: str
    subheading: str | None = None
    location: str | None = None
    dates: str | None = None
    tech: str | None = None
    bullets: list[Bullet] = []


class SkillGroup(BaseModel):
    id: str
    label: str
    items: list[str]


class Section(BaseModel):
    id: str
    title: str
    kind: Literal["entries", "skills"] = "entries"
    entries: list[Entry] = []
    groups: list[SkillGroup] = []


class Resume(BaseModel):
    id: str
    header: Header
    sections: list[Section]

    def iter_bullets(self) -> Iterator[tuple[Section, Entry, Bullet]]:
        for s in self.sections:
            for e in s.entries:
                for b in e.bullets:
                    yield s, e, b


# ---------------------------------------------------------------- writer output
# Strict structured-output schemas need every field present and no defaults.

class Requirement(BaseModel):
    text: str
    importance: Literal["essential", "preferred"]
    supported_by: list[str]         # fact ids; empty means a gap you don't cover


class BulletOut(BaseModel):
    text: str
    evidence: list[str]             # fact ids, all from this entry


class EntryOut(BaseModel):
    entry_id: str
    reason: str                     # why this experience was chosen for this job
    bullets: list[BulletOut]


class SectionOut(BaseModel):
    section_id: str
    entries: list[EntryOut]         # in display order


class SkillGroupOut(BaseModel):
    label: str
    items: list[str]


class ComposeOutput(BaseModel):
    requirements: list[Requirement]
    sections: list[SectionOut]
    skills: list[SkillGroupOut]
    notes: str
