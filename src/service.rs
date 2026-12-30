//! The pipeline, shared by the command line and the desktop app.

use crate::compose::{compose, Outcome};
use crate::models::ComposeOutput;
use crate::prompt::build_user_prompt;
use crate::render::{build_outputs, CompileResult};
use crate::report::build_report;
use crate::retrieve::{select_history, verified_skills};
use crate::spotlight::{self, PracticesOut};
use crate::validate::build_context;
use crate::{progress, prompts, reviewer, schema, store, writer};
use anyhow::{bail, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;

pub const STAGES: &[&str] = &["draft", "ready", "submitted", "oa", "interview", "offer", "rejected", "withdrawn"];

pub fn slug(text: &str) -> String {
    static NON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
    let s = NON.replace_all(&text.to_lowercase(), "-").trim_matches('-').to_string();
    let s: String = s.chars().take(40).collect();
    if s.is_empty() { "job".into() } else { s }
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

// ---------------------------------------------------------------- history

pub fn check() -> Result<Value> {
    let history = store::load_history()?;
    let layout = store::load_layout()?;
    let ids = history.all_ids();
    let mut dupes: Vec<String> = ids.iter().filter(|i| ids.iter().filter(|j| j == i).count() > 1).cloned().collect();
    dupes.sort();
    dupes.dedup();
    let mut problems = vec![];
    if !dupes.is_empty() {
        problems.push(format!("duplicate ids: {}", dupes.join(", ")));
    }
    let kinds: Vec<&String> = layout.sections.iter().flat_map(|s| s.kinds.iter()).collect();
    let mut facts: Vec<&crate::models::Fact> = history.entries.iter().flat_map(|e| e.facts.iter()).collect();
    facts.extend(history.skills.iter());
    Ok(json!({
        "data": store::data().display().to_string(),
        "name": history.profile.name,
        "entries": history.entries.len(),
        "facts": history.fact_index().len(),
        "unverified": facts.iter().filter(|f| !f.verified()).map(|f| f.id.clone()).collect::<Vec<_>>(),
        "archived": history.entries.iter().filter(|e| !kinds.contains(&&e.kind)).map(|e| format!("{} ({})", e.id, e.kind)).collect::<Vec<_>>(),
        "problems": problems,
        "sample": history.profile.name == "Jordan Example",
    }))
}

// ---------------------------------------------------------------- postings

// Lines that job boards add around a posting: match scores, networking upsells, other
// people's names. Dropped so they don't distract the writer or get sent to a model.
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(\d{1,3}%|strong match|good match|fair match|experience level|skill|education match|growth opportunities|h1b sponsor.*|insider connection.*|find any email|beyond your network|from your previous company|from your school|previously@.*|@.*|.* & \d+ connections?|\d+ email credits?.*|discover valuable connections.*|get \dx more responses.*|represents the skills you have|find out how your skills align.*|apply now|easy apply|save|share|report( this)? job|show (more|less)|see more|[a-z])$",
    )
    .unwrap()
});
static COMPANY: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"(?m)^([A-Z][\w&.'-]*(?: [A-Z][\w&.'-]*){0,3}) (?:is|are) (?:hiring|looking|seeking)\b").unwrap(),
        Regex::new(r"(?m)\bAbout ([A-Z][\w&.'-]*(?: [A-Z][\w&.'-]*){0,3})\s*$").unwrap(),
        Regex::new(r"\b(?:[Aa]t|[Jj]oin) ([A-Z][\w&.'-]*(?: [A-Z][\w&.'-]*){0,2})(?: is| as|,|\.)").unwrap(),
    ]
});
// Where the role ends on the first line: before ", City, ST", " - ", " | ", " @ " or " at ".
static TITLE_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r",\s*[A-Z][a-z]+,\s*[A-Z]{2}\b|\s+[-|@]\s+|\s+at\s+").unwrap());
static TRAILING_COMPANY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\s[-|@]\s|\sat\s)([A-Z][\w&.' -]{1,40})$").unwrap());
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://\S+").unwrap());

pub fn clean_posting(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut lines: Vec<&str> = Vec::new();
    let mut blank = false;
    for line in text.split('\n').map(str::trim) {
        if line.is_empty() {
            if !lines.is_empty() && !blank {
                lines.push("");
            }
            blank = true;
            continue;
        }
        if NOISE.is_match(line) {
            continue;
        }
        lines.push(line);
        blank = false;
    }
    format!("{}\n", lines.join("\n").trim())
}

/// Best guess at company and role from a pasted posting (used for the folder name).
pub fn guess_company_title(text: &str) -> (Option<String>, Option<String>) {
    let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let cut = TITLE_END.find(first).map(|m| m.start()).unwrap_or(first.len());
    let mut title = first[..cut].trim_matches(|c| c == ' ' || c == ',').to_string();
    if title.chars().count() > 50 && title.contains(',') {
        title = title.split(',').next().unwrap_or("").trim().to_string();
    }
    if title.chars().count() > 70 {
        let head: String = title.chars().take(70).collect();
        title = head.rsplit_once(' ').map(|(a, _)| a.to_string()).unwrap_or(head);
    }
    let title = (!title.is_empty()).then_some(title);
    let mut company = None;
    for pat in COMPANY.iter() {
        if let Some(c) = pat.captures(text) {
            let name = c[1].to_string();
            if !["we", "you", "the team", "this role", "our"].contains(&name.to_lowercase().as_str()) {
                company = Some(name.trim().to_string());
                break;
            }
        }
    }
    if company.is_none() {
        company = TRAILING_COMPANY.captures(first).map(|c| c[1].trim().to_string());
    }
    (company, title)
}

// ---------------------------------------------------------------- tailoring

pub struct Draft {
    pub app_dir: PathBuf,
    pub system: String,
    pub user: String,
}

impl Draft {
    /// Rebuild a draft from the prompt saved next to an application.
    pub fn load(app_dir: &Path) -> Result<Draft> {
        let text = store::read_text(&app_dir.join("prompt.md"))?;
        let (system, user) = text.split_once("\n\n# User\n\n").unwrap_or((&text, ""));
        Ok(Draft {
            app_dir: app_dir.to_path_buf(),
            system: system.strip_prefix("# System\n\n").unwrap_or(system).to_string(),
            user: user.to_string(),
        })
    }
}

#[derive(Default)]
pub struct NewApp<'a> {
    pub company: Option<&'a str>,
    pub title: Option<&'a str>,
    pub url: Option<&'a str>,
    pub label: Option<&'a str>,
    pub force: bool,
}

/// Select history, write the prompt and metadata. No model call yet.
pub fn new_application(job_text: &str, opts: NewApp) -> Result<Draft> {
    if job_text.trim().is_empty() {
        bail!("Paste a job posting first.");
    }
    let raw_text = job_text;
    let job_text = clean_posting(raw_text);
    let (mut company, mut title) = (opts.company.map(String::from), opts.title.map(String::from));
    if company.is_none() && title.is_none() {
        (company, title) = guess_company_title(&job_text);
    }
    let url = opts
        .url
        .map(String::from)
        .or_else(|| URL.find(raw_text).map(|m| m.as_str().trim_end_matches([')', '.', ',']).to_string()));
    let history = store::load_history()?;
    let prefs = store::load_preferences()?;
    let layout = store::layout_from(&prefs)?;

    let joined = [company.as_deref(), title.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let label = if !joined.is_empty() { joined } else { opts.label.unwrap_or("job").to_string() };
    let apps = store::applications();
    let base_name = format!("{}-{}", today(), slug(&label));
    let mut app_dir = apps.join(&base_name);
    let mut n = 2;
    while app_dir.exists() && !opts.force {
        // Same job twice: keep both.
        app_dir = apps.join(format!("{base_name}-{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&app_dir)?;
    std::fs::write(app_dir.join("job.txt"), &job_text)?;
    if raw_text.trim() != job_text.trim() {
        std::fs::write(app_dir.join("job_raw.txt"), raw_text)?;
    }

    let selected = select_history(&history, &layout, &job_text);
    let practices = spotlight::load_practices();
    let entries: Vec<_> = selected.iter().map(|(e, _)| e.clone()).collect();
    let user = build_user_prompt(&entries, &verified_skills(&history), &layout, &prefs, &job_text, &practices);
    let system = prompts::get("writer");
    std::fs::write(app_dir.join("prompt.md"), format!("# System\n\n{system}\n\n# User\n\n{user}"))?;
    std::fs::write(app_dir.join("writer_schema.json"), serde_json::to_string_pretty(&schema::compose_output())?)?;
    let meta = json!({
        "label": label, "company": company, "title": title, "url": url,
        "created": now_iso(),
        "history_sha": store::file_sha(&store::data().join("history.yaml"))?,
        "entries_sent": selected.iter().map(|(e, s)| json!({"id": e.id, "score": *s as i64})).collect::<Vec<_>>(),
        "practices": practices.len(),
        "status": "draft",
        "writer": {"mode": "pending"},
    });
    write_meta(&app_dir, &meta)?;
    Ok(Draft { app_dir, system, user })
}

/// One block to paste into any chat model (ChatGPT, Claude, Gemini...).
pub fn paste_prompt(draft: &Draft) -> String {
    format!(
        "{}\n\n{}\n\n## Output format\nReply with ONLY a JSON object (no prose, no code fence) that matches this JSON schema:\n{}\n",
        draft.system,
        draft.user,
        schema::compose_output()
    )
}

pub fn parse_reply(text: &str) -> Result<ComposeOutput> {
    ComposeOutput::from_reply(text)
}

/// Write, then (if the Gemini reviewer is on) review and revise once. The review is saved
/// next to the application and folded into changes.md by finish().
pub fn run_writer(draft: &Draft, model: Option<&str>, review: Option<bool>) -> Result<(ComposeOutput, Value)> {
    // Seconds per stage, saved with the application, so slow runs can be explained.
    let timings = std::cell::RefCell::new(Map::new());
    let clock = std::cell::Cell::new(std::time::Instant::now());
    let lap = |name: &str| {
        let secs = (clock.get().elapsed().as_secs_f64() * 10.0).round() / 10.0;
        timings.borrow_mut().insert(name.to_string(), json!(secs));
        clock.set(std::time::Instant::now());
    };
    progress::stage("write");
    let (output, mut writer_info): (ComposeOutput, Value) = writer::call(&draft.system, &draft.user, model, &schema::compose_output())?;
    lap("write");
    let mut output = output;
    // Written as soon as each exists, so the replay can play while the build runs.
    std::fs::write(draft.app_dir.join("first_draft.json"), serde_json::to_string_pretty(&output)?)?;
    if review.unwrap_or_else(reviewer::reviewer_on) {
        progress::stage("review");
        // The revision applies a critique that's already written, so it needs little reasoning.
        let effort = store::env("COPILOT_REVISE_EFFORT");
        let effort = if effort.is_empty() { "low".to_string() } else { effort };
        let rewrite = |s: &str, u: &str| -> Result<ComposeOutput> {
            lap("review");
            progress::stage("revise");
            let out = writer::call_with::<ComposeOutput>(s, u, model, &schema::compose_output(), Some(&effort))?.0;
            lap("revise");
            Ok(out)
        };
        let first_texts: std::collections::HashSet<String> = bullet_texts(&output).collect();
        let review_file = draft.app_dir.join("review.json");
        let on_review = |r: &Value| {
            let _ = std::fs::write(&review_file, serde_json::to_string_pretty(r).unwrap_or_default());
        };
        let (revised, record) = reviewer::review_and_revise(&draft.system, &draft.user, output, rewrite, on_review);
        if record["revised"].as_bool() == Some(true) {
            // Bullets the revision rewrote skip the fact checks (see EvidenceContext::unchecked).
            let changed: Vec<String> = bullet_texts(&revised).filter(|t| !first_texts.contains(t)).collect();
            writer_info["unchecked"] = json!(changed);
        }
        if !timings.borrow().contains_key("review") {
            lap("review");
        }
        output = revised;
        if record["revised"].as_bool() != Some(true) {
            progress::skip("revise");
        }
        std::fs::write(draft.app_dir.join("review.json"), serde_json::to_string_pretty(&record)?)?;
        let mut summary = record.as_object().cloned().unwrap_or_default();
        summary.remove("review");
        writer_info["review"] = Value::Object(summary);
    }
    writer_info["seconds"] = Value::Object(timings.into_inner());
    Ok((output, writer_info))
}

/// Take one item off the resume to make it shorter: the last bullet of the entry with the most
/// bullets (later sections first on ties), or, once every entry is down to one bullet, the last
/// entry of the last section that has more than one. Sections that are always shown in full
/// (education) are left alone. Returns what was removed, or None if nothing can go.
pub fn trim_one(resume: &mut crate::models::Resume, layout: &crate::models::Layout) -> Option<String> {
    let trimmable = |id: &str| layout.sections.iter().any(|s| s.id == id && !s.include_all && s.kind == crate::models::SectionKind::Entries);
    let mut best: Option<(usize, usize, usize)> = None; // (bullets, section, entry)
    for (si, s) in resume.sections.iter().enumerate() {
        if !trimmable(&s.id) {
            continue;
        }
        for (ei, e) in s.entries.iter().enumerate() {
            if e.bullets.len() > 1 && best.is_none_or(|(n, _, _)| e.bullets.len() >= n) {
                best = Some((e.bullets.len(), si, ei));
            }
        }
    }
    if let Some((_, si, ei)) = best {
        let e = &mut resume.sections[si].entries[ei];
        let b = e.bullets.pop()?;
        return Some(format!("{}: {}", e.heading, b.text.replace("**", "")));
    }
    let si = resume.sections.iter().rposition(|s| trimmable(&s.id) && s.entries.len() > 1)?;
    let e = resume.sections[si].entries.pop()?;
    Some(format!("{} (whole entry)", e.heading))
}

fn bullet_texts(out: &ComposeOutput) -> impl Iterator<Item = String> + '_ {
    out.sections.iter().flat_map(|s| s.entries.iter()).flat_map(|e| e.bullets.iter()).map(|b| b.text.clone())
}

/// Validate the writer's output, build the resume, PDF and review report.
pub fn finish(app_dir: &Path, output: &ComposeOutput, writer_info: Value) -> Result<Value> {
    let mut meta = read_meta(app_dir)?;
    let job_text = store::read_text(&app_dir.join("job.txt"))?;
    let history = store::load_history()?;
    let layout = store::load_layout()?;
    std::fs::write(app_dir.join("writer_output.json"), serde_json::to_string_pretty(output)?)?;

    progress::stage("check");
    let gaps = output.gaps();
    let mut ctx = build_context(&history, &job_text, layout.max_bullet_chars, &gaps, spotlight::reference_shingles(None));
    ctx.unchecked = writer_info["unchecked"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(String::from)).collect();
    let name = app_dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let comp = compose(&history, &layout, output, &ctx, &name);
    progress::stage("pdf");
    // Section sizes are recommendations, so the writer may overshoot the page. Trim the last
    // bullet of the longest entry (the writer puts each entry's strongest bullets first) and
    // rebuild until it fits.
    let mut resume = comp.resume.clone();
    let mut compiled = build_outputs(&resume, app_dir, Some(layout.max_pages))?;
    let mut trimmed: Vec<String> = Vec::new();
    while compiled.pages.is_some_and(|p| p > layout.max_pages) && trimmed.len() < 12 {
        let Some(cut) = trim_one(&mut resume, &layout) else { break };
        trimmed.push(cut);
        compiled = build_outputs(&resume, app_dir, Some(layout.max_pages))?;
    }
    store::save_resume(&resume, &app_dir.join("resume.yaml"))?;
    let label = meta["label"].as_str().unwrap_or("").to_string();
    let mut report = build_report(&label, output, &comp, &ctx.facts, Some(&compiled));
    if let Ok(text) = std::fs::read_to_string(app_dir.join("review.json")) {
        if let Ok(review) = serde_json::from_str::<Value>(&text) {
            if let Some((head, tail)) = report.split_once("## Requirements") {
                report = format!("{head}{}\n## Requirements{tail}", reviewer::report_section(&review).join("\n"));
            }
        }
    }
    if !trimmed.is_empty() {
        report.push_str(&format!(
            "\n## Trimmed to fit {} page(s)\n\nThese passed the checks but didn't fit, so they were left off the final PDF:\n\n{}\n",
            layout.max_pages,
            trimmed.iter().map(|t| format!("- {t}")).collect::<Vec<_>>().join("\n")
        ));
    }
    std::fs::write(app_dir.join("changes.md"), report)?;

    let bullets: Vec<_> = comp.all_bullets().collect();
    let result = json!({
        "entries": comp.entries.iter().filter(|e| e.status == Outcome::Kept).map(|e| e.entry_id.clone()).collect::<Vec<_>>(),
        "bullets_kept": bullets.iter().filter(|b| b.kept()).count(),
        "bullets_dropped": bullets.iter().filter(|b| !b.kept()).count(),
        "flagged": bullets.iter().filter(|b| b.kept() && !b.issues.is_empty()).count(),
        "left_out": comp.left_out.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
        "gaps": gaps,
        "pdf": compiled.pdf_path.as_ref().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()),
        "pages": compiled.pages,
        "engine": compiled.engine,
        "problems": compiled.problems,
        "trimmed_to_fit": trimmed,
    });
    meta["writer"] = writer_info;
    meta["result"] = result.clone();
    if meta["status"] == "draft" {
        meta["status"] = json!("ready");
    }
    write_meta(app_dir, &meta)?;
    let mut result = result;
    result["pdf_name"] = json!(export_pdf(app_dir)?);
    Ok(result)
}

/// Rebuild .tex/.html/.pdf after hand-editing resume.yaml.
pub fn rerender(app_dir: &Path) -> Result<CompileResult> {
    let resume = store::load_resume(&app_dir.join("resume.yaml"))?;
    let r = build_outputs(&resume, app_dir, Some(store::load_layout()?.max_pages))?;
    export_pdf(app_dir)?;
    Ok(r)
}

/// Letters and digits only, each word capitalised and joined: "lakeview commerce" -> "LakeviewCommerce".
fn name_part(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

/// The PDF you submit, named First_Last_Company_N.pdf, where N counts your resumes for that
/// company (1 for the first). The number is fixed when first given, so rebuilding keeps the name.
pub fn pdf_name(app_dir: &Path, meta: &mut Value) -> Result<String> {
    if let Some(n) = meta["pdf_name"].as_str() {
        return Ok(n.to_string());
    }
    let profile = store::load_history()?.profile.name;
    let words: Vec<&str> = profile.split_whitespace().collect();
    let first = name_part(words.first().copied().unwrap_or("Resume"));
    let last = if words.len() > 1 { name_part(words[words.len() - 1]) } else { String::new() };
    let company = meta["company"].as_str().filter(|c| !c.trim().is_empty()).map(name_part);
    let company = company.filter(|c| !c.is_empty()).unwrap_or_else(|| {
        name_part(meta["label"].as_str().unwrap_or("Job").split_whitespace().next().unwrap_or("Job"))
    });
    let prefix = [first, last, company].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_") + "_";
    // Count the names already given to other applications for this company.
    let mut taken = 0;
    if let Ok(rd) = std::fs::read_dir(store::applications()) {
        for d in rd.flatten().map(|e| e.path()).filter(|p| p != app_dir) {
            if let Ok(m) = read_meta(&d) {
                if let Some(n) = m["pdf_name"].as_str().and_then(|n| n.strip_prefix(&prefix)).and_then(|n| n.trim_end_matches(".pdf").parse::<u32>().ok()) {
                    taken = taken.max(n);
                }
            }
        }
    }
    let name = format!("{prefix}{}.pdf", taken + 1);
    meta["pdf_name"] = json!(name);
    Ok(name)
}

/// Copy resume.pdf to its submission name (see pdf_name). Returns that name, if there's a PDF.
pub fn export_pdf(app_dir: &Path) -> Result<Option<String>> {
    let pdf = app_dir.join("resume.pdf");
    if !pdf.exists() {
        return Ok(None);
    }
    let mut meta = read_meta(app_dir)?;
    let name = pdf_name(app_dir, &mut meta)?;
    std::fs::copy(&pdf, app_dir.join(&name))?;
    write_meta(app_dir, &meta)?;
    Ok(Some(name))
}

// ---------------------------------------------------------------- applications

pub fn read_meta(app_dir: &Path) -> Result<Value> {
    Ok(serde_json::from_str(&store::read_text(&app_dir.join("meta.json"))?)?)
}

pub fn write_meta(app_dir: &Path, meta: &Value) -> Result<()> {
    std::fs::write(app_dir.join("meta.json"), serde_json::to_string_pretty(meta)?)?;
    Ok(())
}

#[derive(Debug, thiserror::Error)]
#[error("Not found: {0}")]
pub struct NotFound(pub String);

/// Resolve an application folder name, refusing anything outside applications/.
pub fn app_path(name: &str) -> Result<PathBuf> {
    let bad = name.is_empty() || name.contains(['/', '\\', ':']) || name == "." || name == ".." || name.starts_with('.');
    let path = store::applications().join(name);
    if bad || !path.join("meta.json").exists() {
        return Err(NotFound(name.to_string()).into());
    }
    Ok(path)
}

pub fn list_applications() -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(store::applications()) else { return vec![] };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("meta.json").exists()).collect();
    dirs.sort();
    dirs.reverse();
    dirs.iter()
        .filter_map(|d| {
            let m = read_meta(d).ok()?;
            Some(json!({
                "name": d.file_name()?.to_string_lossy(),
                "label": m["label"], "status": m["status"], "created": m["created"], "url": m["url"],
                "has_pdf": d.join("resume.pdf").exists(),
                "done": m.get("result").is_some(),
            }))
        })
        .collect()
}

pub fn set_status(app_dir: &Path, stage: &str, note: Option<&str>) -> Result<Value> {
    let mut meta = read_meta(app_dir)?;
    meta["status"] = json!(stage);
    let entry = json!({"stage": stage, "date": today(), "note": note});
    match meta.get_mut("history").and_then(Value::as_array_mut) {
        Some(h) => h.push(entry),
        None => meta["history"] = json!([entry]),
    }
    write_meta(app_dir, &meta)?;
    Ok(meta)
}

// ---------------------------------------------------------------- spotlight

pub fn learn_practices(model: Option<&str>) -> Result<Value> {
    let texts = spotlight::load_references();
    if texts.is_empty() {
        bail!("Add at least one reference resume first.");
    }
    let (out, _): (PracticesOut, Value) = writer::call(spotlight::LEARN_SYSTEM, &spotlight::learn_prompt(&texts), model, &schema::practices())?;
    save_learned(&out, Some(&texts))
}

pub fn learn_paste_prompt() -> Result<String> {
    let texts = spotlight::load_references();
    if texts.is_empty() {
        bail!("Add at least one reference resume first.");
    }
    Ok(format!(
        "{}\n\n{}\n## Output format\nReply with ONLY a JSON object (no prose, no code fence) matching this JSON schema:\n{}\n",
        spotlight::LEARN_SYSTEM,
        spotlight::learn_prompt(&texts),
        schema::practices()
    ))
}

pub fn save_learned(out: &PracticesOut, texts: Option<&std::collections::BTreeMap<String, String>>) -> Result<Value> {
    let loaded;
    let texts = match texts {
        Some(t) => t,
        None => {
            loaded = spotlight::load_references();
            &loaded
        }
    };
    let (kept, rejected) = spotlight::check_practices(out, texts);
    spotlight::save_practices(&kept, Some(texts.keys().cloned().collect()))?;
    Ok(json!({"practices": kept, "rejected": rejected, "notes": out.notes}))
}

pub fn parse_practices_reply(text: &str) -> Result<PracticesOut> {
    Ok(serde_json::from_str(crate::models::json_object(text)?)?)
}

// ---------------------------------------------------------------- delete

/// Tests turn this off so they never touch the real Recycle Bin.
pub static USE_RECYCLE_BIN: AtomicBool = AtomicBool::new(true);

/// Send a folder to the Windows Recycle Bin, so a deletion can be undone. False if unavailable.
#[cfg(windows)]
fn to_recycle_bin(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
    };
    if !USE_RECYCLE_BIN.load(Ordering::Relaxed) {
        return false;
    }
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let mut from: Vec<u16> = std::ffi::OsStr::new(&s).encode_wide().collect();
    from.extend([0, 0]); // double-null-terminated list
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_SILENT | FOF_NOCONFIRMATION | FOF_ALLOWUNDO | FOF_NOERRORUI) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !path.exists() }
}

