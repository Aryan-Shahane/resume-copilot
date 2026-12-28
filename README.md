# Resume Copilot

A personal, evidence-grounded resume tailoring tool. Give it a job posting and it produces a job-specific version of an approved baseline resume, with every claim traced back to a verified fact and every change explained in a diff you review before sending.

It replaces the loop of re-pasting your background, old resumes and job descriptions into a chat window, then manually checking that nothing was exaggerated.

> **Status:** Phase 1 and part of Phase 2 work (from the command line). The sample data describes a fictional person, *Jordan Example*; replace it with your own.

## How it works

```mermaid
flowchart LR
    J[Job posting] --> R[Fact selection]
    F[(facts.yaml<br/>verified claims)] --> R
    B[(Baseline resume<br/>approved, never auto-edited)] --> W
    R --> W[Writer model<br/>structured edits + evidence ids]
    W --> V{Deterministic<br/>evidence checks}
    V -->|pass| A[Apply to a copy]
    V -->|fail| X[Rejected, shown in report]
    A --> T[LaTeX template] --> P[PDF + page/text checks]
    A --> D[changes.md<br/>before/after, reasons, evidence, gaps]
```

1. **Facts are the source of truth.** `data/facts.yaml` holds everything you can defend in an interview (claims, technologies, exact metrics, where the proof lives). Only `verified` facts are used.
2. **Baselines are the approved starting points.** `data/baselines/*.yaml` hold structured resumes. Every section, entry and bullet has a stable id, and every bullet cites the facts behind it. Tailoring works on a copy; the baseline file is never changed.
3. **The writer proposes edits, not a new resume.** It returns structured operations (`rewrite_bullet`, `add_bullet`, `remove_bullet`, `reorder_entries`, `reorder_bullets`, `set_skills`). Each one comes with a reason and the fact ids that support it, and the job's requirements are listed with any gaps.
4. **Code checks the claims, not another model.** An edit is rejected if it:
   - cites a missing or unverified fact,
   - introduces a number that isn't in the cited evidence,
   - names a known technology the cited facts don't mention,
   - uses a term the writer itself listed as a gap.

   Job-posting terms not found in the evidence, and over-long bullets, are applied but flagged for you to check.
5. **You review `changes.md`**, fix anything by hand in `resume.yaml`, and re-render.

The LaTeX is generated from a template (`templates/resume.tex.j2`), and all text is escaped, so content can't inject LaTeX commands and the layout stays consistent. Contact details are excluded from anything sent to a model.

## Quick start

```powershell
python -m venv .venv
.venv\Scripts\activate
pip install -r requirements.txt
copy .env.example .env      # then add your OPENAI_API_KEY
```

For PDFs, install [Tectonic](https://tectonic-typesetting.github.io/), a self-contained LaTeX engine (for example `conda install -c conda-forge tectonic`). Without it you still get the `.tex` file, which you can compile anywhere, such as Overleaf.

```powershell
python -m copilot check                      # lint facts and baselines
python -m copilot render general_swe         # baseline -> out/general_swe.tex (+ .pdf)
python -m copilot tailor examples/sample_job.txt --company "Lakeview Commerce" --title "Data Engineer Intern"
```

### No API key? Use any chat model

```powershell
python -m copilot tailor job.txt --company Acme --title "SWE Intern" --dry-run
```

This writes `prompt.md` and `writer_schema.json`. Paste them into ChatGPT, Claude or Gemini and save the JSON reply. Then run the same command with `--edits reply.json --force` in place of `--dry-run`. The evidence checks run either way.

To try the full pipeline offline with a prepared reply that includes three deliberately bad edits:

```powershell
python -m copilot tailor examples/sample_job.txt --company "Lakeview Commerce" --title "Data Engineer Intern" --edits examples/sample_edits.json --force
```

## What each run produces

Each run creates `applications/<date>-<company>-<title>/`, which works like a branch off the baseline:

| File | Contents |
| --- | --- |
| `job.txt` | The posting as captured |
| `prompt.md` | Exactly what the writer saw |
| `writer_output.json` | The writer's raw structured reply |
| `resume.yaml` | The tailored resume (edit this by hand if needed) |
| `resume.tex` / `resume.pdf` | Rendered output |
| `changes.md` | The review: requirements and gaps, rejected edits, applied edits with before/after, reasons and evidence |
| `meta.json` | Provenance (baseline id, revision and hash, facts sent, model, token usage) and application status |

Track progress with `python -m copilot status applications/<folder> interview --note "recruiter screen 1/12"`.

## Project layout

```
copilot/
  models.py     Fact, Resume, and the writer's output schema
  store.py      YAML loading/saving, .env
  retrieve.py   ranks verified facts against the posting
  prompt.py     writer instructions; the posting is fenced off as untrusted data
  writer.py     OpenAI structured-output call (provider is swappable)
  validate.py   deterministic evidence checks
  apply.py      validates and applies edits in order to a copy of the baseline
  render.py     Jinja -> LaTeX, compile, page-count and text-extraction checks
  report.py     changes.md
  cli.py        commands
data/           facts.yaml, preferences.yaml, baselines/
templates/      resume.tex.j2
examples/       sample job posting and writer reply
tests/
```

## Roadmap

- [x] **Phase 1: resume foundation.** Fact base, structured baselines, LaTeX rendering, PDF checks.
- [x] **Phase 2a: single-model tailoring.** Fact selection, structured edits, evidence validation, review report, provenance.
- [ ] **Import:** turn an existing `.tex` or PDF resume into draft facts and a baseline for you to review.
- [ ] **Phase 2b: browser extension.** Capture a posting from the open tab (on explicit click), then show the diff with accept/reject per edit.
- [ ] **Phase 3: independent reviewer.** A Gemini reviewer first identifies the job's requirements on its own, then critiques the writer's edits, followed by one bounded revision. Compare against single-model runs to check the extra cost is worth it.
- [ ] **Chat refinement** for each application, regenerating selected bullets, and promoting approved changes back to a baseline.
- [ ] **Phase 4: Spotlight.** Private reference resumes used for style patterns only; their content is never copied.
- [ ] **Contacts.** Find the right people for each application: recruiters thanked in "I accepted an offer" posts for that team, hiring managers, alumni. Capture only from pages you open yourself (no automated crawling of LinkedIn, which breaks its terms). Rank contacts by team and recency, and draft outreach grounded in your verified facts for you to send yourself. Contact data stays local.
