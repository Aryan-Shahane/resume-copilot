# Resume Copilot

A personal, evidence-grounded resume builder. You keep one history of everything you've done. For each job posting, an AI picks the experiences that fit and writes the bullets. Code then checks every claim against your verified facts before anything reaches the page, and you review a report of what was chosen, why, and what was rejected.

It replaces the loop of re-pasting your background into a chat window for every application, then checking by hand that nothing was exaggerated.

> **Status:** command-line MVP. The sample data describes a fictional person, *Jordan Example*.

## How it works

```mermaid
flowchart LR
    J[Job posting] --> S[Rank experiences]
    H[(history.yaml<br/>every experience + verified facts)] --> S
    L[(Layout<br/>sections, limits, 1 page)] --> W
    S --> W[Writer model<br/>chooses entries, writes bullets<br/>citing fact ids]
    W --> V{Deterministic<br/>evidence checks}
    V -->|pass| R[Resume]
    V -->|fail| X[Dropped, shown in report]
    R --> T[LaTeX template] --> P[PDF + page/text checks]
    R --> D[changes.md<br/>choices, reasons, evidence, gaps, left out]
```

1. **Your history is the source of truth.** `history.yaml` lists every job, research position, project and degree. Each one holds the individual facts you can defend: the claim, technologies, exact metrics, optional longer `details`, an optional approved `bullet` wording, and where the proof lives. Only facts marked `verified` are ever used.
2. **A layout, not a fixed resume.** `preferences.yaml` defines the sections, which kinds of entries go in each, and the limits (for example 3 experiences with 3 bullets each, 2 projects, 1 page). Education can be marked as always included. Entries with a kind no section accepts (such as `archive`) stay in your history but never appear on a resume.
3. **The writer composes.** For each posting it lists the requirements and any gaps, chooses and orders the most relevant entries, explains each choice, and writes bullets that cite the facts they're based on. It reuses your approved wording where that fits.
4. **Code checks the claims, not another model.** A bullet is dropped if it:
   - cites a missing or unverified fact,
   - cites a fact from a different experience (so a detail from one job can't show up under another),
   - contains a number that isn't in its cited facts,
   - names a known technology its facts don't mention,
   - uses a term the writer itself listed as a gap.

   Layout limits are enforced in code too. Job-posting terms not found in the evidence, and over-long bullets, are kept but flagged.
5. **You review `changes.md`**. It shows the resume section by section with the reason for each choice, the evidence behind each bullet, struck-through rejected bullets, unsupported skills, and the experiences that were left out. You can hand-edit `resume.yaml` and re-render.

All text is escaped before it goes into the LaTeX template, so content can't inject LaTeX commands. Contact details and evidence locations are never sent to a model.

## Quick start

```powershell
python -m venv .venv
.venv\Scripts\activate
pip install -r requirements.txt
copy .env.example .env      # then add your OPENAI_API_KEY
```

For PDFs, install [Tectonic](https://tectonic-typesetting.github.io/), a self-contained LaTeX engine (for example `conda install -c conda-forge tectonic`). Without it you still get the `.tex` file, which you can compile anywhere, such as Overleaf.

```powershell
python -m copilot check
python -m copilot tailor examples/sample_job.txt --company "Lakeview Commerce" --title "Data Engineer Intern"
```

### Your own data stays private

Copy `data/` to `data.local/` and replace the sample with your real history. `data.local/` is git-ignored and is used automatically whenever it exists (or set `COPILOT_DATA` to any folder). The `applications/` output folder is git-ignored as well.

### No API key? Use any chat model

```powershell
python -m copilot tailor job.txt --company Acme --title "SWE Intern" --dry-run
```

This writes `prompt.md` and `writer_schema.json`. Paste them into ChatGPT, Claude or Gemini and save the JSON reply. Then run the same command with `--reply reply.json --force` in place of `--dry-run`. The evidence checks run either way.

To see the checks at work offline, use the prepared reply. It contains five deliberate mistakes: a fact borrowed from another job, an invented runtime, an unverified Kubernetes claim, BigQuery, and an unsupported skill.

```powershell
python -m copilot tailor examples/sample_job.txt --company "Lakeview Commerce" --title "Data Engineer Intern" --reply examples/sample_reply.json --force
```

## What each run produces

Each run creates `applications/<date>-<company>-<title>/`:

| File | Contents |
| --- | --- |
| `job.txt` | The posting as captured |
| `prompt.md` | Exactly what the writer saw |
| `writer_output.json` | The writer's raw structured reply |
| `resume.yaml` | The resume as composed (edit by hand, then `python -m copilot render`) |
| `resume.tex` / `resume.pdf` | Rendered output |
| `changes.md` | The review |
| `meta.json` | Provenance (history hash, entries sent with relevance scores, model, token usage, result) and application status |

Track progress with `python -m copilot status applications/<folder> interview --note "recruiter screen 1/12"`.

## Project layout

```
copilot/
  models.py     history, layout, rendered resume, and the writer's output schema
  store.py      YAML loading/saving, data folder selection, .env
  retrieve.py   ranks experiences against the posting (verified facts only)
  prompt.py     writer instructions; the posting is fenced off as untrusted data
  writer.py     OpenAI structured-output call (provider is swappable)
  validate.py   deterministic evidence checks
  compose.py    turns the writer's choices into a resume, enforcing checks and limits
  render.py     Jinja -> LaTeX, compile, page-count and text-extraction checks
  report.py     changes.md
  cli.py        commands
data/           sample history.yaml and preferences.yaml
templates/      resume.tex.j2
examples/       sample job posting and writer reply
tests/
```

## Roadmap

- [x] **History and layout.** Fact-level history, layout limits, LaTeX rendering, PDF checks.
- [x] **Single-model composition.** Ranking, entry selection, evidence validation, review report, provenance.
- [ ] **Import:** turn existing resumes and notes into draft history entries for you to verify.
- [ ] **Browser extension:** capture a posting from the open tab (on explicit click), then review choices with accept/reject per bullet.
- [ ] **Independent reviewer:** a Gemini reviewer first identifies the job's requirements on its own, then critiques the composition, followed by one bounded revision. Compare against single-model runs to check the extra cost is worth it.
- [ ] **Chat refinement** for each application ("swap the TA role for StudySpot", "regenerate this bullet"), and saving liked bullets back to history as approved wording.
- [ ] **Spotlight:** private reference resumes used for style patterns only; their content is never copied.
- [ ] **Contacts:** find the right people for each application: recruiters thanked in "I accepted an offer" posts for that team, hiring managers, alumni. Capture only from pages you open yourself (no automated crawling of LinkedIn, which breaks its terms). Rank contacts by team and recency, and draft outreach grounded in your verified facts for you to send yourself. Contact data stays local.