#[cfg(not(windows))]
fn to_recycle_bin(_: &Path) -> bool {
    false
}

/// Remove an application folder: to the Recycle Bin on Windows, else to applications/.trash/.
/// Returns where it went.
pub fn delete_application(name: &str) -> Result<String> {
    let d = app_path(name)?;
    if to_recycle_bin(&d) {
        return Ok("Recycle Bin".into());
    }
    let trash = store::applications().join(".trash");
    std::fs::create_dir_all(&trash)?;
    let target = trash.join(format!("{name}-{}", chrono::Local::now().format("%Y%m%d%H%M%S")));
    std::fs::rename(&d, &target)?;
    Ok(target.display().to_string())
}

// ---------------------------------------------------------------- chat about a resume

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatTurn {
    /// A short answer to the candidate, plain sentences.
    pub reply: String,
    /// Whether `output` differs from the current draft.
    pub changed: bool,
    /// The full draft, revised if the request called for it.
    pub output: ComposeOutput,
}

pub const CHAT_RULES: &str = "## The candidate's request

{message}

Answer in `reply`: two or three plain sentences saying what you changed, or why you didn't.
Return the complete draft in `output`, revised only as the request asks, and set `changed`.
All the original rules still apply: every bullet must cite facts from the list above and claim nothing
beyond them. If the candidate asks for something the facts don't support (a number, a tool, a result),
say so in `reply` and leave it out; suggest adding it to their history if it's true. Your revision goes
through the same automatic checks, and bullets that fail them are dropped.";

