"""The pipeline, shared by the command line and the desktop app."""
from __future__ import annotations

import json
import re
from dataclasses import dataclass
from datetime import date, datetime
from pathlib import Path

from . import progress, spotlight, store
from .compose import compose
from .models import ComposeOutput
from .prompt import SYSTEM, build_user_prompt
from .render import CompileResult, build_outputs
from .report import build_report
from .reviewer import report_section as reviewer_section
from .retrieve import select_history, verified_skills
from .validate import build_context

STAGES = ["draft", "ready", "submitted", "oa", "interview", "offer", "rejected", "withdrawn"]


def slug(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")[:40] or "job"


# ---------------------------------------------------------------- history

def check() -> dict:
    history = store.load_history()
    layout = store.load_layout()
    ids = history.all_ids()
    problems = []
    dupes = sorted({i for i in ids if ids.count(i) > 1})
    if dupes:
        problems.append(f"duplicate ids: {', '.join(dupes)}")
    kinds = {k for s in layout.sections for k in s.kinds}
    facts = [f for f, _ in history.fact_index().values()]
    return {
        "data": str(store.DATA),
        "name": history.profile.name,
        "entries": len(history.entries),
        "facts": len(facts),
        "unverified": [f.id for f in facts if f.status != "verified"],
        "archived": [f"{e.id} ({e.kind})" for e in history.entries if e.kind not in kinds],
        "problems": problems,
        "sample": history.profile.name == "Jordan Example",
    }


# ---------------------------------------------------------------- postings

# Lines that job boards add around a posting: match scores, networking upsells, other
# people's names. Dropped so they don't distract the writer or get sent to a model.
_NOISE = re.compile(
    r"^(\d{1,3}%|strong match|good match|fair match|experience level|skill|education match|"
    r"growth opportunities|h1b sponsor.*|insider connection.*|find any email|beyond your network|"
    r"from your previous company|from your school|previously@.*|@.*|.* & \d+ connections?|"
    r"\d+ email credits?.*|discover valuable connections.*|get \dx more responses.*|"
    r"represents the skills you have|find out how your skills align.*|apply now|easy apply|"
    r"save|share|report( this)? job|show (more|less)|see more|[a-z])$", re.IGNORECASE)
_COMPANY = [
    re.compile(r"^([A-Z][\w&.'-]*(?: [A-Z][\w&.'-]*){0,3}) (?:is|are) (?:hiring|looking|seeking)\b", re.M),
    re.compile(r"\bAbout ([A-Z][\w&.'-]*(?: [A-Z][\w&.'-]*){0,3})\s*$", re.M),
    re.compile(r"\b(?:[Aa]t|[Jj]oin) ([A-Z][\w&.'-]*(?: [A-Z][\w&.'-]*){0,2})(?: is| as|,|\.)"),
]


def clean_posting(text: str) -> str:
    lines, blank = [], False
    for raw in text.replace("\r\n", "\n").split("\n"):
        line = raw.strip()
        if not line:
            if lines and not blank:
                lines.append("")
            blank = True
            continue
        if _NOISE.match(line):
            continue
        lines.append(line)
        blank = False
    return "\n".join(lines).strip() + "\n"


def guess_company_title(text: str) -> tuple[str | None, str | None]:
    """Best guess at company and role from a pasted posting (used for the folder name)."""
    first = next((ln.strip() for ln in text.splitlines() if ln.strip()), "")
    title = re.split(r",\s*(?=[A-Z][a-z]+,\s*[A-Z]{2}\b)|\s+[-|@]\s+|\s+at\s+", first)[0].strip(" ,")
    if len(title) > 50 and "," in title:            # "Role, Team" -> "Role"
        title = title.split(",")[0].strip()
    if len(title) > 70:
        title = title[:70].rsplit(" ", 1)[0]
    title = title or None
    company = None
    for pat in _COMPANY:
        m = pat.search(text)
        if m and m.group(1).lower() not in {"we", "you", "the team", "this role", "our"}:
            company = m.group(1).strip()
            break
    if company is None:                              # "Role - Company" / "Role at Company"
        m = re.search(r"(?:\s[-|@]\s|\sat\s)([A-Z][\w&.' -]{1,40})$", first)
        company = m.group(1).strip() if m else None
    return company, title


# ---------------------------------------------------------------- tailoring

@dataclass
class Draft:
    app_dir: Path
    system: str
    user: str


def new_application(job_text: str, company: str | None = None, title: str | None = None,
                    url: str | None = None, label: str | None = None, force: bool = False) -> Draft:
    """Select history, write the prompt and metadata. No model call yet."""
    if not job_text.strip():
        raise ValueError("Paste a job posting first.")
    raw_text, job_text = job_text, clean_posting(job_text)
    if not (company or title):
        company, title = guess_company_title(job_text)
    if not url:
        m = re.search(r"https?://\S+", raw_text)
        url = m.group(0).rstrip(").,") if m else None
    history = store.load_history()
    prefs = store.load_preferences()
    layout = store.load_layout(prefs)

    label = " ".join(x for x in (company, title) if x) or label or "job"
    base = store.APPLICATIONS / f"{date.today():%Y-%m-%d}-{slug(label)}"
    app_dir, n = base, 2
    while app_dir.exists() and not force:          # same job twice: keep both
        app_dir, n = base.with_name(f"{base.name}-{n}"), n + 1
    app_dir.mkdir(parents=True, exist_ok=True)
    (app_dir / "job.txt").write_text(job_text, encoding="utf-8")
    if raw_text.strip() != job_text.strip():
        (app_dir / "job_raw.txt").write_text(raw_text, encoding="utf-8")

    selected = select_history(history, layout, job_text)
    practices = spotlight.load_practices()
    user = build_user_prompt([e for e, _ in selected], verified_skills(history), layout, prefs,
                             job_text, practices)
    (app_dir / "prompt.md").write_text(f"# System\n\n{SYSTEM}\n\n# User\n\n{user}", encoding="utf-8")
    (app_dir / "writer_schema.json").write_text(
        json.dumps(ComposeOutput.model_json_schema(), indent=2), encoding="utf-8")
    meta = {
        "label": label, "company": company, "title": title, "url": url,
        "created": datetime.now().isoformat(timespec="seconds"),
        "history_sha": store.file_sha(store.DATA / "history.yaml"),
        "entries_sent": [{"id": e.id, "score": s} for e, s in selected],
        "practices": len(practices),
        "status": "draft",
        "writer": {"mode": "pending"},
    }
    write_meta(app_dir, meta)
    return Draft(app_dir, SYSTEM, user)


def paste_prompt(draft: Draft) -> str:
    """One block to paste into any chat model (ChatGPT, Claude, Gemini...)."""
    schema = json.dumps(ComposeOutput.model_json_schema())
    return (f"{draft.system}\n\n{draft.user}\n\n## Output format\nReply with ONLY a JSON object (no prose, "
            f"no code fence) that matches this JSON schema:\n{schema}\n")


def parse_reply(text: str) -> ComposeOutput:
    """Accept a pasted reply even if it is wrapped in a code fence or has prose around it."""
    text = text.strip()
    start, end = text.find("{"), text.rfind("}")
    if start == -1 or end <= start:
        raise ValueError("No JSON object found in the reply.")
    return ComposeOutput.model_validate_json(text[start:end + 1])


def run_writer(draft: Draft, model: str | None = None, review: bool | None = None) -> tuple[ComposeOutput, dict]:
    """Write, then (if the Gemini reviewer is on) review and revise once. The review is saved
    next to the application and folded into changes.md by finish()."""
    from . import reviewer
    from .writer import call
    progress.stage("write")
    output, writer = call(draft.system, draft.user, model)
    if review if review is not None else reviewer.reviewer_on():
        (draft.app_dir / "first_draft.json").write_text(output.model_dump_json(indent=2), encoding="utf-8")
        progress.stage("review")

        def rewrite(s, u):
            progress.stage("revise")
            return call(s, u, model)[0]
        output, record = reviewer.review_and_revise(draft.system, draft.user, output, rewrite)
        if not record.get("revised"):
            progress.skip("revise")
        (draft.app_dir / "review.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
        writer["review"] = {k: v for k, v in record.items() if k != "review"}
    return output, writer


def finish(app_dir: Path, output: ComposeOutput, writer: dict) -> dict:
    """Validate the writer's output, build the resume, PDF and review report."""
    meta = read_meta(app_dir)
    job_text = (app_dir / "job.txt").read_text(encoding="utf-8")
    history = store.load_history()
    layout = store.load_layout()
    (app_dir / "writer_output.json").write_text(output.model_dump_json(indent=2), encoding="utf-8")

    progress.stage("check")
    gaps = [q.text for q in output.requirements if not q.supported_by]
    ctx = build_context(history, job_text, layout.max_bullet_chars, gaps,
                        spotlight.reference_shingles())
    comp = compose(history, layout, output, ctx, resume_id=app_dir.name)
    store.save_resume(comp.resume, app_dir / "resume.yaml")
    progress.stage("pdf")
    compiled = build_outputs(comp.resume, app_dir, layout.max_pages)
    review_file = app_dir / "review.json"
    review = json.loads(review_file.read_text(encoding="utf-8")) if review_file.exists() else None
    report = build_report(meta["label"], output, comp, ctx.facts, compiled)
    if review:
        head, sep, tail = report.partition("## Requirements")
        report = head + "\n".join(reviewer_section(review)) + "\n" + sep + tail
    (app_dir / "changes.md").write_text(report, encoding="utf-8")

    bullets = [b for e in comp.entries for b in e.bullets]
    meta["writer"] = writer
    meta["result"] = {
        "entries": [e.entry_id for e in comp.entries if e.status == "kept"],
        "bullets_kept": sum(b.status == "kept" for b in bullets),
        "bullets_dropped": sum(b.status == "dropped" for b in bullets),
        "flagged": sum(b.status == "kept" and bool(b.issues) for b in bullets),
        "left_out": [e.id for e in comp.left_out],
        "gaps": gaps,
        "pdf": compiled.pdf_path.name if compiled.pdf_path else None,
        "pages": compiled.pages,
        "engine": compiled.engine,
        "problems": compiled.problems,
    }
    if meta.get("status") == "draft":
        meta["status"] = "ready"
    write_meta(app_dir, meta)
    return meta["result"]


def rerender(app_dir: Path) -> CompileResult:
    """Rebuild .tex/.html/.pdf after hand-editing resume.yaml."""
    resume = store.load_resume(app_dir / "resume.yaml")
    return build_outputs(resume, app_dir, store.load_layout().max_pages)


# ---------------------------------------------------------------- applications

def read_meta(app_dir: Path) -> dict:
    return json.loads((app_dir / "meta.json").read_text(encoding="utf-8"))


def write_meta(app_dir: Path, meta: dict) -> None:
    (app_dir / "meta.json").write_text(json.dumps(meta, indent=2), encoding="utf-8")


def app_path(name: str) -> Path:
    """Resolve an application folder name, refusing anything outside applications/."""
    path = (store.APPLICATIONS / name).resolve()
    if path.parent != store.APPLICATIONS.resolve() or not (path / "meta.json").exists():
        raise FileNotFoundError(name)
    return path


def list_applications() -> list[dict]:
    apps = []
    if store.APPLICATIONS.is_dir():
        for d in sorted(store.APPLICATIONS.iterdir(), reverse=True):
            if (d / "meta.json").exists():
                m = read_meta(d)
                apps.append({"name": d.name, "label": m.get("label"), "status": m.get("status"),
                             "created": m.get("created"), "url": m.get("url"),
                             "has_pdf": (d / "resume.pdf").exists(),
                             "done": "result" in m})
    return apps


def set_status(app_dir: Path, stage: str, note: str | None = None) -> dict:
    meta = read_meta(app_dir)
    meta["status"] = stage
    meta.setdefault("history", []).append(
        {"stage": stage, "date": date.today().isoformat(), "note": note})
    write_meta(app_dir, meta)
    return meta


# ---------------------------------------------------------------- spotlight

def learn_practices(model: str | None = None) -> dict:
    from .writer import call
    texts = spotlight.load_references()
    if not texts:
        raise ValueError("Add at least one reference resume first.")
    out, _ = call(spotlight.LEARN_SYSTEM, spotlight.learn_prompt(texts), model,
                  schema=spotlight.PracticesOut)
    return save_learned(out, texts)


def learn_paste_prompt() -> str:
    texts = spotlight.load_references()
    if not texts:
        raise ValueError("Add at least one reference resume first.")
    schema = json.dumps(spotlight.PracticesOut.model_json_schema())
    return (f"{spotlight.LEARN_SYSTEM}\n\n{spotlight.learn_prompt(texts)}\n## Output format\nReply with ONLY "
            f"a JSON object (no prose, no code fence) matching this JSON schema:\n{schema}\n")


def save_learned(out: spotlight.PracticesOut, texts: dict[str, str] | None = None) -> dict:
    texts = spotlight.load_references() if texts is None else texts
    kept, rejected = spotlight.check_practices(out, texts)
    spotlight.save_practices(kept, learned_from=sorted(texts))
    return {"practices": kept, "rejected": rejected, "notes": out.notes}


def parse_practices_reply(text: str) -> spotlight.PracticesOut:
    start, end = text.find("{"), text.rfind("}")
    if start == -1 or end <= start:
        raise ValueError("No JSON object found in the reply.")
    return spotlight.PracticesOut.model_validate_json(text[start:end + 1])
