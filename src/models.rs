//! Data models: your history, the page layout, the rendered resume, and the writer's output.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---------------------------------------------------------------- history
// history.yaml is the overview of everything you've done. It is broader than any
// one resume; the writer picks what's relevant for each job.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Verified,
    #[default]
    Unverified,
}

/// One claim you can defend in an interview.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub id: String,
    pub claim: String,
    #[serde(default)]
    pub tech: Vec<String>,
    /// Exact metric strings; bullets may only use numbers found here.
    #[serde(default)]
    pub metrics: Vec<String>,
    /// Longer context the writer may draw on (scope, how, why).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// Your approved wording, reused when it fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bullet: Option<String>,
    /// Where the proof lives; never sent to a model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl Fact {
    pub fn verified(&self) -> bool {
        self.status == Status::Verified
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    #[serde(default)]
    pub contacts: Vec<Contact>,
}

/// A job, research position, project, degree... with the facts that belong to it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    /// Matched against the layout sections' `kinds`.
    pub kind: String,
    pub heading: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subheading: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<String>,
    /// e.g. a project's "Python, FastAPI, Redis" line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tech: Option<String>,
    #[serde(default)]
    pub facts: Vec<Fact>,
}

impl HistoryEntry {
    pub fn context(&self) -> String {
        [Some(&self.heading), self.subheading.as_ref(), self.tech.as_ref()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct History {
    pub profile: Header,
    pub entries: Vec<HistoryEntry>,
    /// Skills not tied to one entry (coursework, self-taught...).
    #[serde(default)]
    pub skills: Vec<Fact>,
}

/// A fact and the entry it belongs to (None for a standalone skill).
pub type FactIndex = HashMap<String, (Fact, Option<HistoryEntry>)>;

impl History {
    pub fn fact_index(&self) -> FactIndex {
        let mut idx = FactIndex::new();
        for e in &self.entries {
            for f in &e.facts {
                idx.insert(f.id.clone(), (f.clone(), Some(e.clone())));
            }
        }
        for f in &self.skills {
            idx.insert(f.id.clone(), (f.clone(), None));
        }
        idx
    }

    pub fn entry(&self, id: &str) -> Option<&HistoryEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn all_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.entries.iter().map(|e| e.id.clone()).collect();
        ids.extend(self.entries.iter().flat_map(|e| e.facts.iter().map(|f| f.id.clone())));
        ids.extend(self.skills.iter().map(|f| f.id.clone()));
        ids
    }
}

/// All text a bullet citing this fact may legitimately draw from.
pub fn evidence_text(fact: &Fact, entry: Option<&HistoryEntry>) -> String {
    let mut parts: Vec<String> = vec![
        fact.claim.clone(),
        fact.details.clone().unwrap_or_default(),
        fact.bullet.clone().unwrap_or_default(),
    ];
    parts.extend(fact.tech.iter().cloned());
    parts.extend(fact.metrics.iter().cloned());
    parts.extend(fact.tags.iter().cloned());
    if let Some(e) = entry {
        parts.push(e.context());
    }
    parts.join(" ")
}

// ---------------------------------------------------------------- layout

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SectionKind {
    #[default]
    Entries,
    Skills,
}

fn three() -> usize {
    3
}
fn one() -> usize {
    1
}
fn two_hundred() -> usize {
    200
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionLayout {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub kind: SectionKind,
    /// Which history entry kinds may go here.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// e.g. education: every matching entry, always.
    #[serde(default)]
    pub include_all: bool,
    #[serde(default)]
    pub max_entries: Option<usize>,
    #[serde(default = "three")]
    pub max_bullets: usize,
    /// For skills sections.
    #[serde(default = "three")]
    pub max_groups: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layout {
    #[serde(default = "one")]
    pub max_pages: usize,
    #[serde(default = "two_hundred")]
    pub max_bullet_chars: usize,
    pub sections: Vec<SectionLayout>,
}

impl Layout {
    pub fn section(&self, id: &str) -> Option<&SectionLayout> {
        self.sections.iter().find(|s| s.id == id)
    }
}

// ---------------------------------------------------------------- rendered resume
// What the template renders. Tailoring produces one of these per application,
// saved as resume.yaml so you can hand-edit and re-render it.

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bullet {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub heading: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subheading: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tech: Option<String>,
    #[serde(default)]
    pub bullets: Vec<Bullet>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillGroup {
    pub id: String,
    pub label: String,
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Section {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub kind: SectionKind,
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub groups: Vec<SkillGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Resume {
    pub id: String,
    pub header: Header,
    pub sections: Vec<Section>,
}

impl Resume {
    pub fn bullets(&self) -> impl Iterator<Item = &Bullet> {
        self.sections.iter().flat_map(|s| s.entries.iter().flat_map(|e| e.bullets.iter()))
    }
}

// ---------------------------------------------------------------- writer output
// Strict structured-output schemas need every field present and no defaults.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Importance {
    Essential,
    Preferred,
}

impl Importance {
    pub fn as_str(&self) -> &'static str {
        match self {
            Importance::Essential => "essential",
            Importance::Preferred => "preferred",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Requirement {
    pub text: String,
    pub importance: Importance,
    /// Fact ids; empty means a gap you don't cover.
    pub supported_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulletOut {
    pub text: String,
    /// Fact ids, all from this entry.
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryOut {
    pub entry_id: String,
    /// Why this experience was chosen for this job.
    pub reason: String,
    pub bullets: Vec<BulletOut>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionOut {
    pub section_id: String,
    /// In display order.
    pub entries: Vec<EntryOut>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillGroupOut {
    pub label: String,
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposeOutput {
    pub requirements: Vec<Requirement>,
    pub sections: Vec<SectionOut>,
    pub skills: Vec<SkillGroupOut>,
    pub notes: String,
}

impl ComposeOutput {
    pub fn gaps(&self) -> Vec<String> {
        self.requirements.iter().filter(|q| q.supported_by.is_empty()).map(|q| q.text.clone()).collect()
    }

    /// Accept a reply even if it is wrapped in a code fence or has prose around it.
    pub fn from_reply(text: &str) -> anyhow::Result<Self> {
        Ok(serde_json::from_str(json_object(text)?)?)
    }
}

/// The outermost `{...}` in a reply that may have prose or a code fence around it.
pub fn json_object(text: &str) -> anyhow::Result<&str> {
    let text = text.trim();
    match (text.find('{'), text.rfind('}')) {
        (Some(s), Some(e)) if e > s => Ok(&text[s..=e]),
        _ => anyhow::bail!("No JSON object found in the reply."),
    }
}