pub fn load_chat(app_dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(app_dir.join("chat.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Ask the writer for a change to this resume, in conversation. A revision is checked and rebuilt
/// like any draft; the previous draft is kept as writer_output.prev.json.
pub fn chat(app_dir: &Path, message: &str, model: Option<&str>) -> Result<Value> {
    let message = message.trim();
    if message.is_empty() {
        bail!("Type what you'd like changed.");
    }
    if !writer::can_write() {
        bail!("Chat needs a writer: choose ChatGPT (your account) or an OpenAI API key in Settings.");
    }
    let current_file = app_dir.join("writer_output.json");
    if !current_file.exists() {
        bail!("Build this resume first, then chat about changes.");
    }
    let draft = Draft::load(app_dir)?;
    let mut history = load_chat(app_dir);
    let convo: Vec<String> = history
        .iter()
        .skip(history.len().saturating_sub(12))
        .map(|t| format!("{}: {}", if t["role"] == "user" { "Candidate" } else { "You" }, t["text"].as_str().unwrap_or("")))
        .collect();
    let current = store::read_text(&current_file)?;
    let mut prompt = format!("{}\n\n## The current draft\n{current}", draft.user);
    if !convo.is_empty() {
        prompt.push_str(&format!("\n\n## Conversation so far\n{}", convo.join("\n")));
    }
    prompt.push_str(&format!("\n\n{}", prompts::format_message(&prompts::get("chat"), message)?));

    progress::stage("write");
    let (turn, writer_info): (ChatTurn, Value) = writer::call_with(&draft.system, &prompt, model, &schema::chat_turn(), Some("low"))?;
    let now = now_iso();
    history.push(json!({"role": "user", "text": message, "at": now}));
    let mut result = Value::Null;
    if turn.changed {
        std::fs::write(app_dir.join("writer_output.prev.json"), &current)?;
        let meta = read_meta(app_dir)?;
        let mut info: Map<String, Value> = meta["writer"].as_object().cloned().unwrap_or_default();
        let turns = info.get("chat_turns").and_then(Value::as_i64).unwrap_or(0) + 1;
        info.insert("chat_turns".into(), json!(turns));
        info.insert("last_chat".into(), writer_info["mode"].clone());
        result = finish(app_dir, &turn.output, Value::Object(info))?;
    }
    let mut reply = turn.reply.clone();
    if let Some(n) = result["bullets_dropped"].as_u64().filter(|n| *n > 0) {
        reply.push_str(&format!(" (The checks dropped {n} bullet(s); see the review report.)"));
    }
    history.push(json!({"role": "assistant", "text": reply, "at": now, "changed": turn.changed}));
    std::fs::write(app_dir.join("chat.json"), serde_json::to_string_pretty(&history)?)?;
    Ok(json!({"reply": reply, "changed": turn.changed, "result": result}))
}

/// For error messages: is this a "not found" error?
pub fn is_not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<NotFound>().is_some()
}
