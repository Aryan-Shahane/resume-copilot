//! The instructions sent to ChatGPT and Claude, which the user can view and edit in Settings.
//!
//! An edited prompt is saved in the data folder (prompts/<key>.md) and used instead of the built-in one;
//! deleting it restores the default. Edits change what the models are asked to do, never the checks:
//! every bullet is still validated against the user's facts in code.

use crate::store;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

pub const INFO: &[(&str, &str, &str)] = &[
    (
        "writer",
        "ChatGPT writer",
        "The instructions ChatGPT gets for every new resume. The job posting, your facts and the layout are added after them.",
    ),
    (
        "reviewer",
        "Claude reviewer",
        "The instructions Claude gets when it reviews a draft. The writer's brief and the draft are added after them.",
    ),
    (
        "chat",
        "Chat revisions",
        "Added after your message when you ask ChatGPT for a change. It must contain {message}, which is replaced by what you type.",
    ),
];

pub fn folder() -> PathBuf {
    store::data().join("prompts")
}

pub fn default(key: &str) -> Result<&'static str> {
    Ok(match key {
        "writer" => crate::prompt::SYSTEM,
        "reviewer" => crate::reviewer::REVIEW_SYSTEM,
        "chat" => crate::service::CHAT_RULES,
        _ => bail!("Unknown prompt."),
    })
}

pub fn get(key: &str) -> String {
    let f = folder().join(format!("{key}.md"));
    if let Ok(text) = std::fs::read_to_string(&f) {
        let text = text.trim();
        if !text.is_empty() {
            return text.to_string();
        }
    }
    default(key).unwrap_or_default().to_string()
}

/// Python-style `str.format(message=...)`: `{message}` is replaced, `{{`/`}}` are literal braces,
/// and any other brace is an error.
pub fn format_message(template: &str, message: &str) -> Result<String> {
    let mut out = String::with_capacity(template.len() + message.len());
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") {
            out.push('{');
            rest = &tail[2..];
        } else if tail.starts_with("}}") {
            out.push('}');
            rest = &tail[2..];
        } else if tail.starts_with("{message}") {
            out.push_str(message);
            rest = &tail["{message}".len()..];
        } else {
            bail!("Other curly braces in the chat prompt must be doubled, like {{{{ and }}}}.");
        }
    }
    out.push_str(rest);
    Ok(out)
}

pub fn save(key: &str, text: &str) -> Result<()> {
    if !INFO.iter().any(|(k, _, _)| *k == key) {
        bail!("Unknown prompt.");
    }
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    if text.is_empty() {
        bail!("The prompt can't be empty. Use Reset to go back to the default.");
    }
    if key == "chat" {
        if !text.contains("{message}") {
            bail!("The chat prompt must contain {{message}}, where your request goes.");
        }
        format_message(text, "")?;
    }
    if text == default(key)?.trim() {
        return reset(key);
    }
    std::fs::create_dir_all(folder())?;
    std::fs::write(folder().join(format!("{key}.md")), format!("{text}\n"))?;
    Ok(())
}

pub fn reset(key: &str) -> Result<()> {
    if !INFO.iter().any(|(k, _, _)| *k == key) {
        bail!("Unknown prompt.");
    }
    let _ = std::fs::remove_file(folder().join(format!("{key}.md")));
    Ok(())
}

pub fn listing() -> Value {
    Value::Array(
        INFO.iter()
            .map(|(k, label, about)| {
                json!({"key": k, "label": label, "about": about, "text": get(k),
                       "default": default(k).unwrap_or_default(), "custom": folder().join(format!("{k}.md")).exists()})
            })
            .collect(),
    )
}
