"""Command line: `python -m copilot <command>`. With no command, opens the desktop app.

  app                           open the desktop app
  check                         lint history.yaml and preferences.yaml
  tailor <job.txt> [...]        build a resume for a job from your history
  render <application>          rebuild .tex/.html/.pdf after editing resume.yaml
  status <application> <stage>  record application progress
  spotlight add|list|stats|learn  reference resumes and the practices learned from them
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

from . import service, spotlight, store
from .writer import WriterError


def _print_result(app_dir: Path, r: dict) -> None:
    print(f"Application folder: {app_dir}")
    print(f"  chose: {', '.join(r['entries'])}")
    print(f"  bullets: {r['bullets_kept']} kept ({r['flagged']} flagged), {r['bullets_dropped']} dropped")
    print(f"  gaps: {len(r['gaps'])} unmet requirement(s)")
    print(f"  pdf: {r['pdf'] or 'not built'}" + (f" ({r['pages']} page(s), via {r['engine']})" if r["pdf"] else ""))
    for p in r["problems"]:
        print(f"  ! {p}")
    print(f"  review: {app_dir / 'changes.md'}")


def cmd_check(_: argparse.Namespace) -> int:
    c = service.check()
    print(f"data folder: {c['data']}")
    if c["archived"]:
        print(f"never placed on a resume (kind not in layout): {', '.join(c['archived'])}")
    u = c["unverified"]
    print(f"entries: {c['entries']}, facts: {c['facts']} "
          f"({len(u)} unverified{': ' + ', '.join(u) if u else ''})")
    print(f"spotlight: {len(spotlight.reference_paths())} reference(s), "
          f"{len(spotlight.load_practices())} practice(s)")
    for p in c["problems"]:
        print(f"  ! {p}")
    print("OK" if not c["problems"] else f"{len(c['problems'])} problem(s)")
    return 1 if c["problems"] else 0


def cmd_tailor(args: argparse.Namespace) -> int:
    job_text = Path(args.job).read_text(encoding="utf-8")
    try:
        draft = service.new_application(job_text, args.company, args.title, args.url,
                                        label=Path(args.job).stem, force=args.force)
    except FileExistsError as e:
        print(f"{e} Pass --force to overwrite it.", file=sys.stderr)
        return 1
    if args.dry_run:
        meta = service.read_meta(draft.app_dir)
        meta["writer"] = {"mode": "dry-run"}
        service.write_meta(draft.app_dir, meta)
        print(f"Dry run: wrote {draft.app_dir / 'prompt.md'} and writer_schema.json.")
        print("Paste the prompt into any chat model, ask for JSON matching the schema, save it, then run")
        print("the same command with --reply <file.json> --force instead of --dry-run.")
        return 0
    if args.reply:
        output = service.parse_reply(Path(args.reply).read_text(encoding="utf-8"))
        writer = {"mode": "file", "source": str(args.reply)}
    else:
        print("Calling writer...")
        output, writer = service.run_writer(draft, args.model)
    _print_result(draft.app_dir, service.finish(draft.app_dir, output, writer))
    return 0


def cmd_render(args: argparse.Namespace) -> int:
    app_dir = Path(args.application)
    if app_dir.suffix in (".yaml", ".yml"):
        app_dir = app_dir.parent
    r = service.rerender(app_dir)
    print(f"  tex: {r.tex_path}")
    if r.pdf_path:
        print(f"  pdf: {r.pdf_path} ({r.pages} page(s), via {r.engine})")
    for p in r.problems:
        print(f"  ! {p}")
    return 0


def cmd_status(args: argparse.Namespace) -> int:
    meta = service.set_status(Path(args.application), args.stage, args.note)
    print(f"{meta.get('label')}: {args.stage}")
    return 0


def cmd_spotlight(args: argparse.Namespace) -> int:
    if args.action == "add":
        for f in args.files:
            p = spotlight.add_reference_file(Path(f))
            print(f"added {p.name} ({len(spotlight.bullets_of(p.read_text(encoding='utf-8')))} bullets found)")
        return 0
    if args.action == "list":
        for p in spotlight.reference_paths():
            print(f"{p.stem}: {len(spotlight.bullets_of(p.read_text(encoding='utf-8')))} bullets")
        print("practices:" if spotlight.load_practices() else "no practices yet")
        for pr in spotlight.load_practices():
            print(f"  - {pr}")
        return 0
    if args.action == "stats":
        print(json.dumps(spotlight.style_stats(spotlight.load_references()), indent=2))
        return 0
    # learn
    if args.dry_run:
        out = store.DATA / "spotlight_prompt.md"
        out.write_text(service.learn_paste_prompt(), encoding="utf-8")
        print(f"Wrote {out}. Paste it into a chat model, save the JSON reply, then: spotlight learn --reply <file>")
        return 0
    if args.reply:
        r = service.save_learned(service.parse_practices_reply(Path(args.reply).read_text(encoding="utf-8")))
    else:
        r = service.learn_practices(args.model)
    print(f"saved {len(r['practices'])} practice(s) to {store.PRACTICES}")
    for p in r["rejected"]:
        print(f"  rejected: {p}")
    return 0


def cmd_app(_: argparse.Namespace) -> int:
    from .app import run
    return run()


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    store.load_env()
    if not argv:
        return cmd_app(argparse.Namespace())
    p = argparse.ArgumentParser(prog="copilot", description="Personal resume copilot")
    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("app", help="open the desktop app").set_defaults(fn=cmd_app)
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

    r = sub.add_parser("render", help="rebuild .tex/.html/.pdf after editing resume.yaml")
    r.add_argument("application", help="application folder (or its resume.yaml)")
    r.set_defaults(fn=cmd_render)

    s = sub.add_parser("status", help="record application progress")
    s.add_argument("application", help="application folder")
    s.add_argument("stage", help="e.g. submitted, oa, interview, offer, rejected")
    s.add_argument("--note")
    s.set_defaults(fn=cmd_status)

    sp = sub.add_parser("spotlight", help="reference resumes and learned practices")
    sp.add_argument("action", choices=["add", "list", "stats", "learn"])
    sp.add_argument("files", nargs="*", help="for add: PDF/DOCX/TXT/MD/TEX resumes")
    sp.add_argument("--model")
    lm = sp.add_mutually_exclusive_group()
    lm.add_argument("--dry-run", action="store_true", help="for learn: write the prompt only")
    lm.add_argument("--reply", help="for learn: use a saved JSON reply")
    sp.set_defaults(fn=cmd_spotlight)

    args = p.parse_args(argv)
    try:
        return args.fn(args)
    except (WriterError, ValueError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
