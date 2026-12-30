//! Deterministic evidence checks. These outrank any model's judgment.
//!
//! Errors drop the bullet (or skill); warnings keep it but flag it for you.
//! - error:   cited fact missing or unverified; fact from a different experience;
//!            number not found in the cited facts; a known technology the cited facts
//!            don't mention; a job-posting term the writer itself listed as a gap.
//! - warning: another job-posting term not found in the cited facts (heuristic); bullet too long.

use crate::models::{evidence_text, FactIndex, History};
use crate::spotlight::copied_phrase;
use regex::Regex;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn icon(&self) -> &'static str {
        match self {
            Severity::Error => "❌",
            Severity::Warning => "⚠️",
            Severity::Info => "ℹ️",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    pub severity: Severity,
    pub message: String,
}

impl Issue {
    pub fn error(message: impl Into<String>) -> Self {
        Issue { severity: Severity::Error, message: message.into() }
    }
    pub fn warning(message: impl Into<String>) -> Self {
        Issue { severity: Severity::Warning, message: message.into() }
    }
}

pub fn has_errors(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.severity == Severity::Error)
}

static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+(?:[.,]\d+)*").unwrap());
static TERM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z][A-Za-z0-9+#./\-]*[A-Za-z0-9+#]|[A-Za-z]").unwrap());
const SENTENCE_START: &str = ".!?:;\n•*-–—(\"'";
const COMMON_CAPS: &[&str] = &["I", "A", "US", "USA", "OR", "AND", "EEO", "PTO", "TBD", "BS", "MS", "PhD", "BA", "N/A", "LLC", "Inc", "Ltd"];

pub fn numbers_in(text: &str) -> HashSet<String> {
    NUM.find_iter(text).map(|m| m.as_str().replace(',', "").trim_end_matches('.').to_string()).collect()
}

fn chars_eq(a: char, b: char, case_sensitive: bool) -> bool {
    a == b || (!case_sensitive && a.to_lowercase().eq(b.to_lowercase()))
}

/// `term` appears in `text` as a whole word: no letter or digit right before it, and no
/// letter, digit, + or # right after it (so "C" doesn't match inside "C++").
pub fn has_term(term: &str, text: &str, case_sensitive: bool) -> bool {
    let t: Vec<char> = term.chars().collect();
    let s: Vec<char> = text.chars().collect();
    if t.is_empty() || t.len() > s.len() {
        return false;
    }
    (0..=s.len() - t.len()).any(|i| {
        let before_ok = i == 0 || !s[i - 1].is_ascii_alphanumeric();
        let end = i + t.len();
        let after_ok = end == s.len() || !(s[end].is_ascii_alphanumeric() || s[end] == '+' || s[end] == '#');
        before_ok && after_ok && s[i..end].iter().zip(&t).all(|(a, b)| chars_eq(*a, *b, case_sensitive))
    })
}

/// Technology-looking terms from the posting: acronyms, CamelCase, C++/Node.js style
/// tokens, and capitalized words that are not just starting a sentence.
pub fn job_terms(job_text: &str) -> HashSet<String> {
    let mut terms = HashSet::new();
    for m in TERM.find_iter(job_text) {
        let tok = m.as_str().trim_end_matches('.');
        if tok.chars().count() < 2 || COMMON_CAPS.contains(&tok) {
            continue;
        }
        let rest: String = tok.chars().skip(1).collect();
        let first = tok.chars().next().unwrap();
        let techy = tok.chars().any(|c| c.is_ascii_digit())
            || tok.contains('+')
            || tok.contains('#')
            || (rest.chars().any(|c| c.is_uppercase()) && tok.chars().any(|c| c.is_alphabetic()))
            || (rest.contains('.') && first.is_alphabetic());
        if techy {
            terms.insert(tok.to_string());
            continue;
        }
        if first.is_uppercase() {
            let before = job_text[..m.start()].trim_end_matches([' ', '\t']);
            if let Some(last) = before.chars().last() {
                if !SENTENCE_START.contains(last) {
                    terms.insert(tok.to_string());
                }
            }
        }
    }
    terms
}

pub struct EvidenceContext {
    pub facts: FactIndex,
    /// Every technology named anywhere in the history.
    pub known_tech: HashSet<String>,
    pub posting_terms: HashSet<String>,
    pub max_chars: usize,
    /// Requirements the writer itself said are unsupported.
    pub gap_text: String,
    /// Spotlight reference resumes (copy guard).
    pub ref_shingles: HashSet<String>,
    /// Bullets the writer rewrote after Claude's review. They skip the evidence checks, so the
    /// revision step stays fast; the review report marks each one as not fact-checked.
    pub unchecked: HashSet<String>,
}

pub fn build_context(history: &History, job_text: &str, max_chars: usize, gaps: &[String], ref_shingles: HashSet<String>) -> EvidenceContext {
    let facts = history.fact_index();
    let mut known: HashSet<String> = facts.values().flat_map(|(f, _)| f.tech.iter().cloned()).collect();
    for e in &history.entries {
        if let Some(tech) = &e.tech {
            known.extend(tech.split(',').map(str::trim).filter(|t| !t.is_empty()).map(String::from));
        }
    }
    EvidenceContext { facts, known_tech: known, posting_terms: job_terms(job_text), max_chars, gap_text: gaps.join(" "), ref_shingles, unchecked: HashSet::new() }
}

pub fn check_evidence(ids: &[String], ctx: &EvidenceContext, entry_id: &str) -> Vec<Issue> {
    let mut issues = Vec::new();
    if ids.is_empty() {
        issues.push(Issue::error("No evidence cited."));
    }
    for fid in ids {
        let Some((fact, owner)) = ctx.facts.get(fid) else {
            issues.push(Issue::error(format!("Cites unknown fact '{fid}'.")));
            continue;
        };
        if !fact.verified() {
            issues.push(Issue::error(format!("Cites unverified fact '{fid}' -- verify it in history.yaml first.")));
        }
        if let Some(owner) = owner {
            if owner.id != entry_id {
                issues.push(Issue::error(format!("Cites '{fid}', which belongs to '{}', not this entry.", owner.id)));
            }
        }
    }
    issues
}

/// Is every number and technology in `text` backed by the cited facts?
pub fn check_text(text: &str, evidence_ids: &[String], ctx: &EvidenceContext) -> Vec<Issue> {
    let mut issues = Vec::new();
    let plain = text.replace("**", "");
    let source = evidence_ids
        .iter()
        .filter_map(|f| ctx.facts.get(f))
        .map(|(f, e)| evidence_text(f, e.as_ref()))
        .collect::<Vec<_>>()
        .join(" ");

    let have = numbers_in(&source);
    let mut missing: Vec<String> = numbers_in(&plain).into_iter().filter(|n| !have.contains(n)).collect();
    missing.sort();
    if !missing.is_empty() {
        issues.push(Issue::error(format!("Number(s) not in the cited facts: {}.", missing.join(", "))));
    }

    if let Some(copied) = copied_phrase(&plain, &ctx.ref_shingles, &source) {
        issues.push(Issue::error(format!("Copies a reference resume (\"{copied}\"). Write it in your own words.")));
    }

    let mut flagged: HashSet<String> = HashSet::new();
    let mut known: Vec<&String> = ctx.known_tech.iter().collect();
    known.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then(a.cmp(b)));
    for term in known {
        // Case-sensitive in the new text so "Go"/"Data" don't match ordinary words.
        if has_term(term, &plain, true) && !has_term(term, &source, false) {
            flagged.insert(term.to_lowercase());
            issues.push(Issue::error(format!("Mentions '{term}', which the cited facts don't support.")));
        }
    }
    let mut posting: Vec<&String> = ctx.posting_terms.iter().collect();
    posting.sort();
    for term in posting {
        if flagged.contains(&term.to_lowercase()) {
            continue;
        }
        if !(has_term(term, &plain, true) && !has_term(term, &source, false)) {
            continue;
        }
        if has_term(term, &ctx.gap_text, false) {
            issues.push(Issue::error(format!("Uses '{term}', which the writer itself listed as a gap.")));
        } else {
            issues.push(Issue::warning(format!(
                "Uses job-posting term '{term}' that isn't in the cited facts -- confirm it's accurate."
            )));
        }
    }

    let len = plain.chars().count();
    if len > ctx.max_chars {
        issues.push(Issue::warning(format!("Bullet is {len} characters (limit {}).", ctx.max_chars)));
    }
    issues
}

pub fn skill_supported(item: &str, ctx: &EvidenceContext) -> bool {
    ctx.facts.values().any(|(fact, entry)| {
        fact.verified()
            && (fact.tech.iter().any(|t| t.to_lowercase() == item.to_lowercase())
                || has_term(item, &fact.claim, false)
                || entry.as_ref().and_then(|e| e.tech.as_ref()).is_some_and(|t| has_term(item, t, false)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_words_only() {
        assert!(has_term("C++", "I write C++ daily", true));
        assert!(!has_term("C", "I write C++ daily", true));
        assert!(has_term("go", "Go and Rust", false));
        assert!(!has_term("Go", "going", true));
        assert!(has_term("Node.js", "uses Node.js.", true));
    }

    #[test]
    fn numbers() {
        let n = numbers_in("Cut 1,200 rows by 40%. Version 3.5.");
        assert!(n.contains("1200") && n.contains("40") && n.contains("3.5"));
    }
}
