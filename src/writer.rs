//! The model call. Two ways to reach a model, picked with COPILOT_WRITER:
//!
//! - "chatgpt": your ChatGPT account, through OpenAI's Codex CLI (`codex login` once).
//!   No API key; usage counts against your ChatGPT plan's Codex limits.
//! - "openai":  an OpenAI API key (OPENAI_API_KEY), billed per token.
//!
//! Either way the reply must match the same JSON schema, and every bullet is checked in code
//! afterwards, so the provider never decides what is true.

use crate::proc;
use crate::store::env;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::RwLock;
use std::time::Duration;

const CODEX_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct WriterError(pub String);

type Result<T> = std::result::Result<T, WriterError>;

/// A stand-in writer for tests: (system, user, schema) -> (reply JSON, provenance).
pub type FakeWriter = dyn Fn(&str, &str, &Value) -> Result<(Value, Value)> + Send + Sync;
static FAKE: RwLock<Option<Box<FakeWriter>>> = RwLock::new(None);

pub fn set_fake(f: Option<Box<FakeWriter>>) {
    *FAKE.write().unwrap() = f;
}

pub fn default_model() -> String {
    let m = env("COPILOT_WRITER_MODEL");
    if m.is_empty() { "gpt-5".into() } else { m }
}

pub fn has_api_key() -> bool {
    !env("OPENAI_API_KEY").is_empty()
}

/// chatgpt, openai, or paste (copy the prompt into any chat by hand).
pub fn writer_mode() -> String {
    let mode = env("COPILOT_WRITER").to_lowercase();
    if ["chatgpt", "openai", "paste"].contains(&mode.as_str()) {
        return mode;
    }
    if has_api_key() { "openai".into() } else { "paste".into() }
}

pub fn can_write() -> bool {
    let mode = writer_mode();
    mode == "chatgpt" || (mode == "openai" && has_api_key())
}

/// Call whichever writer is selected. Returns (parsed output, provenance).
pub fn call<T: DeserializeOwned>(system: &str, user: &str, model: Option<&str>, schema: &Value) -> Result<(T, Value)> {
    call_with(system, user, model, schema, None)
}

/// Like `call`, with a reasoning effort (low, medium, high) in place of the model's default.
/// Lower effort answers much sooner; the revision pass uses it, since the critique has already
/// done the thinking.
pub fn call_with<T: DeserializeOwned>(system: &str, user: &str, model: Option<&str>, schema: &Value, effort: Option<&str>) -> Result<(T, Value)> {
    let effort = effort.filter(|e| ["minimal", "low", "medium", "high"].contains(e));
    let (reply, provenance) = call_raw(system, user, model, schema, effort)?;
    let parsed = serde_json::from_value(reply).map_err(|e| WriterError(format!("The reply didn't match the expected format: {e}")))?;
    Ok((parsed, provenance))
}

fn call_raw(system: &str, user: &str, model: Option<&str>, schema: &Value, effort: Option<&str>) -> Result<(Value, Value)> {
    if let Some(f) = FAKE.read().unwrap().as_ref() {
        return f(system, user, schema);
    }
    if writer_mode() == "chatgpt" {
        let (out, mut prov) = call_codex(system, user, schema, effort)?;
        if let Some(e) = effort {
            prov["effort"] = json!(e);
        }
        return Ok((out, prov));
    }
    let model = model.map(String::from).unwrap_or_else(default_model);
    let (out, usage) = call_openai(system, user, &model, schema, effort)?;
    Ok((out, json!({"mode": "openai", "model": model, "usage": usage, "effort": effort})))
}

// ---------------------------------------------------------------- OpenAI API

