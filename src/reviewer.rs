//! Independent review by a second model (Claude) before anything reaches the PDF.
//!
//! 1. Claude reads the posting on its own and lists what the role needs, so the writer can't
//!    hide a gap by leaving a requirement out of its table.
//! 2. It critiques the draft: weak bullets, a stronger entry passed over, a requirement the
//!    facts support but the draft doesn't show, wording that goes beyond the facts.
//! 3. The writer gets the critique and revises once.
//! 4. The usual evidence checks then run on the revision, exactly as on any draft.
//!
//! A failed review never blocks a resume: the first draft is used and the report says why.
//!
//! Claude is reached through Claude Code on your Claude plan, not an API key.

use crate::models::ComposeOutput;
use crate::store::env;
use crate::{proc, progress, schema};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::{Duration, Instant};

/// The review runs through Claude Code (Anthropic's CLI) on your Claude plan: run `claude` once
/// in a terminal to sign in. No API key.
///
/// Models balance speed and accuracy: Sonnet at low effort for the review (much sharper than
/// Haiku, much faster than Opus), Haiku as the fallback when Sonnet fails or is busy.
const PRIMARY_MODEL: &str = "sonnet";
const FALLBACK_MODEL: &str = "haiku";
const EFFORT: &str = "low";
/// One CLI run. The CLI starts up and signs in before it asks the model.
const TIMEOUT: Duration = Duration::from_secs(90);
/// The whole review, fallback included. Past this the first draft is used.
const BUDGET: Duration = Duration::from_secs(150);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewIssue {
    /// The bullet text or entry id the issue is about.
    #[serde(rename = "where")]
    pub where_: String,
    pub problem: String,
    pub suggestion: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewOut {
    /// Read independently from the posting.
    pub requirements: Vec<String>,
    /// In the posting but missing from the draft's table.
    pub missed_requirements: Vec<String>,
    /// Fact ids the draft should have used, with why.
    pub unshown_strengths: Vec<String>,
    pub issues: Vec<ReviewIssue>,
    /// One or two sentences overall.
    pub verdict: String,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ReviewError(pub String);

pub type FakeReviewer = dyn Fn(&str, &str) -> Result<ReviewOut, ReviewError> + Send + Sync;
static FAKE: RwLock<Option<Box<FakeReviewer>>> = RwLock::new(None);

/// Tests: stand in for the reviewer.
pub fn set_fake(f: Option<Box<FakeReviewer>>) {
    *FAKE.write().unwrap() = f;
}

/// The Claude Code executable (COPILOT_CLAUDE overrides). npm installs a `claude.cmd` launcher
/// next to the real `claude.exe`; the exe is used directly so arguments skip cmd.exe's quoting.
pub fn find_claude() -> Option<PathBuf> {
    let p = crate::writer::find_npm_cli("COPILOT_CLAUDE", "claude")?;
    let exe = p.parent()?.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
    Some(if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd")) && exe.is_file() { exe } else { p })
}

/// On when COPILOT_REVIEWER is "claude" (or "gemini", from older settings) and Claude Code is
/// installed.
pub fn reviewer_on() -> bool {
    matches!(env("COPILOT_REVIEWER").to_lowercase().as_str(), "claude" | "gemini")
        && (find_claude().is_some() || FAKE.read().unwrap().is_some())
}

pub fn reviewer_model() -> String {
    let m = env("COPILOT_REVIEWER_MODEL");
    if m.is_empty() { PRIMARY_MODEL.into() } else { m }
}

pub const REVIEW_SYSTEM: &str = "You review a tailored resume draft before it is sent. You did not write it.
Be specific and blunt; praise nothing. Every fact on the resume must come from the candidate's
fact list: never suggest adding anything that is not in it. Cite fact ids exactly as given.

Do this:
1. Read the job posting yourself and list its requirements (at most 8 short phrases), essential first.
2. List requirements from your list that the draft's own requirements table omits.
3. Name facts from the list that would answer a requirement better than what the draft used.
4. The weakest bullets: vague, no result, a number buried, padded, or claiming more than their
   cited facts say. Quote the bullet in `where` and give a concrete fix that stays within the facts.
5. One- or two-sentence verdict.

Be brief: at most 3 issues (only the ones that matter most), each problem and suggestion one
sentence. At most 3 missed requirements and 3 underused facts. Skip nitpicks; an empty list is fine.";

fn pretty(v: &impl Serialize) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// `brief` is the writer's own input: the posting, the candidate's facts and the layout.
pub fn review_prompt(brief: &str, draft: &ComposeOutput) -> String {
    format!("<writer_brief>\n{brief}\n</writer_brief>\n\n<draft>\n{}\n</draft>", pretty(draft))
}

pub fn revise_prompt(original_user: &str, draft: &ComposeOutput, review: &ReviewOut) -> String {
    format!(
        "{original_user}\n\n## Your first draft\n{}\n\n## An independent reviewer's critique\n{}\n\nRevise the draft. Change only what the critique names: apply it where the cited facts support it, and ignore any suggestion that would need a fact not in the list. Copy every other entry and bullet unchanged. Add any missed requirements to the requirements table (as gaps if nothing supports them). Same rules and output format as before.",
        pretty(draft),
        pretty(review)
    )
}

fn reviewer_effort() -> String {
    let e = env("COPILOT_REVIEWER_EFFORT");
    if e.is_empty() { EFFORT.into() } else { e }
}

pub fn call_reviewer(system: &str, user: &str) -> Result<ReviewOut, ReviewError> {
    if let Some(f) = FAKE.read().unwrap().as_ref() {
        return f(system, user);
    }
    let Some(path) = find_claude() else {
        return Err(ReviewError("Claude Code isn't installed. Run `npm install -g @anthropic-ai/claude-code`, then `claude` once to sign in.".into()));
    };
    // The CLI has no strict output schema, so the schema goes in the prompt and the reply is
    // checked against it here.
    let input = format!(
        "{system}\n\n{user}\n\nReply with one JSON object that matches this JSON Schema, and nothing else (no prose, no code fences):\n{}",
        schema::review()
    );
    let started = Instant::now();
    let primary = reviewer_model();
    let mut models = vec![primary.clone()];
    if primary != FALLBACK_MODEL {
        models.push(FALLBACK_MODEL.into());
    }
    let mut last = String::new();
    for model in &models {
        let left = BUDGET.saturating_sub(started.elapsed());
        if left < Duration::from_secs(20) {
            break;
        }
        if !last.is_empty() {
            progress::note(&format!("Claude {primary} didn't answer; trying {model}…"));
        }
        match run_cli(&path, model, &input, left.min(TIMEOUT)) {
            Ok(text) => match parse_review(&text) {
                Ok(r) => return Ok(r),
                Err(e) => last = format!("Claude's reply wasn't usable: {e}."),
            },
            Err(e) => {
                if e.contains("sign in") {
                    return Err(ReviewError(e));
                }
                last = e;
            }
        }
    }
    Err(ReviewError(format!("{last} The first draft was used.")))
}

/// Run one headless prompt; returns the model's text. The prompt goes in on stdin, tools are
/// off, nothing is saved as a session, and it runs in an empty folder so no project settings or
/// CLAUDE.md files are picked up.
fn run_cli(path: &std::path::Path, model: &str, input: &str, timeout: Duration) -> Result<String, String> {
    let work = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut cmd = proc::command(path);
    cmd.args(["-p", "Follow the instructions above exactly. Reply with only the JSON object."])
        .args(["--model", model, "--effort", &reviewer_effort(), "--output-format", "json"])
        .args(["--tools", "", "--no-session-persistence", "--strict-mcp-config"])
        .args(["--system-prompt", "You review resumes. You answer with exactly one JSON object and nothing else."])
        .current_dir(work.path());
    let out = match proc::run(cmd, Some(input), timeout) {
        Ok(o) => o,
        Err(proc::RunError::Timeout) => return Err(format!("Claude ({model}) gave no answer within {} seconds.", timeout.as_secs())),
        Err(e) => return Err(format!("Couldn't start Claude Code: {e}")),
    };
    let reply = crate::models::json_object(&out.stdout).ok().and_then(|t| serde_json::from_str::<Value>(t).ok());
    if let Some(v) = &reply {
        let text = v["result"].as_str().unwrap_or("");
        if v["is_error"].as_bool() == Some(true) {
            return Err(cli_error(model, if text.is_empty() { v["subtype"].as_str().unwrap_or("error") } else { text }));
        }
        if out.success() && !text.is_empty() {
            return Ok(text.to_string());
        }
    }
    let text = if out.stderr.trim().is_empty() { &out.stdout } else { &out.stderr };
    let lines: Vec<&str> = text.trim().lines().collect();
    let detail = lines[lines.len().saturating_sub(4)..].join(" | ");
    Err(cli_error(model, if detail.is_empty() { "no reply" } else { &detail }))
}

fn cli_error(model: &str, detail: &str) -> String {
    let low = detail.to_lowercase();
    if ["login", "log in", "logged in", "auth", "sign in", "credential", "api key"].iter().any(|w| low.contains(w)) {
        format!("Claude Code needs you to sign in: open a terminal, run `claude` and sign in with your Claude account. ({detail})")
    } else {
        format!("Claude ({model}) failed: {detail}")
    }
}

/// The review JSON from the model's text (tolerating code fences or a sentence around it).
pub fn parse_review(text: &str) -> Result<ReviewOut, String> {
    let t = crate::models::json_object(text).map_err(|e| e.to_string())?;
    serde_json::from_str::<ReviewOut>(t).map_err(|e| e.to_string())
}

/// {installed, path, version, ok, detail} for Settings. `try_it` sends a tiny prompt, which
/// shows whether you're signed in.
pub fn reviewer_status(try_it: bool) -> Value {
    let Some(path) = find_claude() else {
        return json!({"installed": false, "detail": "Claude Code not found. Install it: npm install -g @anthropic-ai/claude-code"});
    };
    let mut cmd = proc::command(&path);
    cmd.arg("--version");
    let version = proc::run(cmd, None, Duration::from_secs(30)).ok().map(|o| o.stdout.trim().to_string()).unwrap_or_default();
    if !try_it {
        return json!({"installed": true, "path": path, "version": version});
    }
    match run_cli(&path, FALLBACK_MODEL, "Reply with the single word OK.", Duration::from_secs(90)) {
        Ok(_) => json!({"installed": true, "path": path, "version": version, "ok": true, "detail": "Signed in and answering."}),
        Err(e) => json!({"installed": true, "path": path, "version": version, "ok": false, "detail": e}),
    }
}

/// Returns (output to use, review record). `rewrite(system, user)` calls the writer.
pub fn review_and_revise(
    system: &str,
    user: &str,
    draft: ComposeOutput,
    rewrite: impl FnOnce(&str, &str) -> anyhow::Result<ComposeOutput>,
    on_review: impl FnOnce(&Value),
) -> (ComposeOutput, Value) {
    let mut record = json!({"reviewer": "claude", "via": "claude code", "model": reviewer_model(), "effort": reviewer_effort()});
    let review = match call_reviewer(&crate::prompts::get("reviewer"), &review_prompt(user, &draft)) {
        Ok(r) => r,
        Err(e) => {
            record["error"] = json!(e.0);
            return (draft, record);
        }
    };
    // Brief by design (and in case the model ignores the schema's caps): the top 3 of each.
    let mut review = review;
    review.issues.truncate(3);
    review.missed_requirements.truncate(3);
    review.unshown_strengths.truncate(3);
    record["review"] = serde_json::to_value(&review).unwrap();
    on_review(&record);
    if review.issues.is_empty() && review.missed_requirements.is_empty() && review.unshown_strengths.is_empty() {
        record["revised"] = json!(false);
        return (draft, record);
    }
    match rewrite(system, &revise_prompt(user, &draft, &review)) {
        Ok(revised) => {
            record["revised"] = json!(true);
            (revised, record)
        }
        Err(e) => {
            record["revised"] = json!(false);
            record["error"] = json!(format!("Revision failed, first draft used: {e}"));
            (draft, record)
        }
    }
}

pub fn report_section(record: &Value) -> Vec<String> {
    let mut lines = vec!["## Claude review".to_string(), String::new()];
    let error = record["error"].as_str();
    if record.get("review").is_none() {
        if let Some(e) = error {
            lines.push(format!("⚠️ The review didn't run, so this is the writer's first draft. {e}"));
            lines.push(String::new());
        }
        return lines;
    }
    let r = &record["review"];
    lines.push(format!("**Verdict:** {}", r["verdict"].as_str().unwrap_or("")));
    lines.push(String::new());
    lines.push(if record["revised"].as_bool() == Some(true) {
        "The writer revised the draft with this critique. Bullets it rewrote skip the fact checks and are marked below.".into()
    } else {
        "No revision was needed.".into()
    });
    lines.push(String::new());
    if let Some(e) = error {
        lines.push(format!("⚠️ {e}"));
        lines.push(String::new());
    }
    let list = |key: &str| -> Vec<String> { r[key].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(String::from).collect() };
    let missed = list("missed_requirements");
    if !missed.is_empty() {
        lines.push("**Requirements the first draft left out:**".into());
        lines.push(String::new());
        lines.extend(missed.iter().map(|x| format!("- {x}")));
        lines.push(String::new());
    }
    let unshown = list("unshown_strengths");
    if !unshown.is_empty() {
        lines.push("**Facts it said were underused:**".into());
        lines.push(String::new());
        lines.extend(unshown.iter().map(|x| format!("- {x}")));
        lines.push(String::new());
    }
    if let Some(issues) = r["issues"].as_array().filter(|a| !a.is_empty()) {
        lines.push("**Critique:**".into());
        lines.push(String::new());
        for i in issues {
            lines.push(format!(
                "- *{}*: {} → {}",
                i["where"].as_str().unwrap_or(""),
                i["problem"].as_str().unwrap_or(""),
                i["suggestion"].as_str().unwrap_or("")
            ));
        }
        lines.push(String::new());
    }
    lines
}
