//! Pick which parts of your history the writer gets to see.
//!
//! Deliberately simple: keyword overlap with the job description, scored per entry.
//! With a modest history everything verified is sent (ranked, most relevant first);
//! trimming only kicks in as the history grows.

use crate::models::{Fact, History, HistoryEntry, Layout};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9][a-z0-9+#.\-]*[a-z0-9+#]|[a-z0-9]").unwrap());
static STOP: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "a an and are as at be by for from has have in is it of on or our the to we will with you your \
     this that their they who what work working team role experience ability strong skills including using \
     years year plus etc"
        .split_whitespace()
        .collect()
});

pub fn tokens(text: &str) -> HashSet<String> {
    let lower = text.to_lowercase();
    WORD.find_iter(&lower)
        .map(|m| m.as_str())
        .filter(|t| t.chars().count() > 1 && !STOP.contains(t))
        .map(String::from)
        .collect()
}

pub fn fact_score(fact: &Fact, job: &HashSet<String>) -> f64 {
    let text = format!("{} {}", fact.claim, fact.details.as_deref().unwrap_or(""));
    let mut s = tokens(&text).intersection(job).count();
    let tech: HashSet<String> = fact.tech.iter().map(|t| t.to_lowercase()).collect();
    s += 3 * tech.iter().filter(|t| job.contains(*t)).count();
    let tags: HashSet<String> = fact.tags.iter().map(|t| t.to_lowercase().replace('-', " ")).collect();
    s += 2 * tags.iter().filter(|t| job.contains(*t)).count();
    s as f64
}

/// A copy of the entry holding only its verified facts.
pub fn verified(entry: &HistoryEntry) -> HistoryEntry {
    let mut e = entry.clone();
    e.facts.retain(|f| f.verified());
    e
}

/// Verified entries, best match first. Entries in `include_all` sections are always kept.
pub fn select_history(history: &History, layout: &Layout, job_text: &str) -> Vec<(HistoryEntry, f64)> {
    select_history_max(history, layout, job_text, 25)
}

pub fn select_history_max(history: &History, layout: &Layout, job_text: &str, max_entries: usize) -> Vec<(HistoryEntry, f64)> {
    let job = tokens(job_text);
    let pinned_kinds: HashSet<&str> =
        layout.sections.iter().filter(|s| s.include_all).flat_map(|s| s.kinds.iter().map(String::as_str)).collect();
    let usable_kinds: HashSet<&str> = layout.sections.iter().flat_map(|s| s.kinds.iter().map(String::as_str)).collect();
    let mut ranked: Vec<(HistoryEntry, f64)> = Vec::new();
    for e in &history.entries {
        let v = verified(e);
        if !usable_kinds.contains(e.kind.as_str()) || (v.facts.is_empty() && !pinned_kinds.contains(e.kind.as_str())) {
            continue;
        }
        let score = v.facts.iter().map(|f| fact_score(f, &job)).sum();
        ranked.push((v, score));
    }
    // Stable sort, highest score first (ties keep history order, as in Python's sort).
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let (pinned, rest): (Vec<_>, Vec<_>) = ranked.into_iter().partition(|(e, _)| pinned_kinds.contains(e.kind.as_str()));
    let room = max_entries.saturating_sub(pinned.len());
    pinned.into_iter().chain(rest.into_iter().take(room)).collect()
}

pub fn verified_skills(history: &History) -> Vec<Fact> {
    history.skills.iter().filter(|f| f.verified()).cloned().collect()
}
