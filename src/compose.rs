//! Turn the writer's selection into a resume, checking every bullet against the history.
//!
//! The writer chooses entries and writes bullets; this module decides what actually
//! lands. Bullets that fail evidence checks are dropped and reported. Layout limits
//! are enforced here rather than trusted to the model.

use crate::models::{Bullet, ComposeOutput, Entry, History, HistoryEntry, Layout, Resume, Section, SectionKind, SkillGroup};
use crate::validate::{check_evidence, check_text, has_errors, skill_supported, EvidenceContext, Issue};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Kept,
    Dropped,
}

#[derive(Debug, Clone)]
pub struct BulletResult {
    pub text: String,
    pub evidence: Vec<String>,
    pub status: Outcome,
    pub issues: Vec<Issue>,
}

impl BulletResult {
    fn new(text: String, evidence: Vec<String>) -> Self {
        BulletResult { text, evidence, status: Outcome::Kept, issues: vec![] }
    }
    pub fn kept(&self) -> bool {
        self.status == Outcome::Kept
    }
}

#[derive(Debug, Clone)]
pub struct EntryResult {
    pub section_id: String,
    pub entry_id: String,
    pub heading: String,
    pub reason: String,
    pub status: Outcome,
    pub issues: Vec<Issue>,
    pub bullets: Vec<BulletResult>,
}

#[derive(Debug, Clone)]
pub struct SkillResult {
    pub label: String,
    pub kept: Vec<String>,
    pub dropped: Vec<String>,
}

pub struct Composition {
    pub resume: Resume,
    pub entries: Vec<EntryResult>,
    pub skills: Vec<SkillResult>,
    /// Usable entries the writer didn't pick.
    pub left_out: Vec<HistoryEntry>,
    pub layout_issues: Vec<Issue>,
}

impl Composition {
    pub fn all_bullets(&self) -> impl Iterator<Item = &BulletResult> {
        self.entries.iter().flat_map(|e| e.bullets.iter())
    }
}

/// Fallback for always-included entries the writer skipped: your approved wording.
fn approved_bullets(entry: &HistoryEntry, limit: usize) -> Vec<BulletResult> {
    entry
        .facts
        .iter()
        .filter(|f| f.verified())
        .filter_map(|f| f.bullet.as_ref().map(|b| BulletResult::new(b.clone(), vec![f.id.clone()])))
        .take(limit)
        .collect()
}

fn render_entry(entry: &HistoryEntry, bullets: &[&BulletResult]) -> Entry {
    Entry {
        id: entry.id.clone(),
        heading: entry.heading.clone(),
        subheading: entry.subheading.clone(),
        location: entry.location.clone(),
        dates: entry.dates.clone(),
        tech: entry.tech.clone(),
        bullets: bullets
            .iter()
            .enumerate()
            .map(|(i, b)| Bullet { id: format!("{}-b{}", entry.id, i + 1), text: b.text.clone(), evidence: b.evidence.clone() })
            .collect(),
    }
}

