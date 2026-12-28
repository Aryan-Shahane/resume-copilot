"""Command line: `python -m copilot <command>`.

  check                          lint facts + baselines (ids, evidence links)
  render <baseline|resume.yaml>  render .tex (+ .pdf if a LaTeX engine is installed)
  tailor <job.txt> [...]         tailor a baseline to a job posting
  status <application dir> <stage> [--note ...]   record application progress
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from datetime import date, datetime
from pathlib import Path

from . import store
from .apply import apply_edits
from .models import Resume, WriterOutput
from .prompt import SYSTEM, build_user_prompt
from .render import compile_pdf, render_tex
from .report import build_report
from .retrieve import select_facts
from .validate import build_context


def _slug(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")[:40] or "job"


def _plain_bullets(resume: Resume) -> list[str]:
    return [b.text.replace("**", "") for _, _, b in resume.iter_bullets()]


def _render_and_compile(resume: Resume, out_dir: Path, stem: str, max_pages: int | None):
    out_dir.mkdir(parents=True, exist_ok=True)
    tex_path = out_dir / f"{stem}.tex"
    tex_path.write_text(render_tex(resume), encoding="utf-8")
    return compile_pdf(tex_path, max_pages=max_pages, expect_text=_plain_bullets(resume))


def _print_compile(result) -> None:
    print(f"  tex: {result.tex_path}")
    if result.pdf_path:
        print(f"  pdf: {result.pdf_path} ({result.pages} page(s), via {result.engine})")
    for p in result.problems:
        print(f"  ! {p}")


# ---------------------------------------------------------------- commands

def cmd_check(_: argparse.Namespace) -> int:
    facts = store.load_facts()
    by_id = facts.by_id()
    problems: list[str] = []
    if len(by_id) != len(facts.facts):
        problems.append("Duplicate fact ids in facts.yaml.")
    for path in sorted(store.BASELINES.glob("*.yaml")):
        r = Resume.model_validate(store.read_yaml(path))
        ids = r.all_ids()
        dupes = {i for i in ids if ids.count(i) > 1}
        if dupes:
            problems.append(f"{path.name}: duplicate ids {sorted(dupes)}")
        for _, _, b in r.iter_bullets():
            if not b.evidence:
                problems.append(f"{path.name}: bullet '{b.id}' cites no evidence")
            for fid in b.evidence:
                if fid not in by_id:
                    problems.append(f"{path.name}: bullet '{b.id}' cites unknown fact '{fid}'")
                elif by_id[fid].status != "verified":
                    problems.append(f"{path.name}: bullet '{b.id}' cites unverified fact '{fid}'")
        print(f"checked {path.name}: {len(list(r.iter_bullets()))} bullets")
    unverified = [f.id for f in facts.facts if f.status != "verified"]
    print(f"facts: {len(facts.facts)} total, {len(unverified)} unverified"
          + (f" ({', '.join(unverified)})" if unverified else ""))
    for p in problems:
        print(f"  ! {p}")
    print("OK" if not problems else f"{len(problems)} problem(s)")
    return 1 if problems else 0


def cmd_render(args: argparse.Namespace) -> int:
    path = store.resolve_resume_path(args.resume)
    resume = store.load_resume(args.resume)
    out_dir = Path(args.out) if args.out else (
        path.parent if store.BASELINES not in path.resolve().parents else store.ROOT / "out")
    max_pages = store.load_preferences().get("max_pages", 1)
    result = _render_and_compile(resume, out_dir, path.stem if path.stem != "resume" else "resume", max_pages)
    _print_compile(result)
    return 0


def cmd_tailor(args: argparse.Namespace) -> int:
    job_text = Path(args.job).read_text(encoding="utf-8")
    baseline_path = store.resolve_resume_path(args.baseline)
    baseline = store.load_resume(args.baseline)
    facts = store.load_facts()
    prefs = store.load_preferences()

    label = " ".join(x for x in (args.company, args.title) if x) or Path(args.job).stem
    app_dir = store.APPLICATIONS / f"{date.today():%Y-%m-%d}-{_slug(label)}"
    if app_dir.exists() and not args.force:
        print(f"{app_dir} already exists; pass --force to overwrite it.", file=sys.stderr)
        return 1
    app_dir.mkdir(parents=True, exist_ok=True)
    (app_dir / "job.txt").write_text(job_text, encoding="utf-8")

    selected = select_facts(facts, baseline, job_text)
    user_prompt = build_user_prompt(baseline, [f for f, _ in selected], prefs, job_text)
    (app_dir / "prompt.md").write_text(f"# System\n\n{SYSTEM}\n\n# User\n\n{user_prompt}", encoding="utf-8")

    meta = {
        "label": label, "company": args.company, "title": args.title, "url": args.url,
        "created": datetime.now().isoformat(timespec="seconds"),
        "baseline": {"id": baseline.id, "revision": baseline.revision,
                     "file": baseline_path.name, "sha": store.file_sha(baseline_path)},
        "facts_sent": [f.id for f, _ in selected],
        "status": "draft",
    }

    if args.dry_run:
        (app_dir / "writer_schema.json").write_text(
            json.dumps(WriterOutput.model_json_schema(), indent=2), encoding="utf-8")
        meta["writer"] = {"mode": "dry-run"}
        (app_dir / "meta.json").write_text(json.dumps(meta, indent=2), encoding="utf-8")
        print(f"Dry run: wrote {app_dir / 'prompt.md'} and writer_schema.json.")
        print("Paste the prompt into any chat model, ask for JSON matching the schema, save it, then:")
        print(f"  python -m copilot tailor {args.job} --baseline {args.baseline} --edits <file.json> --force"
              + (f" --company \"{args.company}\"" if args.company else "")
              + (f" --title \"{args.title}\"" if args.title else ""))
        return 0

    if args.edits:
        output = WriterOutput.model_validate_json(Path(args.edits).read_text(encoding="utf-8"))
        meta["writer"] = {"mode": "file", "source": str(args.edits)}
    else:
        from .writer import call_openai, default_model
        model = args.model or default_model()
        print(f"Calling writer ({model})...")
        output, usage = call_openai(SYSTEM, user_prompt, model)
        meta["writer"] = {"mode": "openai", "model": model, "usage": usage}
    (app_dir / "writer_output.json").write_text(output.model_dump_json(indent=2), encoding="utf-8")

    gaps = [q.text for q in output.requirements if not q.supported_by]
    ctx = build_context(facts.by_id(), baseline, job_text, prefs.get("max_bullet_chars", 200), gaps)
    tailored, results = apply_edits(baseline, output.edits, ctx)
    tailored.id = f"{baseline.id}@{app_dir.name}"
    store.save_resume(tailored, app_dir / "resume.yaml")

    compiled = _render_and_compile(tailored, app_dir, "resume", prefs.get("max_pages", 1))
    report = build_report(label, f"{baseline.id} r{baseline.revision}", output, results,
                          facts.by_id(), compiled)
    (app_dir / "changes.md").write_text(report, encoding="utf-8")

    meta["edits"] = {"applied": sum(r.status == "applied" for r in results),
                     "rejected": sum(r.status == "rejected" for r in results),
                     "flagged": sum(r.status == "applied" and bool(r.issues) for r in results)}
    (app_dir / "meta.json").write_text(json.dumps(meta, indent=2), encoding="utf-8")

    print(f"Application folder: {app_dir}")
    print(f"  edits: {meta['edits']['applied']} applied ({meta['edits']['flagged']} flagged), "
          f"{meta['edits']['rejected']} rejected")
    print(f"  gaps:  {sum(not q.supported_by for q in output.requirements)} unmet requirement(s)")
    _print_compile(compiled)
    print(f"  review: {app_dir / 'changes.md'}")
    return 0


def cmd_status(args: argparse.Namespace) -> int:
    meta_path = Path(args.application) / "meta.json"
    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    meta["status"] = args.stage
    meta.setdefault("history", []).append(
        {"stage": args.stage, "date": date.today().isoformat(), "note": args.note})
    meta_path.write_text(json.dumps(meta, indent=2), encoding="utf-8")
    print(f"{meta.get('label')}: {args.stage}")
    return 0


def main(argv: list[str] | None = None) -> int:
    store.load_env()
    p = argparse.ArgumentParser(prog="copilot", description="Personal resume copilot")
    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("check", help="lint facts and baselines").set_defaults(fn=cmd_check)

    r = sub.add_parser("render", help="render a baseline or resume.yaml to .tex/.pdf")
    r.add_argument("resume", help="baseline name (e.g. general_swe) or path to a resume YAML")
    r.add_argument("--out", help="output directory")
    r.set_defaults(fn=cmd_render)

    t = sub.add_parser("tailor", help="tailor a baseline to a job posting")
    t.add_argument("job", help="text file containing the job posting")
    t.add_argument("--baseline", default="general_swe")
    t.add_argument("--company")
    t.add_argument("--title")
    t.add_argument("--url")
    t.add_argument("--model", help="writer model (default: $COPILOT_WRITER_MODEL)")
    mode = t.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="write the prompt only; no API call")
    mode.add_argument("--edits", help="apply writer JSON from a file instead of calling the API")
    t.add_argument("--force", action="store_true", help="overwrite an existing application folder")
    t.set_defaults(fn=cmd_tailor)

    s = sub.add_parser("status", help="record application progress")
    s.add_argument("application", help="application folder")
    s.add_argument("stage", help="e.g. submitted, oa, interview, offer, rejected")
    s.add_argument("--note")
    s.set_defaults(fn=cmd_status)

    args = p.parse_args(argv)
    return args.fn(args)
