//! Reading and writing the YAML files that hold everything, and the data folder itself.

use crate::models::{History, Layout, Resume};
use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Sample data and templates are compiled into the executable.
pub const SAMPLE_HISTORY: &str = include_str!("../data/history.yaml");
pub const SAMPLE_PREFERENCES: &str = include_str!("../data/preferences.yaml");

static DATA_OVERRIDE: RwLock<Option<PathBuf>> = RwLock::new(None);

/// The Documents folder Explorer shows (often redirected to OneDrive).
fn documents() -> PathBuf {
    dirs::document_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Documents"))
}

pub fn home() -> PathBuf {
    documents().join("ResumeCopilot")
}

/// The source checkout, for running from the repo with `cargo run`.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The one folder holding history.yaml, preferences.yaml, references/, applications/ and .env.
///
/// $COPILOT_DATA wins. Then Documents/ResumeCopilot.
pub fn data() -> PathBuf {
    if let Some(p) = DATA_OVERRIDE.read().unwrap().clone() {
        return p;
    }
    if let Ok(p) = std::env::var("COPILOT_DATA") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    home()
}

/// Point the whole app at another data folder (tests use a throwaway copy).
pub fn set_data_dir(path: Option<PathBuf>) {
    *DATA_OVERRIDE.write().unwrap() = path;
}

pub fn applications() -> PathBuf {
    data().join("applications")
}
pub fn references() -> PathBuf {
    data().join("references")
}
pub fn practices_file() -> PathBuf {
    data().join("practices.yaml")
}
pub fn env_file() -> PathBuf {
    data().join(".env")
}

/// The sample data shipped in the repo (used by tests and examples).
pub fn sample_dir() -> PathBuf {
    repo_root().join("data")
}

/// First run: seed the data folder with the sample files. Returns true if it seeded.
pub fn ensure_data() -> Result<bool> {
    let d = data();
    std::fs::create_dir_all(&d)?;
    let mut seeded = false;
    for (name, text) in [("history.yaml", SAMPLE_HISTORY), ("preferences.yaml", SAMPLE_PREFERENCES)] {
        let p = d.join(name);
        if !p.exists() {
            std::fs::write(&p, text)?;
            seeded = true;
        }
    }
    std::fs::create_dir_all(references())?;
    std::fs::create_dir_all(applications())?;
    Ok(seeded)
}

/// Minimal .env loader (KEY=VALUE lines); real environment variables win.
pub fn load_env() {
    for path in [env_file(), repo_root().join(".env")] {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            let key = key.trim();
            if std::env::var_os(key).is_none() {
                let value = value.trim().trim_matches('"').trim_matches('\'');
                std::env::set_var(key, value);
            }
        }
    }
}

/// Set KEY=value in the data folder's .env (and in this process).
pub fn save_env_value(key: &str, value: &str) -> Result<()> {
    let path = env_file();
    let prefix = format!("{key}=");
    let mut lines: Vec<String> = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().starts_with(&prefix))
        .map(String::from)
        .collect();
    if value.is_empty() {
        std::env::remove_var(key);
    } else {
        lines.push(format!("{key}={value}"));
        std::env::set_var(key, value);
    }
    let mut text = lines.join("\n");
    if !lines.is_empty() {
        text.push('\n');
    }
    std::fs::write(&path, text)?;
    Ok(())
}

pub fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}

pub fn read_text(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("couldn't read {}", path.display()))
}

pub fn read_yaml<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = read_text(path)?;
    parse_yaml(&text).with_context(|| format!("{} is not valid", path.file_name().unwrap_or_default().to_string_lossy()))
}

pub fn parse_yaml<T: DeserializeOwned>(text: &str) -> Result<T> {
    // An empty file is an empty mapping, as in PyYAML's safe_load(...) or {}.
    let text = if text.trim().is_empty() { "{}" } else { text };
    Ok(serde_yaml::from_str(text)?)
}

pub fn write_yaml<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_yaml::to_string(data)?)?;
    Ok(())
}

pub fn load_history() -> Result<History> {
    read_yaml(&data().join("history.yaml"))
}

pub fn load_preferences() -> Result<serde_yaml::Value> {
    let p = data().join("preferences.yaml");
    if p.exists() {
        read_yaml(&p)
    } else {
        Ok(serde_yaml::Value::Mapping(Default::default()))
    }
}

pub fn layout_from(prefs: &serde_yaml::Value) -> Result<Layout> {
    let layout = prefs.get("layout").context("preferences.yaml has no `layout`")?;
    Ok(serde_yaml::from_value(layout.clone())?)
}

pub fn load_layout() -> Result<Layout> {
    layout_from(&load_preferences()?)
}

pub fn load_resume(path: &Path) -> Result<Resume> {
    read_yaml(path)
}

pub fn save_resume(resume: &Resume, path: &Path) -> Result<()> {
    write_yaml(path, resume)
}

pub fn file_sha(path: &Path) -> Result<String> {
    let digest = Sha256::digest(std::fs::read(path)?);
    Ok(digest.iter().take(6).map(|b| format!("{b:02x}")).collect())
}

/// Per-user state outside the data folder (the window profile, Tectonic).
pub fn state_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default()).join("ResumeCopilot")
}