/// Structured output from the Responses API. Needs OPENAI_API_KEY.
pub fn call_openai(system: &str, user: &str, model: &str, schema: &Value, effort: Option<&str>) -> Result<(Value, Value)> {
    let key = env("OPENAI_API_KEY");
    if key.is_empty() {
        return Err(WriterError("No OpenAI API key is set. Add one in Settings (or .env), or use copy and paste.".into()));
    }
    let mut body = json!({
        "model": model,
        "input": [{"role": "system", "content": system}, {"role": "user", "content": user}],
        "text": {"format": {"type": "json_schema", "name": "reply", "strict": true, "schema": schema}},
    });
    if let Some(e) = effort {
        body["reasoning"] = json!({"effort": e});
    }
    let resp = crate::http::agent()
        .post("https://api.openai.com/v1/responses")
        .set("Authorization", &format!("Bearer {key}"))
        .timeout(Duration::from_secs(600))
        .send_json(body);
    let data: Value = match resp {
        Ok(r) => r.into_json().map_err(|e| WriterError(format!("OpenAI call failed: {e}")))?,
        Err(ureq::Error::Status(code, r)) => {
            let detail = r
                .into_json::<Value>()
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(String::from))
                .unwrap_or_default();
            return Err(WriterError(format!("OpenAI call failed ({code}): {detail}")));
        }
        Err(e) => return Err(WriterError(format!("OpenAI call failed: {e}"))),
    };
    let mut text = String::new();
    for item in data["output"].as_array().into_iter().flatten() {
        for part in item["content"].as_array().into_iter().flatten() {
            if part["type"] == "refusal" {
                return Err(WriterError(format!("The model refused: {}", part["refusal"].as_str().unwrap_or(""))));
            }
            if let Some(t) = part["text"].as_str() {
                text.push_str(t);
            }
        }
    }
    if text.trim().is_empty() {
        return Err(WriterError("The model returned no structured output (it may have refused).".into()));
    }
    let parsed: Value =
        serde_json::from_str(&text).map_err(|e| WriterError(format!("The model's reply wasn't valid JSON: {e}")))?;
    Ok((parsed, data.get("usage").cloned().unwrap_or(json!({}))))
}

// ---------------------------------------------------------------- ChatGPT account (Codex CLI)

/// The codex launcher (COPILOT_CODEX overrides).
pub fn find_codex() -> Option<PathBuf> {
    find_npm_cli("COPILOT_CODEX", "codex")
}

