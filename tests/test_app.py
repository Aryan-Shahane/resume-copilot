"""Spotlight, the shared service pipeline, and the desktop app's HTTP layer."""
import json
import shutil
import threading
import urllib.error
import urllib.request
from pathlib import Path

import pytest

from copilot import service, spotlight, store
from copilot.models import ComposeOutput
from copilot.render import render_html
from copilot.validate import build_context, check_text

ROOT = Path(__file__).resolve().parent.parent
REFERENCE = """Taylor Sample
EXPERIENCE
Acme Corp, Software Engineer Intern
• Cut checkout latency 40% by caching product lookups in Redis across twelve services
• Built an internal dashboard that the support team used daily to triage customer tickets
• Designed a retry queue that eliminated duplicate payment events during peak traffic
PROJECTS
• Shipped a budgeting app with 2,000 monthly users using React Native and Firebase
SKILLS
Python, Go, Redis
"""


@pytest.fixture
def data(tmp_path, monkeypatch):
    """A throwaway copy of the sample data folder, so tests can write freely."""
    d = tmp_path / "data"
    shutil.copytree(ROOT / "data", d)
    for name, value in {"DATA": d, "APPLICATIONS": d / "applications", "REFERENCES": d / "references",
                        "PRACTICES": d / "practices.yaml", "ENV_FILE": d / ".env"}.items():
        monkeypatch.setattr(store, name, value)
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)
    return d


# ---------------------------------------------------------------- spotlight

def test_reference_measurements(data):
    spotlight.add_reference("taylor.pdf", REFERENCE)
    st = spotlight.style_stats(spotlight.load_references())
    assert st["bullets"] == 4 and st["pct_with_number"] == 50
    assert "built" in st["top_opening_verbs"]
    assert st["common_section_order"] == ["experience", "projects", "skills"]


def test_copied_bullet_is_dropped_but_own_words_pass(data):
    spotlight.add_reference("taylor", REFERENCE)
    history = store.load_history()
    ctx = build_context(history, "", ref_shingles=spotlight.reference_shingles())
    fact = next(f for f, e in history.fact_index().values() if e and e.id == "northwind")
    copied = check_text("Built an internal dashboard that the support team used daily", [fact.id], ctx)
    assert any("Copies a reference" in i.message for i in copied)
    assert not any("Copies a reference" in i.message for i in check_text(fact.claim, [fact.id], ctx))


def test_your_own_resume_as_a_reference_doesnt_block_your_facts(data):
    history = store.load_history()
    fact, _ = next(v for v in history.fact_index().values() if v[1] and v[1].id == "northwind")
    spotlight.add_reference("my old resume", f"• {fact.claim}\n" * 3 + REFERENCE)
    ctx = build_context(history, "", ref_shingles=spotlight.reference_shingles())
    assert not any("Copies" in i.message for i in check_text(fact.claim, [fact.id], ctx))


def test_practices_that_quote_a_reference_are_rejected(data):
    out = spotlight.PracticesOut(practices=["Lead with the measured result, then the method.",
                                            "Say you cut checkout latency 40% by caching"], notes="")
    kept, rejected = spotlight.check_practices(out, {"t": REFERENCE})
    assert kept == ["Lead with the measured result, then the method."] and len(rejected) == 1


def test_practices_reach_the_writer_prompt(data):
    spotlight.save_practices(["Open with the outcome."])
    draft = service.new_application("Data Engineer Intern. Python, SQL, Airflow.", "Acme", "Intern")
    assert "Open with the outcome." in draft.user
    assert REFERENCE.splitlines()[3] not in draft.user  # reference text itself is never sent


# ---------------------------------------------------------------- service

def test_paste_flow_end_to_end(data):
    job = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")
    draft = service.new_application(job, "Lakeview", "Data Intern")
    assert '"requirements"' in service.paste_prompt(draft)
    reply = (ROOT / "examples" / "sample_reply.json").read_text(encoding="utf-8")
    result = service.finish(draft.app_dir, service.parse_reply(f"Here you go:\n```json\n{reply}\n```"),
                            {"mode": "paste"})
    assert result["bullets_dropped"] == 4
    assert (draft.app_dir / "resume.html").exists() and (draft.app_dir / "changes.md").exists()
    assert service.list_applications()[0]["status"] == "ready"
    service.set_status(draft.app_dir, "submitted")
    assert service.read_meta(draft.app_dir)["status"] == "submitted"


