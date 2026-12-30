<p align="center"><img src="docs/logo.png" alt="Resume Copilot logo" width="420"></p>

# Resume Copilot

A personal, evidence-grounded resume builder. You keep one history of everything you've done. For each job posting, an AI picks the experiences that fit and writes the bullets. Code then checks every claim against your verified facts before anything reaches the page, and you review a report of what was chosen, why, and what was rejected.

It replaces the loop of re-pasting your background into a chat window for every application, then checking by hand that nothing was exaggerated.

> **Status:** working desktop app and CLI, written in Rust: one 6 MB exe with no runtime to install. The sample data describes a fictional person, *Jordan Example*.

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
2. **A layout, not a fixed resume.** `preferences.yaml` defines the sections, which kinds of entries go in each, the page limit, and recommended sizes (for example about 3 experiences with 3 bullets each and 2 projects). The sizes are guides, not caps: the writer sizes each section to the posting and fills the page with relevant material, and if the result runs past the page limit the app trims the last bullets of the longest entries, rebuilding until it fits, and lists what it cut in the review report. Education can be marked as always included. Entries with a kind no section accepts (such as `archive`) stay in your history but never appear on a resume.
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

`ResumeCopilot.exe` with no arguments opens the app in its own window:

- **New resume:** paste a posting, then generate with the API, or copy the prompt into ChatGPT and paste the reply back.
- **Applications:** a letter-size preview, the review report, an editor for the wording (then rebuild), the posting, and status tracking.
  - **Resume & chat:** the resume preview sits beside a chat with ChatGPT, so you can look it over and ask for changes in plain words ("tighten the internship bullets"), on new or past applications. Each revision goes through the same fact checks and the preview and PDF are rebuilt; the conversation is saved with the application. Needs the ChatGPT or OpenAI writer.
  - **Review replay:** plays back how the resume was made. The writer's first draft appears, Claude's comments pin to the bullets they're about, the writer's revision retypes those bullets in place, and the fact checks strike anything they dropped.
  - **Outreach:** finds recruiters and hiring managers at the company with [Apollo.io](https://www.apollo.io), and drafts a short note to each from the resume you built for the role. See [Recruiter outreach](#recruiter-outreach).
  - **Save to Downloads:** copies the PDF to your Downloads folder as `First_Last_Company_N.pdf` (N counts your resumes for that company), ready to attach.
  - **Delete:** removes an application to the Recycle Bin, so it can be restored.
- **Settings â†’ Prompts:** view and edit the ChatGPT writer, Claude reviewer and chat prompts. Edits are saved in `prompts/` in your data folder and can be reset to the defaults; they never turn off the fact checks.
- **Spotlight:** reference resumes and the practices learned from them.
- **History:** edit `history.yaml` and `preferences.yaml`. Saving validates the file and keeps a `.bak.yaml`.
- **Settings:** who writes. **ChatGPT (your account)** runs OpenAI's Codex CLI (`npm install -g @openai/codex`, then `codex login`), so the resume comes from your ChatGPT plan with no API key. It uses `codex exec` with a strict `--output-schema`, in a read-only sandbox in an empty folder, with `--ephemeral`. **OpenAI API key** is billed per token. **Copy and paste** works with any chat model. Every bullet goes through the same checks whichever one writes.
- **While you wait:** builds run in the background, so the rest of the app stays usable. The New resume page (and the application, if you open it) plays the build live: the first draft appears as soon as it's written, Claude's comments pin to bullets as the review comes in, then the revision and the fact checks. A corner panel lists the stages (writing, Claude review, revision, checks, PDF) with the current one highlighted and a timer, and the app chimes when the resume is ready (a lower tone on failure). The window title flashes if it isn't in front. The chime can be turned off in Settings.
- **Claude review (optional):** a second model from a different company checks ChatGPT's draft. It runs through Claude Code on your Claude plan, with no API key: `npm install -g @anthropic-ai/claude-code`, run `claude` once in a terminal and sign in, then press **Test Claude Code** in Settings. Claude then reads the posting on its own, lists requirements the draft's table left out, names stronger facts that went unused, and critiques weak bullets. The writer revises once with that critique. To keep that step fast, bullets it rewrites skip the evidence checks; the review report marks each one as not fact-checked. The critique appears at the top of the review report. If Claude fails (quota, network, overloaded), the first draft is used and the report says so. Code: `src/reviewer.rs`.
- **Models, chosen to balance speed and accuracy:** the first draft uses `gpt-6.2-sol` (the ChatGPT plan's fast everyday model) at medium reasoning effort; the revision, chat edits and outreach notes use low effort, since they apply instructions that are already written. The review uses Claude Sonnet at low effort, falling back to Haiku if Sonnet fails or is busy. Override with `COPILOT_CODEX_MODEL`, `COPILOT_REVISE_EFFORT`, `COPILOT_REVIEWER_MODEL` and `COPILOT_REVIEWER_EFFORT` in `.env`.

The app is a local web UI shown in a Microsoft Edge app window. Its server listens on `127.0.0.1` only, and every request must carry a random token created at launch. It exits when you close the window. PDFs come from LaTeX when it's installed; otherwise Google Chrome (or Edge, if Chrome isn't installed) prints the HTML version of the template, so nothing extra needs installing.

It keeps all data in `Documents\ResumeCopilot`, which the CLI uses too.

## Building

Install Rust with [rustup](https://rustup.rs), then:

```powershell
cargo build --release        # target\release\ResumeCopilot.exe
cargo test
python -m unittest outreach/test_apollo.py
```

The MSVC toolchain (with Visual Studio's C++ build tools) works as is. To build with the GNU toolchain alone, with no MinGW or Visual Studio installed, two of its pieces need standing in for, set up once per machine:

- **dlltool.** rustc calls it to make import libraries for Windows DLLs, and the toolchain's copy needs an assembler it doesn't ship. `tools/dlltool-shim.rs` stands in: it hands back MinGW's import library when the toolchain has one, and uses LLVM's dlltool (`rustup component add llvm-tools`, then copy `llvm-ar.exe` to `%USERPROFILE%\.cargo\tools\llvm-dlltool.exe`) for the rest. Build it with `rustc -O tools/dlltool-shim.rs -o %USERPROFILE%\.cargo\tools\dlltool-shim.exe` and point a git-ignored `.cargo/config.toml` at it:

  ```toml
  [target.x86_64-pc-windows-gnu]
  rustflags = ["-C", "dlltool=C:/Users/<you>/.cargo/tools/dlltool-shim.exe"]
  ```
- **windres.** `build.rs` writes the icon's resource object itself, so no resource compiler is needed.

No dependency compiles C code: HTTPS uses Windows' own TLS (SChannel).

The template is [Jake's Resume](https://github.com/jakegut/resume) (MIT, Jake Gutierrez), the LaTeX resume template popular on Overleaf. PDFs are built with [Tectonic](https://tectonic-typesetting.github.io/) or pdflatex if either is installed; the app also looks for Tectonic in `%LOCALAPPDATA%\ResumeCopilot\tectonic\`. Otherwise headless Google Chrome prints `resume.html`, with Microsoft Edge as the fallback. Every PDF is checked for page count and for text that can be extracted (as ATS software does). The `.tex` file is always written too, for Overleaf.

```powershell
ResumeCopilot check
ResumeCopilot tailor examples/sample_job.txt --company "Lakeview Commerce" --title "Data Engineer Intern"
```

(From a checkout, `cargo run --release -- <command>` does the same.)

### Your own data stays private

Your data lives in one folder: `$COPILOT_DATA` if set, else `Documents\ResumeCopilot` (seeded with the sample on first run). That folder holds `history.yaml`, `preferences.yaml`, `references/`, `practices.yaml`, `applications/` and `.env`. None of it is committed.

### No API key? Use any chat model

```powershell
ResumeCopilot tailor job.txt --company Acme --title "SWE Intern" --dry-run
```

This writes `prompt.md` and `writer_schema.json`. Paste them into ChatGPT, Claude or Gemini and save the JSON reply. Then run the same command with `--reply reply.json --force` in place of `--dry-run`. The evidence checks run either way.

To see the checks at work offline, use the prepared reply. It contains five deliberate mistakes: a fact borrowed from another job, an invented runtime, an unverified Kubernetes claim, BigQuery, and an unsupported skill.

```powershell
ResumeCopilot tailor examples/sample_job.txt --company "Lakeview Commerce" --title "Data Engineer Intern" --reply examples/sample_reply.json --force
```

## What each run produces

Each run creates `applications/<date>-<company>-<title>/`:

| File | Contents |
| --- | --- |
| `job.txt` | The posting as captured |
| `prompt.md` | Exactly what the writer saw |
| `writer_output.json` | The writer's raw structured reply |
| `first_draft.json` / `review.json` | The draft before Claude's review, and the review (used by Review replay) |
| `resume.yaml` | The resume as composed (edit it in the app's Edit tab, or by hand then `ResumeCopilot render`) |
| `resume.tex` / `resume.html` / `resume.pdf` | Rendered output |
| `changes.md` | The review |
| `meta.json` | Provenance (history hash, entries sent with relevance scores, model, token usage, result) and application status |

## Recruiter outreach

The one part written in Python: [`outreach/apollo.py`](outreach/apollo.py), standard library only. The app runs it with your Python 3 and reads JSON back.

1. **Find people (free).** Apollo's People API Search, filtered by the company's domain (guessed from the posting, editable) and titles like university recruiter, technical recruiter and engineering manager. It returns first names, titles and whether Apollo has an email, but no contact details, and uses no credits.
2. **Reveal (1 Apollo credit each).** For the people you pick, People Enrichment returns the full name, work email and LinkedIn.
3. **Draft.** The writer drafts a note under 110 words from your resume for that role, and only from it. Any number in the note that isn't on the resume is flagged, the same rule as resume bullets.
4. **You send it.** Copy the message or open it in your email app. The app never sends anything.

Create the Apollo key under Settings > Integrations > API Keys with access to People API Search and People Enrichment, and paste it into the app's Settings. Tests: `python -m unittest outreach/test_apollo.py`, plus an end-to-end test in `tests/app.rs` that runs the script against a local stand-in for Apollo.

## Spotlight

Add resumes you admire (PDF, DOCX, TXT, MD or TEX):

```powershell
ResumeCopilot spotlight add strong1.pdf strong2.docx
ResumeCopilot spotlight stats             # bullet length, % with numbers, opening verbs, section order
ResumeCopilot spotlight learn             # or --dry-run / --reply, like tailor
```

A model turns the measurements and texts into general **practices** about form, never content. Any practice that quotes 5 or more words from a reference is rejected. The writer sees only the practices, never the reference resumes. Every generated bullet is also compared against the references: a run of 6 or more words shared with one, and absent from your own cited facts, drops the bullet as copied. Your own old resume can be a reference without blocking your own wording.

## Tracking

Track progress with `ResumeCopilot status applications/<folder> interview --note "recruiter screen 1/12"`.

## Project layout

```
src/
  models.rs     history, layout, rendered resume, and the writer's output schema
  store.rs      YAML loading/saving, data folder, .env
  retrieve.rs   ranks experiences against the posting (verified facts only)
  prompt.rs     writer instructions; the posting is fenced off as untrusted data
  writer.rs     ChatGPT (Codex CLI) or OpenAI API structured output
  reviewer.rs   Claude review (via Claude Code) and one bounded revision, with a fallback model
  validate.rs   deterministic evidence checks
  compose.rs    turns the writer's choices into a resume, enforcing checks and limits
  outreach.rs   runs outreach/apollo.py, keeps contacts per application, drafts notes
  render.rs     templates -> LaTeX and HTML; PDF via Tectonic, pdflatex, Chrome or Edge; page and text checks
  report.rs     changes.md
  spotlight.rs  reference resumes, style measurements, practices, copy guard
  prompts.rs    the editable prompts
  service.rs    the pipeline, shared by the CLI and the app
  app.rs        local server for the desktop app (127.0.0.1, per-launch token)
  cli.rs        commands (no command opens the app)
  main.rs       the exe: windowed app, or the CLI when given a command
assets/         ui.html (the app's interface) and icon.ico
templates/      resume.tex.j2, resume.html.j2
data/           sample history.yaml and preferences.yaml
examples/       sample job posting and writer reply
tests/          core.rs (checks and composition), app.rs (pipeline, writers, reviewer, HTTP layer)
build.rs        embeds the icon
tools/          dlltool-shim.rs (see Building)
outreach/       apollo.py (recruiter search via Apollo.io, in Python) and its tests
```

## Roadmap

- [x] **History and layout.** Fact-level history, layout limits, LaTeX rendering, PDF checks.
- [x] **Single-model composition.** Ranking, entry selection, evidence validation, review report, provenance.
- [ ] **Import:** turn existing resumes and notes into draft history entries for you to verify.
- [ ] **Browser extension:** capture a posting from the open tab (on explicit click), then review choices with accept/reject per bullet.
- [x] **Independent reviewer:** a Claude reviewer first identifies the job's requirements on its own, then critiques the composition, followed by one bounded revision. Compare against single-model runs to check the extra cost is worth it.
- [ ] **Chat refinement** for each application ("swap the TA role for StudySpot", "regenerate this bullet"), and saving liked bullets back to history as approved wording.
- [x] **Spotlight:** private reference resumes used for style patterns only; their content is never copied.
- [x] **Desktop app:** one window for tailoring, review, history editing, Spotlight and settings.
- [x] **Rust:** the app was rewritten from Python to Rust: one 6.4 MB exe (from 22.8 MB), same output.
- [x] **Contacts (first version):** Apollo.io search, reveal and fact-grounded drafts, above.
- [ ] **More contacts:** find the right people for each application: recruiters thanked in "I accepted an offer" posts for that team, hiring managers, alumni. Capture only from pages you open yourself (no automated crawling of LinkedIn, which breaks its terms). Rank contacts by team and recency, and draft outreach grounded in your verified facts for you to send yourself. Contact data stays local.