pub fn compose(history: &History, layout: &Layout, out: &ComposeOutput, ctx: &EvidenceContext, resume_id: &str) -> Composition {
    let mut results: Vec<EntryResult> = Vec::new();
    let mut layout_issues: Vec<Issue> = Vec::new();
    let mut sections: Vec<Section> = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    let proposed: HashMap<&str, &crate::models::SectionOut> = out.sections.iter().map(|s| (s.section_id.as_str(), s)).collect();

    let entry_sections: HashSet<&str> =
        layout.sections.iter().filter(|s| s.kind == SectionKind::Entries).map(|s| s.id.as_str()).collect();
    let mut unknown: Vec<&&str> = proposed.keys().filter(|k| !entry_sections.contains(**k)).collect();
    unknown.sort();
    for u in unknown {
        layout_issues.push(Issue::error(format!("Writer used unknown section '{u}'; ignored.")));
    }

    for sl in &layout.sections {
        if sl.kind == SectionKind::Skills {
            continue;
        }
        let mut section = Section { id: sl.id.clone(), title: sl.title.clone(), kind: SectionKind::Entries, entries: vec![], groups: vec![] };
        let picks = proposed.get(sl.id.as_str()).map(|s| s.entries.clone()).unwrap_or_default();

        for pick in &picks {
            let entry = history.entry(&pick.entry_id);
            let mut res = EntryResult {
                section_id: sl.id.clone(),
                entry_id: pick.entry_id.clone(),
                heading: entry.map(|e| e.heading.clone()).unwrap_or_else(|| pick.entry_id.clone()),
                reason: pick.reason.clone(),
                status: Outcome::Kept,
                issues: vec![],
                bullets: vec![],
            };
            match entry {
                None => res.issues.push(Issue::error(format!("No entry '{}' in history.", pick.entry_id))),
                Some(e) if !sl.kinds.contains(&e.kind) => {
                    res.issues.push(Issue::error(format!("'{}' entries don't belong in {}.", e.kind, sl.title)))
                }
                Some(e) if used.contains(&e.id) => res.issues.push(Issue::error("Already used in another section.")),
                Some(_) if !sl.include_all && sl.max_entries.is_some_and(|m| section.entries.len() >= m) => res.issues.push(
                    Issue::error(format!("Over the limit of {} entries for {}.", sl.max_entries.unwrap(), sl.title)),
                ),
                _ => {}
            }
            if has_errors(&res.issues) {
                res.status = Outcome::Dropped;
                results.push(res);
                continue;
            }
            let entry = entry.unwrap();

            for b in &pick.bullets {
                let mut br = BulletResult::new(b.text.clone(), b.evidence.clone());
                br.issues.extend(check_evidence(&b.evidence, ctx, &entry.id));
                br.issues.extend(check_text(&b.text, &b.evidence, ctx));
                let kept_so_far = res.bullets.iter().filter(|x| x.kept()).count();
                if !has_errors(&br.issues) && kept_so_far >= sl.max_bullets {
                    br.issues.push(Issue::error(format!("Over the limit of {} bullets per entry.", sl.max_bullets)));
                }
                if has_errors(&br.issues) {
                    br.status = Outcome::Dropped;
                }
                res.bullets.push(br);
            }

            let kept: Vec<&BulletResult> = res.bullets.iter().filter(|b| b.kept()).collect();
            if kept.is_empty() && !sl.include_all {
                res.status = Outcome::Dropped;
                res.issues.push(Issue::error("No bullets survived the evidence checks."));
                results.push(res);
                continue;
            }
            used.insert(entry.id.clone());
            section.entries.push(render_entry(entry, &kept));
            results.push(res);
        }

        if sl.include_all {
            // Add anything the writer forgot, using approved wording.
            for entry in &history.entries {
                if sl.kinds.contains(&entry.kind) && !used.contains(&entry.id) {
                    let res = EntryResult {
                        section_id: sl.id.clone(),
                        entry_id: entry.id.clone(),
                        heading: entry.heading.clone(),
                        reason: "Always included (added automatically).".into(),
                        status: Outcome::Kept,
                        issues: vec![],
                        bullets: approved_bullets(entry, sl.max_bullets),
                    };
                    used.insert(entry.id.clone());
                    section.entries.push(render_entry(entry, &res.bullets.iter().collect::<Vec<_>>()));
                    results.push(res);
                }
            }
        }
        sections.push(section);
    }

    let mut skill_results = Vec::new();
    if let Some(sk) = layout.sections.iter().find(|s| s.kind == SectionKind::Skills) {
        let mut groups = Vec::new();
        for (i, g) in out.skills.iter().enumerate() {
            let (kept, dropped): (Vec<String>, Vec<String>) = g.items.iter().cloned().partition(|x| skill_supported(x, ctx));
            if !kept.is_empty() && groups.len() < sk.max_groups {
                groups.push(SkillGroup { id: format!("skills-{}", i + 1), label: g.label.clone(), items: kept.clone() });
            }
            skill_results.push(SkillResult { label: g.label.clone(), kept, dropped });
        }
        if out.skills.len() > sk.max_groups {
            layout_issues.push(Issue::warning(format!(
                "Writer proposed {} skill groups; kept the first {}.",
                out.skills.len(),
                sk.max_groups
            )));
        }
        sections.push(Section { id: sk.id.clone(), title: sk.title.clone(), kind: SectionKind::Skills, entries: vec![], groups });
    }

    // Keep the layout's section order.
    let order: HashMap<&str, usize> = layout.sections.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
    sections.sort_by_key(|s| order[s.id.as_str()]);
    let usable: HashSet<&str> = layout.sections.iter().flat_map(|s| s.kinds.iter().map(String::as_str)).collect();
    let left_out = history
        .entries
        .iter()
        .filter(|e| usable.contains(e.kind.as_str()) && !used.contains(&e.id) && e.facts.iter().any(|f| f.verified()))
        .cloned()
        .collect();
    let resume = Resume { id: resume_id.to_string(), header: history.profile.clone(), sections };
    Composition { resume, entries: results, skills: skill_results, left_out, layout_issues }
}
