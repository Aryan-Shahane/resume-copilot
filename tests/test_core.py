from pathlib import Path

import pytest

from copilot import store
from copilot.compose import compose
from copilot.models import BulletOut, ComposeOutput, EntryOut, SectionOut, SkillGroupOut
from copilot.render import latex_escape, render_tex
from copilot.retrieve import select_history
from copilot.validate import build_context, job_terms

ROOT = Path(__file__).resolve().parent.parent
JOB = (ROOT / "examples" / "sample_job.txt").read_text(encoding="utf-8")


@pytest.fixture()
def env():
    history = store.load_history()
    layout = store.load_layout()
    ctx = build_context(history, JOB, layout.max_bullet_chars, gaps=["Snowflake or BigQuery"])
    return history, layout, ctx


def one_bullet(entry_id, text, evidence, section="experience"):
    return ComposeOutput(requirements=[], skills=[], notes="", sections=[
        SectionOut(section_id=section, entries=[
            EntryOut(entry_id=entry_id, reason="r", bullets=[BulletOut(text=text, evidence=evidence)])])])


def test_latex_escape_blocks_injection_and_keeps_bold():
    assert latex_escape(r"50% & $5 \input{x}") == r"50\% \& \$5 \textbackslash{}input\{x\}"
    assert latex_escape("cut **3x** cost") == r"cut \textbf{3x} cost"


def test_grounded_bullet_is_kept(env):
    history, layout, ctx = env
    comp = compose(history, layout, one_bullet(
        "northwind", "Added schema validation, cutting malformed-event incidents by 80%",
        ["northwind-quality"]), ctx, "t")
    res = next(e for e in comp.entries if e.entry_id == "northwind")
    assert res.status == "kept" and res.bullets[0].status == "kept" and not res.bullets[0].issues


@pytest.mark.parametrize("entry,text,evidence,expect", [
    ("citybikes", "Processed 40M rows in under 10 minutes", ["citybikes-etl"], "Number"),
    ("northwind", "Deployed it on Kubernetes", ["skill-kubernetes"], "unverified"),
    ("northwind", "Built pipelines", [], "No evidence"),
    ("northwind", "Built pipelines", ["made-up-fact"], "unknown fact"),
    ("northwind", "Orchestrated backfills with Airflow", ["citybikes-etl"], "belongs to 'citybikes'"),
    ("northwind", "Served PyTorch models from the Kafka consumer", ["northwind-ingest"], "PyTorch"),
    ("northwind", "Fed BigQuery dashboards from Kafka", ["northwind-ingest"], "gap"),
])
def test_unsupported_bullets_are_dropped(env, entry, text, evidence, expect):
    history, layout, ctx = env
    section = "projects" if entry == "citybikes" else "experience"
    comp = compose(history, layout, one_bullet(entry, text, evidence, section), ctx, "t")
    res = next(e for e in comp.entries if e.entry_id == entry)
    b = res.bullets[0]
    assert b.status == "dropped" and res.status == "dropped"
    assert any(expect in i.message for i in b.issues), [i.message for i in b.issues]


def test_entry_in_wrong_section_is_dropped(env):
    history, layout, ctx = env
    comp = compose(history, layout, one_bullet("citybikes", "Built a pipeline", ["citybikes-etl"]), ctx, "t")
    assert next(e for e in comp.entries if e.entry_id == "citybikes").status == "dropped"


def test_limits_are_enforced(env):
    history, layout, ctx = env
    text = "Built a Python Kafka consumer ingesting 2M events/day into PostgreSQL"
    out = ComposeOutput(requirements=[], skills=[], notes="", sections=[
        SectionOut(section_id="experience", entries=[
            EntryOut(entry_id="northwind", reason="r",
                     bullets=[BulletOut(text=text, evidence=["northwind-ingest"])] * 5)])])
    comp = compose(history, layout, out, ctx, "t")
    entry = next(e for e in comp.resume.sections if e.id == "experience").entries[0]
    assert len(entry.bullets) == layout.section("experience").max_bullets


def test_education_is_always_included_and_skills_are_checked(env):
    history, layout, ctx = env
    out = ComposeOutput(requirements=[], notes="", sections=[],
                        skills=[SkillGroupOut(label="Data", items=["Kafka", "dbt"])])
    comp = compose(history, layout, out, ctx, "t")
    edu = next(s for s in comp.resume.sections if s.id == "education")
    assert [e.id for e in edu.entries] == ["state-university"] and edu.entries[0].bullets
    skills = next(s for s in comp.resume.sections if s.id == "skills")
    assert skills.groups[0].items == ["Kafka"] and comp.skills[0].dropped == ["dbt"]


def test_selection_ranks_relevant_entries_and_hides_unverified(env):
    history, layout, _ = env
    ranked = [e.id for e, _ in select_history(history, layout, JOB)]
    assert ranked[0] == "state-university"            # include_all entries come first
    assert ranked.index("northwind") < ranked.index("cs-ta")
    assert all(f.status == "verified" for e, _ in select_history(history, layout, JOB) for f in e.facts)


def test_archive_entries_are_never_used(env):
    history, layout, ctx = env
    archived = history.model_copy(deep=True)
    archived.entries[0].kind = "archive"           # state-university
    assert "state-university" not in [e.id for e, _ in select_history(archived, layout, JOB)]
    comp = compose(archived, layout, ComposeOutput(requirements=[], sections=[], skills=[], notes=""),
                   build_context(archived, JOB), "t")
    assert next(s for s in comp.resume.sections if s.id == "education").entries == []
    assert "state-university" not in [e.id for e in comp.left_out]


def test_job_terms_skip_sentence_starts():
    terms = job_terms("Build pipelines with Spark and Kafka. Write code in C++ and Node.js on AWS.")
    assert {"Spark", "Kafka", "C++", "Node.js", "AWS"} <= terms
    assert "Build" not in terms and "Write" not in terms


def test_sample_reply_end_to_end(env):
    history, layout, _ = env
    out = ComposeOutput.model_validate_json((ROOT / "examples" / "sample_reply.json").read_text(encoding="utf-8"))
    gaps = [q.text for q in out.requirements if not q.supported_by]
    ctx = build_context(history, JOB, layout.max_bullet_chars, gaps)
    comp = compose(history, layout, out, ctx, "t")
    dropped = [b for e in comp.entries for b in e.bullets if b.status == "dropped"]
    assert len(dropped) == 4
    assert {e.id for e in comp.left_out} == {"cs-ta", "studyspot"}
    tex = render_tex(comp.resume)
    assert r"\begin{document}" in tex and "BigQuery" not in tex and "Kubernetes" not in tex