def test_app_path_refuses_escapes(data):
    with pytest.raises(FileNotFoundError):
        service.app_path("../history.yaml")


def test_html_resume_escapes_content(data):
    out = ComposeOutput.model_validate_json((ROOT / "examples" / "sample_reply.json").read_text(encoding="utf-8"))
    resume = service.compose(store.load_history(), store.load_layout(), out,
                             build_context(store.load_history(), ""), "t").resume
    resume.sections[1].entries[0].bullets[0].text = "Built <script>x</script> **fast** things"
    html = render_html(resume)
    assert "<script>x" not in html and "&lt;script&gt;" in html and "<b>fast</b>" in html


# ---------------------------------------------------------------- HTTP layer

@pytest.fixture
def server(data):
    from copilot.app import Server
    s = Server()
    threading.Thread(target=s.serve_forever, daemon=True).start()
    yield s
    s.shutdown()


def _call(s, path, body=None, token=True, host=None):
    req = urllib.request.Request(f"http://127.0.0.1:{s.server_port}{path}",
                                 data=None if body is None else json.dumps(body).encode(),
                                 method="GET" if body is None else "POST")
    if token:
        req.add_header("X-Token", s.token)
    if host:
        req.add_header("Host", host)
    try:
        with urllib.request.urlopen(req) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def test_api_requires_token_and_local_host(server):
    assert _call(server, "/api/state", token=False)[0] == 403
    assert _call(server, "/api/state", host="evil.example")[0] == 403
    assert _call(server, "/")[0] == 403                       # page needs ?t=
    status, body = _call(server, f"/?t={server.token}")
    assert status == 200 and server.token.encode() in body
    status, body = _call(server, "/api/state")
    assert status == 200 and json.loads(body)["check"]["sample"] is True


def test_api_builds_a_resume_and_serves_its_files(server):
    job = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")
    status, body = _call(server, "/api/tailor", {"job": job, "company": "Lakeview", "mode": "paste"})
    app = json.loads(body)
    assert status == 200 and app["paste_prompt"]
    reply = (ROOT / "examples" / "sample_reply.json").read_text(encoding="utf-8")
    status, body = _call(server, "/api/reply", {"app": app["name"], "reply": reply})
    assert status == 200 and json.loads(body)["meta"]["result"]["bullets_kept"] == 7
    assert _call(server, f"/file/{app['name']}/resume.html?t={server.token}")[0] == 200
    assert _call(server, f"/file/{app['name']}/meta.json?t={server.token}")[0] == 404
    assert _call(server, f"/file/{app['name']}/resume.html?t=wrong")[0] == 403


def test_api_refuses_invalid_history(server, data):
    before = (data / "history.yaml").read_text(encoding="utf-8")
    status, body = _call(server, "/api/raw", {"name": "history", "text": "entries: [{id: x}]"})
    assert status == 400 and (data / "history.yaml").read_text(encoding="utf-8") == before


# ---------------------------------------------------------------- one-box paste

BOARD_PASTE = """Software Engineer: Intern Opportunities for University Students, CoreAI, Redmond, WA
Redmond, WA
Internship
91%
STRONG MATCH
Skill
Acme is hiring a Software Engineering Intern for AI projects.
Insider Connection @Acme
2 email credits available today
Beyond your network
E
N
Pat Placeholder & 4 connections
From your previous company
Previously@Example University and...
Find Any Email
Responsibilities
Build and test AI-enabled software in Python
https://jobs.example.com/acme/123
"""


def test_job_board_extras_and_other_peoples_names_are_removed():
    clean = service.clean_posting(BOARD_PASTE)
    for gone in ("Pat Placeholder", "STRONG MATCH", "91%", "email credits", "Previously@", "\nE\n"):
        assert gone not in clean
    assert "Build and test AI-enabled software in Python" in clean
    assert service.guess_company_title(clean) == ("Acme", "Software Engineer: Intern Opportunities for University Students")


