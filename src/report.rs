//! The human-readable review: what was chosen, why, on what evidence, and what's flagged.

use crate::compose::{BulletResult, Composition};
use crate::models::{ComposeOutput, FactIndex};
use crate::render::CompileResult;

fn bullet_lines(b: &BulletResult, facts: &FactIndex) -> Vec<String> {
    let mark = if b.kept() { "" } else { "~~" };
    let mut lines = vec![format!("- {mark}{}{mark}  ", b.text)];
    let cites: Vec<String> = b
        .evidence
        .iter()
        .map(|fid| match facts.get(fid) {
            Some((f, _)) => {
                let short: String = f.claim.chars().take(80).collect();
                let more = if f.claim.chars().count() > 80 { "…" } else { "" };
                format!("`{fid}` ({short}{more})")
            }
            None => format!("`{fid}`"),
        })
        .collect();
    if !cites.is_empty() {
        lines.push(format!("  evidence: {}  ", cites.join("; ")));
    }
    lines.extend(b.issues.iter().map(|i| format!("  {} {}  ", i.severity.icon(), i.message)));
    lines
}

pub fn build_report(title: &str, out: &ComposeOutput, comp: &Composition, facts: &FactIndex, compiled: Option<&CompileResult>) -> String {
    let kept_entries = comp.entries.iter().filter(|e| e.status == crate::compose::Outcome::Kept).count();
    let all: Vec<&BulletResult> = comp.all_bullets().collect();
    let dropped = all.iter().filter(|b| !b.kept()).count();
    let flagged = all.iter().filter(|b| b.kept() && !b.issues.is_empty()).count();
    let gaps = out.requirements.iter().filter(|q| q.supported_by.is_empty()).count();

    let mut lines = vec![
        format!("# {title}"),
        String::new(),
        format!("Entries chosen: **{kept_entries}**  "),
        format!("Bullets: **{} kept** ({flagged} flagged), **{dropped} dropped**  ", all.len() - dropped),
        format!("Requirement gaps: **{gaps}**"),
        String::new(),
    ];
    if let Some(c) = compiled {
        let pdf = match &c.pdf_path {
            Some(p) => format!(
                "`{}`, {} page(s)",
                p.file_name().unwrap_or_default().to_string_lossy(),
                c.pages.map(|n| n.to_string()).unwrap_or_else(|| "?".into())
            ),
            None => "not built".into(),
        };
        lines.push(format!("PDF: {pdf}"));
        lines.push(String::new());
        lines.extend(c.problems.iter().map(|p| format!("- ⚠️ {p}")));
        if !c.problems.is_empty() {
            lines.push(String::new());
        }
    }
    for i in &comp.layout_issues {
        lines.push(format!("{} {}  ", i.severity.icon(), i.message));
    }

    lines.extend(["## Requirements".into(), String::new(), "| Requirement | Type | Supported by |".into(), "| --- | --- | --- |".into()]);
    for q in &out.requirements {
        let unknown: Vec<&String> = q.supported_by.iter().filter(|f| !facts.contains_key(*f)).collect();
        let mut support = q.supported_by.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ");
        if support.is_empty() {
            support = "**gap**".into();
        }
        if !unknown.is_empty() {
            support += &format!(" ⚠️ unknown: {}", unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
        }
        lines.push(format!("| {} | {} | {} |", q.text.replace('|', "/"), q.importance.as_str(), support));
    }
    lines.push(String::new());

    lines.extend([
        "## The resume, section by section".into(),
        String::new(),
        "Struck-through bullets failed the evidence checks and are **not** in the resume.".into(),
        String::new(),
    ]);
    let mut current: Option<&str> = None;
    for e in &comp.entries {
        if current != Some(e.section_id.as_str()) {
            current = Some(e.section_id.as_str());
            lines.push(format!("### {}", e.section_id));
            lines.push(String::new());
        }
        let status = if e.status == crate::compose::Outcome::Kept { "" } else { " — **dropped**" };
        lines.push(format!("**{}** (`{}`){status}  ", e.heading, e.entry_id));
        lines.push(format!("Why: {}  ", e.reason));
        lines.extend(e.issues.iter().map(|i| format!("{} {}  ", i.severity.icon(), i.message)));
        for b in &e.bullets {
            lines.extend(bullet_lines(b, facts));
        }
        lines.push(String::new());
    }

    if !comp.skills.is_empty() {
        lines.extend(["### skills".into(), String::new()]);
        for s in &comp.skills {
            let kept = if s.kept.is_empty() { "(none)".to_string() } else { s.kept.join(", ") };
            let dropped =
                if s.dropped.is_empty() { String::new() } else { format!("  \n  ❌ dropped, no verified fact: {}", s.dropped.join(", ")) };
            lines.push(format!("- **{}:** {kept}{dropped}", s.label));
        }
        lines.push(String::new());
    }

    if !comp.left_out.is_empty() {
        lines.extend(["## Left out".into(), String::new(), "Usable experiences the writer didn't pick for this job:".into(), String::new()]);
        for e in &comp.left_out {
            let sub = e.subheading.as_ref().map(|s| format!(", {s}")).unwrap_or_default();
            lines.push(format!("- {}{sub} (`{}`)", e.heading, e.id));
        }
        lines.push(String::new());
    }
    if !out.notes.trim().is_empty() {
        lines.extend(["## Writer notes".into(), String::new(), out.notes.trim().to_string(), String::new()]);
    }
    lines.extend([
        "## Next steps".into(),
        String::new(),
        "1. Read the flagged and dropped items above.".into(),
        "2. Fix anything by hand in the Edit tab (or `resume.yaml`), then rebuild the PDF.".into(),
        "3. Like a bullet? Copy it into that fact's `bullet:` in history.yaml so it gets reused.".into(),
        "4. After applying, record it with the status menu.".into(),
        String::new(),
    ]);
    lines.join("\n")
}
