"""Data models: the fact base, baseline resumes, and the writer's structured output."""
from __future__ import annotations

from typing import Iterator, Literal

from pydantic import BaseModel


# ---------------------------------------------------------------- fact base

class Fact(BaseModel):
    """One verified (or not-yet-verified) claim about your background."""

    id: str
    category: Literal["experience", "project", "education", "skill", "award", "other"]
    org: str | None = None          # employer, lab, school, or project name
    role: str | None = None
    dates: str | None = None
    claim: str                      # the factual statement, in plain words
    tech: list[str] = []
    metrics: list[str] = []         # exact metric strings you can defend
    evidence: str | None = None     # where the proof lives (doc, repo, email...)
    status: Literal["verified", "unverified"] = "unverified"
    tags: list[str] = []

    def evidence_text(self) -> str:
        """All text a tailored bullet may legitimately draw from."""
        parts = [self.org or "", self.role or "", self.claim, *self.tech, *self.metrics, *self.tags]
        return " ".join(parts)


class FactBase(BaseModel):
    facts: list[Fact]

    def by_id(self) -> dict[str, Fact]:
        return {f.id: f for f in self.facts}


# ---------------------------------------------------------------- resumes

class Contact(BaseModel):
    text: str
    url: str | None = None


class Header(BaseModel):
    name: str
    contacts: list[Contact] = []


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
    tech: str | None = None         # e.g. a project's "Python, FastAPI, Redis" line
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
    revision: int = 1
    role_family: str
    header: Header
    sections: list[Section]

    # -- lookups -----------------------------------------------------------
    def iter_bullets(self) -> Iterator[tuple[Section, Entry, Bullet]]:
        for s in self.sections:
            for e in s.entries:
                for b in e.bullets:
                    yield s, e, b

    def find_bullet(self, bullet_id: str) -> tuple[Entry, Bullet] | None:
        for _, e, b in self.iter_bullets():
            if b.id == bullet_id:
                return e, b
        return None

    def find_entry(self, entry_id: str) -> Entry | None:
        for s in self.sections:
            for e in s.entries:
                if e.id == entry_id:
                    return e
        return None

    def find_section(self, section_id: str) -> Section | None:
        return next((s for s in self.sections if s.id == section_id), None)

    def find_skill_group(self, group_id: str) -> SkillGroup | None:
        for s in self.sections:
            for g in s.groups:
                if g.id == group_id:
                    return g
        return None

    def all_ids(self) -> list[str]:
        ids: list[str] = []
        for s in self.sections:
            ids.append(s.id)
            ids += [g.id for g in s.groups]
            for e in s.entries:
                ids.append(e.id)
                ids += [b.id for b in e.bullets]
        return ids

    def for_model(self) -> dict:
        """The resume without the header, so contact details never reach a model."""
        return self.model_dump(exclude={"header"}, exclude_none=True)


# ---------------------------------------------------------------- writer output
# Strict structured-output schemas need every field present, so optional values
# are nullable rather than defaulted.

class Requirement(BaseModel):
    text: str
    importance: Literal["essential", "preferred"]
    supported_by: list[str]         # fact ids; empty means a gap you don't cover


EditOp = Literal[
    "rewrite_bullet",    # target: bullet id      uses: text
    "add_bullet",        # target: entry id       uses: text (appended to the entry)
    "remove_bullet",     # target: bullet id
    "reorder_entries",   # target: section id     uses: order (entry ids)
    "reorder_bullets",   # target: entry id       uses: order (bullet ids)
    "set_skills",        # target: skill group id uses: items
]


class Edit(BaseModel):
    op: EditOp
    target_id: str
    text: str | None
    order: list[str] | None
    items: list[str] | None
    evidence: list[str]
    reason: str


class WriterOutput(BaseModel):
    requirements: list[Requirement]
    edits: list[Edit]
    notes: str