def test_one_box_names_the_application_and_keeps_duplicates(data):
    a = service.new_application(BOARD_PASTE)
    b = service.new_application(BOARD_PASTE)
    assert "acme-software-engineer" in a.app_dir.name
    assert b.app_dir.name == a.app_dir.name + "-2"
    meta = service.read_meta(a.app_dir)
    assert meta["company"] == "Acme" and meta["url"] == "https://jobs.example.com/acme/123"
    assert "Pat Placeholder" not in a.user and (a.app_dir / "job_raw.txt").exists()


# ---------------------------------------------------------------- ChatGPT account writer

FAKE_CODEX = r'''
import json, sys
args = sys.argv[1:]
assert args[0] == "exec" and "--output-schema" in args and "--sandbox" in args
schema = json.load(open(args[args.index("--output-schema") + 1], encoding="utf-8"))
assert schema["additionalProperties"] is False          # strict schema was passed
prompt = sys.stdin.read()
assert "<job_posting>" in prompt                         # the full prompt arrived on stdin
open(args[args.index("-o") + 1], "w", encoding="utf-8").write(open(sys.argv[0].replace("fake_codex.py", "reply.json"), encoding="utf-8").read())
'''


def test_chatgpt_writer_runs_codex_and_checks_the_reply(data, tmp_path, monkeypatch):
    import sys as _sys
    (tmp_path / "fake_codex.py").write_text(FAKE_CODEX, encoding="utf-8")
    shutil.copy(ROOT / "examples" / "sample_reply.json", tmp_path / "reply.json")
    launcher = tmp_path / "codex.cmd"
    launcher.write_text(f'@"{_sys.executable}" "{tmp_path / "fake_codex.py"}" %*\n', encoding="utf-8")
    monkeypatch.setenv("COPILOT_CODEX", str(launcher))
    monkeypatch.setenv("COPILOT_WRITER", "chatgpt")

    job = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")
    draft = service.new_application(job, "Lakeview", "Data Intern")
    output, writer = service.run_writer(draft)
    assert writer["mode"] == "chatgpt"
    result = service.finish(draft.app_dir, output, writer)
    assert result["bullets_dropped"] == 4                 # same checks as any other writer


# ---------------------------------------------------------------- Gemini reviewer

def _fake_writer_and_gemini(monkeypatch, review: dict | Exception):
    from copilot import models, reviewer, writer
    first = models.ComposeOutput.model_validate_json((ROOT / "examples" / "sample_reply.json").read_text(encoding="utf-8"))
    calls = []

    def fake_call(system, user, model=None, schema=None):
        calls.append(user)
        return first, {"mode": "openai", "model": "fake"}
    def fake_gemini(system, user, schema=None, model=None):
        assert "<draft>" in user and "<writer_brief>" in user
        if isinstance(review, Exception):
            raise review
        return reviewer.ReviewOut.model_validate(review)
    monkeypatch.setattr(writer, "call", fake_call)
    monkeypatch.setattr(reviewer, "call_gemini", fake_gemini)
    return calls


REVIEW = {"requirements": ["SQL"], "missed_requirements": ["Team communication"], "unshown_strengths": [],
          "issues": [{"where": "a bullet", "problem": "vague", "suggestion": "lead with the result"}],
          "verdict": "Solid but generic."}


def test_gemini_review_revises_once_and_reports(data, monkeypatch):
    calls = _fake_writer_and_gemini(monkeypatch, REVIEW)
    job = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")
    draft = service.new_application(job, "Lakeview", "Data Intern")
    output, writer = service.run_writer(draft, review=True)
    assert len(calls) == 2 and "independent reviewer's critique" in calls[1]   # one revision
    assert writer["review"]["revised"] is True
    service.finish(draft.app_dir, output, writer)
    report = (draft.app_dir / "changes.md").read_text(encoding="utf-8")
    assert "## Gemini review" in report and "Solid but generic." in report
    assert report.index("## Gemini review") < report.index("## Requirements")