/// A CLI installed with npm. The app may not inherit a shell's PATH, so look in the usual npm
/// global folders too; `env_var` overrides.
pub fn find_npm_cli(env_var: &str, name: &str) -> Option<PathBuf> {
    if let Some(p) = proc::env_path(env_var).filter(|p| p.exists()) {
        return Some(p);
    }
    if let Some(p) = proc::which(name) {
        return Some(p);
    }
    let home = dirs::home_dir().unwrap_or_default();
    let mut candidates = vec![
        proc::env_path("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming")).join("npm"),
        home.join("anaconda3"),
        home.join("miniconda3"),
        proc::env_path("ProgramFiles").unwrap_or_else(|| PathBuf::from("C:/Program Files")).join("nodejs"),
    ];
    if let Some(nvm) = proc::env_path("NVM_SYMLINK") {
        candidates.push(nvm);
    }
    if let Some(local) = proc::env_path("LOCALAPPDATA") {
        if let Ok(rd) = std::fs::read_dir(&local) {
            for e in rd.flatten() {
                candidates.push(e.path().join("nvm").join(".nodejs"));
                if let Ok(sub) = std::fs::read_dir(e.path()) {
                    candidates.extend(sub.flatten().map(|s| s.path().join("nvm").join(".nodejs")));
                }
            }
        }
    }
    for folder in candidates {
        for file in [format!("{name}.cmd"), format!("{name}.exe"), name.to_string()] {
            let p = folder.join(file);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// The ChatGPT model Codex uses, pinned here so a change to your global Codex settings can't
/// slow the app down. gpt-6.2-sol is the plan's fast everyday model: quick, and accurate
/// enough for writing that is fact-checked afterwards. COPILOT_CODEX_MODEL overrides.
pub fn codex_model() -> String {
    let m = crate::store::env("COPILOT_CODEX_MODEL");
    if m.is_empty() { "gpt-6.2-sol".into() } else { m }
}

/// Effort when the caller doesn't say: medium, for the first draft, where accuracy matters most.
/// Follow-ups (revision, chat edits, outreach notes) ask for low.
pub const DRAFT_EFFORT: &str = "medium";

/// {installed, signed_in, path, detail} for the Settings screen.
pub fn codex_status() -> Value {
    let Some(path) = find_codex() else {
        return json!({"installed": false, "signed_in": false, "path": null,
                      "detail": "Codex CLI not found. Install it: npm install -g @openai/codex"});
    };
    let mut cmd = proc::command(&path);
    cmd.args(["login", "status"]);
    match proc::run(cmd, None, Duration::from_secs(30)) {
        Err(e) => json!({"installed": true, "signed_in": false, "path": path, "detail": e.to_string()}),
        Ok(o) => {
            let text = format!("{}{}", o.stdout, o.stderr);
            let detail = text.trim().lines().last().unwrap_or("").to_string();
            json!({"installed": true, "signed_in": o.success(), "path": path, "detail": detail})
        }
    }
}

pub fn call_codex(system: &str, user: &str, schema: &Value, effort: Option<&str>) -> Result<(Value, Value)> {
    let Some(path) = find_codex() else {
        return Err(WriterError("Codex CLI isn't installed. Run `npm install -g @openai/codex`, then `codex login`.".into()));
    };
    let work = tempfile::tempdir().map_err(|e| WriterError(e.to_string()))?;
    let schema_file = work.path().join("schema.json");
    let out_file = work.path().join("reply.json");
    std::fs::write(&schema_file, schema.to_string()).map_err(|e| WriterError(e.to_string()))?;
    // The full prompt goes in on stdin as context; the argument is the instruction.
    // Read-only sandbox in an empty folder: the writer can't change anything on disk,
    // and nothing is saved to Codex's session history.
    let mut cmd = proc::command(&path);
    cmd.arg("exec")
        .arg("Follow the instructions in the input exactly. Reply with only the JSON object.")
        .arg("--output-schema")
        .arg(&schema_file)
        .arg("-o")
        .arg(&out_file)
        .args(["--sandbox", "read-only", "--skip-git-repo-check", "--ephemeral"])
        .current_dir(work.path());
    let effort = effort.unwrap_or(DRAFT_EFFORT);
    cmd.arg("-m").arg(codex_model()).arg("-c").arg(format!("model_reasoning_effort=\"{effort}\""));
    let input = format!("{system}\n\n{user}");
    let out = match proc::run(cmd, Some(&input), CODEX_TIMEOUT) {
        Ok(o) => o,
        Err(proc::RunError::Timeout) => return Err(WriterError("ChatGPT (Codex) took longer than 10 minutes and was stopped.".into())),
        Err(e) => return Err(WriterError(format!("Couldn't start Codex: {e}"))),
    };
    let reply = std::fs::read_to_string(&out_file).unwrap_or_default();
    if !out.success() || reply.trim().is_empty() {
        let text = if out.stderr.trim().is_empty() { &out.stdout } else { &out.stderr };
        let lines: Vec<&str> = text.trim().lines().collect();
        let detail = lines[lines.len().saturating_sub(6)..].join(" | ");
        let hint = if detail.to_lowercase().contains("login") { " Run `codex login` to sign in with your ChatGPT account." } else { "" };
        let detail = if detail.is_empty() { format!("exit {}", out.code.unwrap_or(-1)) } else { detail };
        return Err(WriterError(format!("ChatGPT (Codex) failed: {detail}{hint}")));
    }
    let json_text = crate::models::json_object(&reply).map_err(|e| WriterError(format!("ChatGPT's reply didn't match the expected format: {e}")))?;
    let parsed: Value = serde_json::from_str(json_text)
        .map_err(|e| WriterError(format!("ChatGPT's reply didn't match the expected format: {e}")))?;
    Ok((parsed, json!({"mode": "chatgpt", "via": "codex exec", "model": codex_model(), "effort": effort})))
}
