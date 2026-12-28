"""Apply the writer's edits to a copy of the baseline, validating each one first.

Edits are applied in order against the *current* state, so e.g. a reorder that
follows an add_bullet sees the new bullet. Edits with errors are skipped and
reported; the baseline object passed in is never modified.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Literal

from .models import Bullet, Edit, Resume
from .validate import (EvidenceContext, Issue, check_edit_shape, check_evidence_ids,
                       check_skills, check_text)


@dataclass
class EditResult:
    index: int
    edit: Edit
    status: Literal["applied", "rejected"] = "applied"
    issues: list[Issue] = field(default_factory=list)
    before: str | None = None
    after: str | None = None
    new_id: str | None = None

    @property
    def has_errors(self) -> bool:
        return any(i.severity == "error" for i in self.issues)


def _err(msg: str) -> list[Issue]:
    return [Issue("error", msg)]


def _check_and_apply(r: Resume, edit: Edit, ctx: EvidenceContext, res: EditResult) -> None:
    issues = check_edit_shape(edit)
    if issues:
        res.issues += issues
        return

    if edit.op == "rewrite_bullet":
        found = r.find_bullet(edit.target_id)
        if not found:
            res.issues += _err(f"No bullet '{edit.target_id}'.")
            return
        _, bullet = found
        res.before = bullet.text
        res.issues += check_evidence_ids(edit.evidence, ctx)
        res.issues += check_text(edit.text, edit.evidence, ctx, original=bullet.text)
        res.after = edit.text
        if not res.has_errors:
            bullet.text, bullet.evidence = edit.text, list(edit.evidence)

    elif edit.op == "add_bullet":
        entry = r.find_entry(edit.target_id)
        if not entry:
            res.issues += _err(f"No entry '{edit.target_id}'.")
            return
        res.issues += check_evidence_ids(edit.evidence, ctx)
        res.issues += check_text(edit.text, edit.evidence, ctx)
        res.after = edit.text
        if not res.has_errors:
            existing = set(r.all_ids())
            n = 1
            while f"{entry.id}-new{n}" in existing:
                n += 1
            res.new_id = f"{entry.id}-new{n}"
            entry.bullets.append(Bullet(id=res.new_id, text=edit.text, evidence=list(edit.evidence)))

    elif edit.op == "remove_bullet":
        found = r.find_bullet(edit.target_id)
        if not found:
            res.issues += _err(f"No bullet '{edit.target_id}'.")
            return
        entry, bullet = found
        res.before = bullet.text
        entry.bullets = [b for b in entry.bullets if b.id != bullet.id]

    elif edit.op in ("reorder_entries", "reorder_bullets"):
        if edit.op == "reorder_entries":
            parent = r.find_section(edit.target_id)
            items = parent.entries if parent else None
        else:
            parent = r.find_entry(edit.target_id)
            items = parent.bullets if parent else None
        if parent is None:
            res.issues += _err(f"No {'section' if edit.op == 'reorder_entries' else 'entry'} '{edit.target_id}'.")
            return
        current = [x.id for x in items]
        if sorted(edit.order) != sorted(current):
            res.issues += _err(f"Order must list exactly these ids: {', '.join(current)}.")
            return
        res.before, res.after = ", ".join(current), ", ".join(edit.order)
        by_id = {x.id: x for x in items}
        reordered = [by_id[i] for i in edit.order]
        if edit.op == "reorder_entries":
            parent.entries = reordered
        else:
            parent.bullets = reordered

    elif edit.op == "set_skills":
        group = r.find_skill_group(edit.target_id)
        if not group:
            res.issues += _err(f"No skill group '{edit.target_id}'.")
            return
        res.before, res.after = ", ".join(group.items), ", ".join(edit.items)
        res.issues += check_skills(edit.items, ctx, existing=group.items)
        if not res.has_errors:
            group.items = list(edit.items)


def apply_edits(baseline: Resume, edits: list[Edit], ctx: EvidenceContext) -> tuple[Resume, list[EditResult]]:
    tailored = baseline.model_copy(deep=True)
    results: list[EditResult] = []
    for i, edit in enumerate(edits, 1):
        res = EditResult(index=i, edit=edit)
        _check_and_apply(tailored, edit, ctx, res)
        if res.has_errors:
            res.status = "rejected"
        results.append(res)
    return tailored, results