def test_gemini_failure_never_blocks_the_resume(data, monkeypatch):
    from copilot.reviewer import ReviewError
    calls = _fake_writer_and_gemini(monkeypatch, ReviewError("quota exceeded"))
    job = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")
    draft = service.new_application(job, "Lakeview", "Data Intern")
    output, writer = service.run_writer(draft, review=True)
    assert len(calls) == 1 and "quota exceeded" in writer["review"]["error"]
    result = service.finish(draft.app_dir, output, writer)
    assert result["bullets_kept"] > 0
    assert "review didn't run" in (draft.app_dir / "changes.md").read_text(encoding="utf-8")


def test_gemini_key_is_tested_before_saving(data, monkeypatch):
    from copilot import app, reviewer
    monkeypatch.setattr(reviewer, "test_key", lambda k: "API key not valid")
    with pytest.raises(app.ApiError):
        app.handle("POST", "settings", {"gemini_key": "not-a-real-key"})
    assert not reviewer.has_gemini_key()


def _built_app(data):
    job = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")
    draft = service.new_application(job, "Lakeview", "Data Intern")
    reply = (ROOT / "examples" / "sample_reply.json").read_text(encoding="utf-8")
    service.finish(draft.app_dir, service.parse_reply(reply), {"mode": "paste"})
    return draft.app_dir


def test_delete_application_removes_it_from_the_list(data, monkeypatch):
    app_dir = _built_app(data)
    monkeypatch.setattr(service, "_to_recycle_bin", lambda p: False)   # keep tests off the real Recycle Bin
    where = service.delete_application(app_dir.name)
    assert not app_dir.exists() and Path(where).exists() and ".trash" in where
    assert service.list_applications() == []
    with pytest.raises(Exception):
        service.delete_application("../outside")


def test_chat_revises_the_resume_through_the_same_checks(data, monkeypatch):
    from copilot import writer
    app_dir = _built_app(data)
    draft = ComposeOutput.model_validate_json((app_dir / "writer_output.json").read_text(encoding="utf-8"))
    draft.sections[0].entries = draft.sections[0].entries[:1]   # the "revision": keep only the first entry
    prompts = []

    def fake_call(system, user, model=None, schema=None):
        prompts.append(user)
        return schema(reply="Kept only your strongest entry.", changed=True, output=draft), {"mode": "chatgpt"}
    monkeypatch.setattr(writer, "call", fake_call)
    monkeypatch.setenv("COPILOT_WRITER", "chatgpt")
    out = service.chat(app_dir, "cut it down to my best entry")
    assert out["changed"] and out["result"]["bullets_kept"] > 0
    assert "cut it down to my best entry" in prompts[0] and "## The current draft" in prompts[0]
    assert (app_dir / "writer_output.prev.json").exists()
    assert [t["role"] for t in service.load_chat(app_dir)] == ["user", "assistant"]
    service.chat(app_dir, "and now?")
    assert "Conversation so far" in prompts[1] and "cut it down" in prompts[1]


def test_chat_needs_a_writer(data, monkeypatch):
    app_dir = _built_app(data)
    monkeypatch.setenv("COPILOT_WRITER", "paste")
    with pytest.raises(ValueError, match="needs a writer"):
        service.chat(app_dir, "shorter please")


def test_edited_prompts_are_used_and_can_be_reset(data):
    from copilot import prompts
    assert not any(p["custom"] for p in prompts.listing())
    prompts.save("writer", "Write like Hemingway.\n" + prompts.default("writer"))
    job = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")
    draft = service.new_application(job, "Lakeview", "Data Intern")
    assert draft.system.startswith("Write like Hemingway.")
    assert (draft.app_dir / "prompt.md").read_text(encoding="utf-8").startswith("# System\n\nWrite like Hemingway.")
    with pytest.raises(ValueError, match="message"):
        prompts.save("chat", "no placeholder here")
    with pytest.raises(ValueError, match="empty"):
        prompts.save("reviewer", "   ")
    prompts.reset("writer")
    assert prompts.get("writer") == prompts.default("writer")
    prompts.save("chat", prompts.default("chat"))          # saving the default is the same as no edit
    assert not (prompts.folder() / "chat.md").exists()
