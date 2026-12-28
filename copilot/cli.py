"""Command line: `python -m copilot <command>`.

  check                         lint history.yaml and preferences.yaml
  tailor <job.txt> [...]        build a resume for a job from your history
  render <resume.yaml>          re-render a (hand-edited) resume to .tex/.pdf
  status <application> <stage>  record application progress
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from datetime import date, datetime
from pathlib import Path

from . import store
from .compose import compose
from .models import ComposeOutput, Resume
from .prompt import SYSTEM, build_user_prompt
from .render import compile_pdf, render_tex
from .report import build_report
from .retrieve import select_history, verified_skills
from .validate import build_context


def _slug(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")[:40] or "job"


def _render_and_compile(resume: Resume, out_dir: Path, max_pages: int | None):
    out_dir.mkdir(parents=True, exist_ok=True)
    tex_path = out_dir / "resume.tex"
    tex_path.write_text(render_tex(resume), encoding="utf-8")
    expect = [b.text.replace("**", "") for _, _, b in resume.iter_bullets()]
    return compile_pdf(tex_path, max_pages=max_pages, expect_text=expect)


def _print_compile(result) -> None:
    print(f"  tex: {result.tex_path}")
    if result.pdf_path:
        print(f"  pdf: {result.pdf_path} ({result.pages} page(s), via {result.engine})")
    for p in result.problems:
        print(f"  ! {p}")


# ---------------------------------------------------------------- commands

def cmd_check(_: argparse.Namespace) -> int:
    print(f"data folder: {store.DATA}")
    history = store.load_history()
    layout = store.load_layout()
    problems: list[str] = []
    ids = history.all_ids()
    dupes = sorted({i for i in ids if ids.count(i) > 1})
    if dupes:
        problems.append(f"duplicate ids: {dupes}")
    # Entries whose kind no layout section accepts (e.g. kind: archive) stay in your
    # history but are never placed on a resume. Listed so a typo in `kind` is noticed.
    kinds = {k for s in layout.sections for k in s.kinds}
    archived = [f"{e.id} ({e.kind})" for e in history.entries if e.kind not in kinds]
    if archived:
        print(f"never placed on a resume (kind not in layout): {', '.join(archived)}")
    facts = [f for f, _ in history.fact_index().values()]
    unverified = [f.id for f in facts if f.status != "verified"]
    print(f"entries: {len(history.entries)}, facts: {len(facts)} "
          f"({len(unverified)} unverified{': ' + ', '.join(unverified) if unverified else ''})")
    for p in problems:
        print(f"  ! {p}")
    print("OK" if not problems else f"{len(problems)} problem(s)")
    return 1 if problems else 0


def cmd_render(args: argparse.Namespace) -> int:
    path = Path(args.resume)
    resume = store.load_resume(path)
    max_pages = store.load_layout().max_pages
    _print_compile(_render_and_compile(resume, Path(args.out) if args.out else path.parent, max_pages))
    return 0


def cmd_tailor(args: argparse.Namespace) -> int:
    job_text = Path(args.job).read_text(encoding="utf-8")
    history = store.load_history()
    prefs = store.load_preferences()
    layout = store.load_layout(prefs)

    label = " ".join(x for x in (args.company, args.title) if x) or Path(args.job).stem
    app_dir = store.APPLICATIONS / f"{date.today():%Y-%m-%d}-{_slug(label)}"
    if app_dir.exists() and not args.force:
        print(f"{app_dir} already exists; pass --force to overwrite it.", file=sys.stderr)
        return 1
    app_dir.mkdir(parents=True, exist_ok=True)
    (app_dir / "job.txt").write_text(job_text, encoding="utf-8")

    selected = select_history(history, layout, job_text)
    skills = verified_skills(history)
    user_prompt = build_user_prompt([e for e, _ in selected], skills, layout, prefs, job_text)
    (app_dir / "prompt.md").write_text(f"# System\n\n{SYSTEM}\n\n# User\n\n{user_prompt}", encoding="utf-8")

    history_path = store.DATA / "history.yaml"
    meta = {
        "label": label, "company": args.company, "title": args.title, "url": args.url,
        "created": datetime.now().isoformat(timespec="seconds"),
        "history_sha": store.file_sha(history_path),
        "entries_sent": [{"id": e.id, "score": s} for e, s in selected],
        "status": "draft",
    }

    if args.dry_run:
        (app_dir / "writer_schema.json").write_text(
            json.dumps(ComposeOutput.model_json_schema(), indent=2), encoding="utf-8")
        meta["writer"] = {"mode": "dry-run"}
        (app_dir / "meta.json").write_text(json.dumps(meta, indent=2), encoding="utf-8")
        print(f"Dry run: wrote {app_dir / 'prompt.md'} and writer_schema.json.")
        print("Paste the prompt into any chat model, ask for JSON matching the schema, save it, then run")
        print("the same command with --reply <file.json> --force instead of --dry-run.")
        return 0

    if args.reply:
        output = ComposeOutput.model_validate_json(Path(args.reply).read_text(encoding="utf-8"))
        meta["writer"] = {"mode": "file", "source": str(args.reply)}
    else:
        from .writer import call_openai, default_model
        model = args.model or default_model()
        print(f"Calling writer ({model})...")
        output, usage = call_openai(SYSTEM, user_prompt, model)
        meta["writer"] = {"mode": "openai", "model": model, "usage": usage}
    (app_dir / "writer_output.json").write_text(output.model_dump_json(indent=2), encoding="utf-8")

    gaps = [q.text for q in output.requirements if not q.supported_by]
    ctx = build_context(history, job_text, layout.max_bullet_chars, gaps)
    comp = compose(history, layout, output, ctx, resume_id=app_dir.name)
    store.save_resume(comp.resume, app_dir / "resume.yaml")

    compiled = _render_and_compile(comp.resume, app_dir, layout.max_pages)
    (app_dir / "changes.md").write_text(
        build_report(label, output, comp, ctx.facts, compiled), encoding="utf-8")

    bullets = [b for e in comp.entries for b in e.bullets]
    meta["result"] = {
        "entries": [e.entry_id for e in comp.entries if e.status == "kept"],
        "bullets_kept": sum(b.status == "kept" for b in bullets),
        "bullets_dropped": sum(b.status == "dropped" for b in bullets),
        "flagged": sum(b.status == "kept" and bool(b.issues) for b in bullets),
        "left_out": [e.id for e in comp.left_out],
    }
    (app_dir / "meta.json").write_text(json.dumps(meta, indent=2), encoding="utf-8")

    r = meta["result"]
    print(f"Application folder: {app_dir}")
    print(f"  chose: {', '.join(r['entries'])}")
    print(f"  bullets: {r['bullets_kept']} kept ({r['flagged']} flagged), {r['bullets_dropped']} dropped")
    print(f"  gaps: {len(gaps)} unmet requirement(s)")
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

    sub.add_parser("check", help="lint history and layout").set_defaults(fn=cmd_check)

    t = sub.add_parser("tailor", help="build a resume for a job posting from your history")
    t.add_argument("job", help="text file containing the job posting")
    t.add_argument("--company")
    t.add_argument("--title")
    t.add_argument("--url")
    t.add_argument("--model", help="writer model (default: $COPILOT_WRITER_MODEL)")
    mode = t.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="write the prompt only; no API call")
    mode.add_argument("--reply", help="use a saved writer reply (JSON) instead of calling the API")
    t.add_argument("--force", action="store_true", help="overwrite an existing application folder")
    t.set_defaults(fn=cmd_tailor)

    r = sub.add_parser("render", help="re-render a resume.yaml to .tex/.pdf")
    r.add_argument("resume", help="path to a resume.yaml")
    r.add_argument("--out", help="output directory (default: next to the YAML)")
    r.set_defaults(fn=cmd_render)

    s = sub.add_parser("status", help="record application progress")
    s.add_argument("application", help="application folder")
    s.add_argument("stage", help="e.g. submitted, oa, interview, offer, rejected")
    s.add_argument("--note")
    s.set_defaults(fn=cmd_status)

    args = p.parse_args(argv)
    return args.fn(args)
