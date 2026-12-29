//! Independent review by a second model (Gemini) before anything reaches the PDF.
//!
//! 1. Gemini reads the posting on its own and lists what the role needs, so the writer can't
//!    hide a gap by leaving a requirement out of its table.
//! 2. It critiques the draft: weak bullets, a stronger entry passed over, a requirement the
//!    facts support but the draft doesn't show, wording that goes beyond the facts.
//! 3. The writer gets the critique and revises once.
//! 4. The usual evidence checks then run on the revision, exactly as on any draft.
//!
//! A failed review never blocks a resume: the first draft is used and the report says why.

use crate::models::ComposeOutput;
use crate::store::env;
use crate::{progress, schema};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::RwLock;
use std::time::Duration;

const API: &str = "https://generativelanguage.googleapis.com/v1beta";
/// One request: a low-thinking review takes seconds, so a minute means Gemini is struggling.
// Per request. A healthy low-thinking review takes under 15 seconds, so a request that hangs
// past this is cut off early enough to leave the lighter model time within BUDGET.
const TIMEOUT: Duration = Duration::from_secs(40);
/// The whole review, retries included. Past this the first draft is used, so a busy Gemini
/// can't hold a resume up for minutes.
const BUDGET: Duration = Duration::from_secs(90);
const FALLBACK_MODEL: &str = "gemini-flash-lite-latest";
/// Seconds between tries when Gemini is busy.
const RETRY_WAITS: [u64; 1] = [3];
const BUSY: [u16; 3] = [429, 500, 503];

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

pub type FakeGemini = dyn Fn(&str, &str) -> Result<ReviewOut, ReviewError> + Send + Sync;
static FAKE: RwLock<Option<Box<FakeGemini>>> = RwLock::new(None);
pub type FakeKeyTest = dyn Fn(&str) -> Option<String> + Send + Sync;
static FAKE_KEY_TEST: RwLock<Option<Box<FakeKeyTest>>> = RwLock::new(None);

/// Tests: stand in for Gemini.
pub fn set_fake(f: Option<Box<FakeGemini>>) {
    *FAKE.write().unwrap() = f;
}
pub fn set_fake_key_test(f: Option<Box<FakeKeyTest>>) {
    *FAKE_KEY_TEST.write().unwrap() = f;
}

pub fn has_gemini_key() -> bool {
    !env("GEMINI_API_KEY").is_empty()
}

pub fn reviewer_on() -> bool {
    env("COPILOT_REVIEWER").to_lowercase() == "gemini" && has_gemini_key()
}

fn thinking_level() -> String {
    let t = env("COPILOT_REVIEW_THINKING").to_lowercase();
    if ["minimal", "low", "medium", "high"].contains(&t.as_str()) { t } else { "low".into() }
}

pub fn reviewer_model() -> String {
    let m = env("COPILOT_REVIEWER_MODEL");
    if m.is_empty() { "gemini-flash-latest".into() } else { m }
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

enum PostError {
    Status(u16, String),
    Network(String),
}

fn post(url: &str, body: &Value, key: &str) -> Result<Value, PostError> {
    match crate::http::agent().post(url).set("x-goog-api-key", key).timeout(TIMEOUT).send_json(body.clone()) {
        Ok(r) => r.into_json().map_err(|e| PostError::Network(e.to_string())),
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(String::from))
                .unwrap_or(text);
            Err(PostError::Status(code, msg))
        }
        Err(e) => Err(PostError::Network(e.to_string())),
    }
}

