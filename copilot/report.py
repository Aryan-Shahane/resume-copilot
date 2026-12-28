"""The human-readable review: what was chosen, why, on what evidence, and what's flagged."""
from __future__ import annotations

from .compose import BulletResult, Composition
from .models import ComposeOutput, Fact, HistoryEntry
from .render import CompileResult

_ICON = {"error": "❌", "warning": "⚠️", "info": "ℹ️"}


def build_report(title: str, out: ComposeOutput, comp: Composition,
                 facts: dict[str, tuple[Fact, HistoryEntry | None]],
                 compiled: CompileResult | None) -> str:
    kept_entries = [e for e in comp.entries if e.status == "kept"]
    all_bullets = [b for e in comp.entries for b in e.bullets]
    dropped_bullets = [b for b in all_bullets if b.status == "dropped"]
    flagged = [b for b in all_bullets if b.status == "kept" and b.issues]
    gaps = [q for q in out.requirements if not q.supported_by]

    lines = [f"# {title}", "",
             f"Entries chosen: **{len(kept_entries)}**  ",
             f"Bullets: **{len(all_bullets) - len(dropped_bullets)} kept** ({len(flagged)} flagged), "
             f"**{len(dropped_bullets)} dropped**  ",
             f"Requirement gaps: **{len(gaps)}**", ""]
    if compiled is not None:
        pdf = f"`{compiled.pdf_path.name}`, {compiled.pages} page(s)" if compiled.pdf_path else "not built"
        lines += [f"PDF: {pdf}", ""] + [f"- ⚠️ {p}" for p in compiled.problems]
        lines += [""] if compiled.problems else []
    for i in comp.layout_issues:
        lines.append(f"{_ICON[i.severity]} {i.message}  ")

    lines += ["## Requirements", "", "| Requirement | Type | Supported by |", "| --- | --- | --- |"]
    for q in out.requirements:
        unknown = [f for f in q.supported_by if f not in facts]
        support = ", ".join(f"`{f}`" for f in q.supported_by) or "**gap**"
        if unknown:
            support += f" ⚠️ unknown: {', '.join(unknown)}"
        lines.append(f"| {q.text.replace('|', '/')} | {q.importance} | {support} |")
    lines.append("")

    def bullet_lines(b: BulletResult) -> list[str]:
        mark = "~~" if b.status == "dropped" else ""
        out_lines = [f"- {mark}{b.text}{mark}  "]
        cites = []
        for fid in b.evidence:
            f = facts.get(fid)
            cites.append(f"`{fid}`" + (f" ({f[0].claim[:80]}{'…' if len(f[0].claim) > 80 else ''})" if f else ""))
        if cites:
            out_lines.append("  evidence: " + "; ".join(cites) + "  ")
        out_lines += [f"  {_ICON[i.severity]} {i.message}  " for i in b.issues]
        return out_lines

    lines += ["## The resume, section by section", "",
              "Struck-through bullets failed the evidence checks and are **not** in the resume.", ""]
    current = None
    for e in comp.entries:
        if e.section_id != current:
            current = e.section_id
            lines += [f"### {current}", ""]
        status = "" if e.status == "kept" else " — **dropped**"
        lines += [f"**{e.heading}** (`{e.entry_id}`){status}  ", f"Why: {e.reason}  "]
        lines += [f"{_ICON[i.severity]} {i.message}  " for i in e.issues]
        for b in e.bullets:
            lines += bullet_lines(b)
        lines.append("")

    if comp.skills:
        lines += ["### skills", ""]
        for s in comp.skills:
            lines.append(f"- **{s.label}:** {', '.join(s.kept) or '(none)'}"
                         + (f"  \n  ❌ dropped, no verified fact: {', '.join(s.dropped)}" if s.dropped else ""))
        lines.append("")

    if comp.left_out:
        lines += ["## Left out", "", "Usable experiences the writer didn't pick for this job:", ""]
        lines += [f"- {e.heading}" + (f", {e.subheading}" if e.subheading else "") + f" (`{e.id}`)"
                  for e in comp.left_out]
        lines.append("")
    if out.notes.strip():
        lines += ["## Writer notes", "", out.notes.strip(), ""]
    lines += ["## Next steps", "",
              "1. Read the flagged and dropped items above.",
              "2. Fix anything by hand in `resume.yaml`, then run "
              "`python -m copilot render <this folder>/resume.yaml`.",
              "3. Like a bullet? Copy it into that fact's `bullet:` in history.yaml so it gets reused.",
              "4. After applying, record it: `python -m copilot status <this folder> submitted`.", ""]
    return "\n".join(lines)
