"""The human-readable review: what changed, why, on what evidence, and what's flagged."""
from __future__ import annotations

from .apply import EditResult
from .models import Fact, WriterOutput
from .render import CompileResult

_ICON = {"error": "❌", "warning": "⚠️", "info": "ℹ️"}


def _quote(text: str | None) -> str:
    return "> " + (text or "").replace("\n", "\n> ")


def build_report(title: str, baseline_label: str, out: WriterOutput, results: list[EditResult],
                 facts: dict[str, Fact], compiled: CompileResult | None) -> str:
    applied = [r for r in results if r.status == "applied"]
    rejected = [r for r in results if r.status == "rejected"]
    flagged = [r for r in applied if r.issues]
    gaps = [q for q in out.requirements if not q.supported_by]

    lines = [f"# {title}", "",
             f"Baseline: `{baseline_label}`  ",
             f"Edits: **{len(applied)} applied** ({len(flagged)} flagged), **{len(rejected)} rejected**  ",
             f"Requirement gaps: **{len(gaps)}**", ""]

    if compiled is not None:
        pdf = f"`{compiled.pdf_path.name}`, {compiled.pages} page(s)" if compiled.pdf_path else "not built"
        lines += [f"PDF: {pdf}", ""]
        lines += [f"- ⚠️ {p}" for p in compiled.problems] + ([""] if compiled.problems else [])

    lines += ["## Requirements", "", "| Requirement | Type | Supported by |", "| --- | --- | --- |"]
    for q in out.requirements:
        unknown = [f for f in q.supported_by if f not in facts]
        support = ", ".join(f"`{f}`" for f in q.supported_by) or "**gap**"
        if unknown:
            support += f" ⚠️ unknown: {', '.join(unknown)}"
        lines.append(f"| {q.text.replace('|', '/')} | {q.importance} | {support} |")
    lines.append("")

    def edit_block(r: EditResult) -> list[str]:
        e = r.edit
        target = f"`{e.target_id}`" + (f" → new `{r.new_id}`" if r.new_id else "")
        block = [f"### {r.index}. {e.op} {target}", ""]
        if e.op in ("rewrite_bullet", "add_bullet", "remove_bullet"):
            if r.before is not None:
                block += ["**Before**", "", _quote(r.before), ""]
            if r.after is not None:
                block += ["**After**", "", _quote(r.after), ""]
        elif r.before is not None:
            block += [f"`{r.before}` → `{r.after}`", ""]
        block.append(f"**Why:** {e.reason}  ")
        if e.evidence:
            cites = []
            for fid in e.evidence:
                f = facts.get(fid)
                cites.append(f"`{fid}`" + (f" ({f.claim[:90]}{'…' if len(f.claim) > 90 else ''})" if f else ""))
            block.append("**Evidence:** " + "; ".join(cites) + "  ")
        for i in r.issues:
            block.append(f"{_ICON[i.severity]} {i.message}  ")
        return block + [""]

    if rejected:
        lines += ["## Rejected (failed evidence checks, not applied)", "",
                  "Fix the fact base or edit `resume.yaml` by hand if any of these are actually true.", ""]
        for r in rejected:
            lines += edit_block(r)
    if applied:
        lines += ["## Applied", ""]
        for r in applied:
            lines += edit_block(r)
    if out.notes.strip():
        lines += ["## Writer notes", "", out.notes.strip(), ""]
    lines += ["## Next steps", "",
              "1. Read the flagged and rejected edits above.",
              "2. Make any manual fixes in `resume.yaml`, then run "
              "`python -m copilot render <this folder>/resume.yaml`.",
              "3. Submit the PDF and record it with `python -m copilot status <this folder> submitted`.", ""]
    return "\n".join(lines)