pub fn call_gemini(system: &str, user: &str) -> Result<ReviewOut, ReviewError> {
    if let Some(f) = FAKE.read().unwrap().as_ref() {
        return f(system, user);
    }
    let key = env("GEMINI_API_KEY");
    if key.is_empty() {
        return Err(ReviewError("No Gemini API key is set.".into()));
    }
    let body = json!({
        "systemInstruction": {"parts": [{"text": system}]},
        "contents": [{"role": "user", "parts": [{"text": user}]}],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseJsonSchema": schema::for_gemini(&schema::review()),
            // A short critique needs little deliberation: low thinking answers in seconds rather than
            // minutes. COPILOT_REVIEW_THINKING=high (or medium) trades speed for depth.
            "thinkingConfig": {"thinkingLevel": thinking_level()},
        },
    });
    let data = post_with_retry(&reviewer_model(), &body, &key)?;
    let text: String = data["candidates"][0]["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect();
    let parsed = crate::models::json_object(&text)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str::<ReviewOut>(t).map_err(|e| e.to_string()));
    parsed.map_err(|e| {
        let reason = data["promptFeedback"]["blockReason"]
            .as_str()
            .or_else(|| data["candidates"][0]["finishReason"].as_str())
            .unwrap_or("");
        let reason = if reason.is_empty() { String::new() } else { format!(" ({reason})") };
        ReviewError(format!("Gemini's reply wasn't usable{reason}: {e}"))
    })
}

/// Busy (429/5xx): wait and retry, then try the lighter model once before giving up.
fn post_with_retry(primary: &str, body: &Value, key: &str) -> Result<Value, ReviewError> {
    let started = std::time::Instant::now();
    let mut models = vec![primary.to_string()];
    if primary != FALLBACK_MODEL {
        models.push(FALLBACK_MODEL.into());
    }
    let mut last = String::new();
    for m in &models {
        let tries = if m == primary { RETRY_WAITS.len() + 1 } else { 1 };
        for attempt in 0..tries {
            if started.elapsed() > BUDGET {
                return Err(ReviewError(format!(
                    "Gemini was too busy (no answer within {} seconds), so the first draft was used {last}",
                    BUDGET.as_secs()
                )));
            }
            match post(&format!("{API}/models/{m}:generateContent"), body, key) {
                Ok(v) => return Ok(v),
                Err(PostError::Network(e)) => {
                    // A hang or dropped connection: often the model is overloaded, so try the
                    // lighter model before giving up.
                    last = format!("(no answer: {e})");
                    if m == primary && models.len() > 1 {
                        progress::note("Gemini didn't answer; switching to its lighter model…");
                        break;
                    }
                    return Err(ReviewError(format!("Couldn't reach Gemini: {e}")));
                }
                Err(PostError::Status(400, msg)) if msg.to_lowercase().contains("thinking") && body["generationConfig"].get("thinkingConfig").is_some() => {
                    // A model that doesn't take a thinking level: ask again without one.
                    let mut plain = body.clone();
                    plain["generationConfig"].as_object_mut().unwrap().remove("thinkingConfig");
                    return post_with_retry(primary, &plain, key);
                }
                Err(PostError::Status(code, msg)) => {
                    last = format!("({code}) {msg}");
                    if !BUSY.contains(&code) {
                        return Err(ReviewError(format!("Gemini refused the request {last}")));
                    }
                    if m == primary && attempt < RETRY_WAITS.len() {
                        progress::note(&format!("Gemini is busy; trying again in {} seconds…", RETRY_WAITS[attempt]));
                        std::thread::sleep(Duration::from_secs(RETRY_WAITS[attempt]));
                    } else if m == primary {
                        progress::note("Gemini is still busy; switching to its lighter model…");
                    }
                }
            }
        }
    }
    Err(ReviewError(format!("Gemini is busy right now, so the first draft was used {last}")))
}

/// None if the key works, else the reason.
pub fn test_key(key: &str) -> Option<String> {
    if let Some(f) = FAKE_KEY_TEST.read().unwrap().as_ref() {
        return f(key);
    }
    match crate::http::agent().get(&format!("{API}/models?pageSize=1")).set("x-goog-api-key", key).timeout(Duration::from_secs(30)).call() {
        Ok(_) => None,
        Err(ureq::Error::Status(_, r)) => {
            let text = r.into_string().unwrap_or_default();
            Some(
                serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v["error"]["message"].as_str().map(String::from))
                    .unwrap_or(text),
            )
        }
        Err(e) => Some(e.to_string()),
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
    let mut record = json!({"reviewer": "gemini", "model": reviewer_model()});
    let review = match call_gemini(&crate::prompts::get("reviewer"), &review_prompt(user, &draft)) {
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
    let mut lines = vec!["## Gemini review".to_string(), String::new()];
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
