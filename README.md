# Resume Copilot

A personal, evidence-grounded resume builder. You keep one history of everything you've done. For each job posting, an AI picks the experiences that fit and writes the bullets. Code then checks every claim against your verified facts before anything reaches the page, and you review a report of what was chosen, why, and what was rejected.

It replaces the loop of re-pasting your background into a chat window for every application, then checking by hand that nothing was exaggerated.

> **Status:** working desktop app and CLI. The sample data describes a fictional person, *Jordan Example*.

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

## Desktop app

`python -m copilot` (or the packaged `ResumeCopilot.exe`) opens the app in its own window:

- **New resume:** paste a posting, then generate with the API, or copy the prompt into ChatGPT and paste the reply back.
- **Applications:** a letter-size preview, the review report, an editor for the wording (then rebuild), the posting, and status tracking.
  - **Resume & chat:** the resume preview sits beside a chat with ChatGPT, so you can look it over and ask for changes in plain words ("tighten the internship bullets"), on new or past applications. Each revision goes through the same fact checks and the preview and PDF are rebuilt; the conversation is saved with the application. Needs the ChatGPT or OpenAI writer.
  - **Delete:** removes an application to the Recycle Bin, so it can be restored.
- **Settings → Prompts:** view and edit the ChatGPT writer, Gemini reviewer and chat prompts. Edits are saved in `prompts/` in your data folder and can be reset to the defaults; they never turn off the fact checks.
- **Spotlight:** reference resumes and the practices learned from them.
- **History:** edit `history.yaml` and `preferences.yaml`. Saving validates the file and keeps a `.bak.yaml`.
- **Settings:** who writes. **ChatGPT (your account)** runs OpenAI's Codex CLI (`npm install -g @openai/codex`, then `codex login`), so the resume comes from your ChatGPT plan with no API key. It uses `codex exec` with a strict `--output-schema`, in a read-only sandbox in an empty folder, with `--ephemeral`. **OpenAI API key** is billed per token. **Copy and paste** works with any chat model. Every bullet goes through the same checks whichever one writes.
- **While you wait:** a progress panel lists the stages (writing, Gemini review, revision, checks, PDF) with the current one highlighted and a timer, and the app chimes when the resume is ready (a lower tone on failure). The window title flashes if it isn't in front. The chime can be turned off in Settings.
- **Gemini review (optional):** paste a Gemini API key from Google AI Studio into Settings (it's tested before it's saved). Gemini then reads the posting on its own, lists requirements the draft's table left out, names stronger facts that went unused, and critiques weak bullets. The writer revises once with that critique, and the evidence checks run again on the revision. The critique appears at the top of the review report. If Gemini fails (quota, network), the first draft is used and the report says so. Code: `copilot/reviewer.py`.

The app is a local web UI shown in a Microsoft Edge app window. Its server listens on `127.0.0.1` only, and every request must carry a random token created at launch. It exits when you close the window. PDFs come from LaTeX when it's installed; otherwise Google Chrome (or Edge, if Chrome isn't installed) prints the HTML version of the template, so nothing extra needs installing.

Build the exe with PyInstaller (see `launcher.py`). It keeps all data in `Documents\ResumeCopilot`, which the CLI also uses once it exists.

## Quick start

```powershell
python -m venv .venv
.venv\Scripts\activate
pip install -r requirements.txt
copy .env.example .env      # then add your OPENAI_API_KEY
```

The template is [Jake's Resume](https://github.com/jakegut/resume) (MIT, Jake Gutierrez), the LaTeX resume template popular on Overleaf. PDFs are built with [Tectonic](https://tectonic-typesetting.github.io/) or pdflatex if either is installed; the app also looks for Tectonic in `%LOCALAPPDATA%\ResumeCopilot\tectonic\`. Otherwise headless Google Chrome prints `resume.html`, with Microsoft Edge as the fallback. Every PDF is checked for page count and for text that can be extracted (as ATS software does). The `.tex` file is always written too, for Overleaf.

```powershell
python -m copilot check
python -m copilot tailor examples/sample_job.txt --company "Lakeview Commerce" --title "Data Engineer Intern"
```

### Your own data stays private

Your data lives in one folder, chosen in this order: `$COPILOT_DATA`, then `Documents\ResumeCopilot`, then a git-ignored `data.local/`, then the `data/` sample. That folder holds `history.yaml`, `preferences.yaml`, `references/`, `practices.yaml`, `applications/` and `.env`. None of it is committed.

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
| `resume.tex` / `resume.html` / `resume.pdf` | Rendered output |
| `changes.md` | The review |
| `meta.json` | Provenance (history hash, entries sent with relevance scores, model, token usage, result) and application status |

## Spotlight

Add resumes you admire (PDF, DOCX, TXT, MD or TEX):

```powershell
python -m copilot spotlight add strong1.pdf strong2.docx
python -m copilot spotlight stats             # bullet length, % with numbers, opening verbs, section order
python -m copilot spotlight learn             # or --dry-run / --reply, like tailor
```

A model turns the measurements and texts into general **practices** about form, never content. Any practice that quotes 5 or more words from a reference is rejected. The writer sees only the practices, never the reference resumes. Every generated bullet is also compared against the references: a run of 6 or more words shared with one, and absent from your own cited facts, drops the bullet as copied. Your own old resume can be a reference without blocking your own wording.

## Tracking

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
  render.py     Jinja -> LaTeX and HTML; PDF via LaTeX, Chrome or Edge; page-count and text-extraction checks
  report.py     changes.md
  spotlight.py  reference resumes, style measurements, practices, copy guard
  service.py    the pipeline, shared by the CLI and the app
  app.py        local server for the desktop app (127.0.0.1, per-launch token)
  ui.html       the app's interface
  cli.py        commands (no command opens the app)
data/           sample history.yaml and preferences.yaml
templates/      resume.tex.j2, resume.html.j2
launcher.py     entry point for the packaged exe
examples/       sample job posting and writer reply
tests/
```

## Roadmap

- [x] **History and layout.** Fact-level history, layout limits, LaTeX rendering, PDF checks.
- [x] **Single-model composition.** Ranking, entry selection, evidence validation, review report, provenance.
- [ ] **Import:** turn existing resumes and notes into draft history entries for you to verify.
- [ ] **Browser extension:** capture a posting from the open tab (on explicit click), then review choices with accept/reject per bullet.
- [x] **Independent reviewer:** a Gemini reviewer first identifies the job's requirements on its own, then critiques the composition, followed by one bounded revision. Compare against single-model runs to check the extra cost is worth it.
- [ ] **Chat refinement** for each application ("swap the TA role for StudySpot", "regenerate this bullet"), and saving liked bullets back to history as approved wording.
- [x] **Spotlight:** private reference resumes used for style patterns only; their content is never copied.
- [x] **Desktop app:** one window for tailoring, review, history editing, Spotlight and settings.
- [ ] **Contacts:** find the right people for each application: recruiters thanked in "I accepted an offer" posts for that team, hiring managers, alumni. Capture only from pages you open yourself (no automated crawling of LinkedIn, which breaks its terms). Rank contacts by team and recency, and draft outreach grounded in your verified facts for you to send yourself. Contact data stays local.
