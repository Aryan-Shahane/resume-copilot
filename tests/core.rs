//! The evidence checks, layout limits and sample end-to-end flow, on the committed sample data.

use copilot::compose::{compose, Outcome};
use copilot::models::*;
use copilot::render::{latex_escape, render_tex};
use copilot::retrieve::select_history;
use copilot::store;
use copilot::validate::{build_context, job_terms, EvidenceContext};
use std::collections::HashSet;

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn job() -> String {
    std::fs::read_to_string(root().join("examples/sample_job.txt")).unwrap()
}

/// Tests always run against the committed sample data, never your own.
fn env() -> (History, Layout, EvidenceContext) {
    store::set_data_dir(Some(store::sample_dir()));
    let history = store::load_history().unwrap();
    let layout = store::load_layout().unwrap();
    let ctx = build_context(&history, &job(), layout.max_bullet_chars, &["Snowflake or BigQuery".into()], HashSet::new());
    (history, layout, ctx)
}

fn one_bullet(entry_id: &str, text: &str, evidence: &[&str], section: &str) -> ComposeOutput {
    ComposeOutput {
        requirements: vec![],
        skills: vec![],
        notes: String::new(),
        sections: vec![SectionOut {
            section_id: section.into(),
            entries: vec![EntryOut {
                entry_id: entry_id.into(),
                reason: "r".into(),
                bullets: vec![BulletOut { text: text.into(), evidence: evidence.iter().map(|s| s.to_string()).collect() }],
            }],
        }],
    }
}

#[test]
fn latex_escape_blocks_injection_and_keeps_bold() {
    assert_eq!(latex_escape(r"50% & $5 \input{x}"), r"50\% \& \$5 \textbackslash{}input\{x\}");
    assert_eq!(latex_escape("cut **3x** cost"), r"cut \textbf{3x} cost");
}

#[test]
fn grounded_bullet_is_kept() {
    let (history, layout, ctx) = env();
    let out = one_bullet("northwind", "Added schema validation, cutting malformed-event incidents by 80%", &["northwind-quality"], "experience");
    let comp = compose(&history, &layout, &out, &ctx, "t");
    let res = comp.entries.iter().find(|e| e.entry_id == "northwind").unwrap();
    assert!(res.status == Outcome::Kept && res.bullets[0].status == Outcome::Kept && res.bullets[0].issues.is_empty());
}

#[test]
fn unsupported_bullets_are_dropped() {
    let (history, layout, ctx) = env();
    let cases: &[(&str, &str, &[&str], &str)] = &[
        ("citybikes", "Processed 40M rows in under 10 minutes", &["citybikes-etl"], "Number"),
        ("northwind", "Deployed it on Kubernetes", &["skill-kubernetes"], "unverified"),
        ("northwind", "Built pipelines", &[], "No evidence"),
        ("northwind", "Built pipelines", &["made-up-fact"], "unknown fact"),
        ("northwind", "Orchestrated backfills with Airflow", &["citybikes-etl"], "belongs to 'citybikes'"),
        ("northwind", "Served PyTorch models from the Kafka consumer", &["northwind-ingest"], "PyTorch"),
        ("northwind", "Fed BigQuery dashboards from Kafka", &["northwind-ingest"], "gap"),
    ];
    for (entry, text, evidence, expect) in cases {
        let section = if *entry == "citybikes" { "projects" } else { "experience" };
        let comp = compose(&history, &layout, &one_bullet(entry, text, evidence, section), &ctx, "t");
        let res = comp.entries.iter().find(|e| e.entry_id == *entry).unwrap();
        let b = &res.bullets[0];
        let msgs: Vec<&str> = b.issues.iter().map(|i| i.message.as_str()).collect();
        assert!(b.status == Outcome::Dropped && res.status == Outcome::Dropped, "{text}: {msgs:?}");
        assert!(msgs.iter().any(|m| m.contains(expect)), "{text}: expected '{expect}' in {msgs:?}");
    }
}

#[test]
fn entry_in_wrong_section_is_dropped() {
    let (history, layout, ctx) = env();
    let comp = compose(&history, &layout, &one_bullet("citybikes", "Built a pipeline", &["citybikes-etl"], "experience"), &ctx, "t");
    assert_eq!(comp.entries.iter().find(|e| e.entry_id == "citybikes").unwrap().status, Outcome::Dropped);
}

#[test]
fn section_sizes_are_recommendations_and_trimming_takes_the_longest_entry_first() {
    let (history, layout, ctx) = env();
    let b = BulletOut { text: "Built a Python Kafka consumer ingesting 2M events/day into PostgreSQL".into(), evidence: vec!["northwind-ingest".into()] };
    let out = ComposeOutput {
        requirements: vec![],
        skills: vec![],
        notes: String::new(),
        sections: vec![SectionOut {
            section_id: "experience".into(),
            entries: vec![EntryOut { entry_id: "northwind".into(), reason: "r".into(), bullets: vec![b; 5] }],
        }],
    };
    let comp = compose(&history, &layout, &out, &ctx, "t");
    let exp = |r: &copilot::models::Resume| r.sections.iter().find(|s| s.id == "experience").unwrap().entries[0].bullets.len();
    // More bullets than recommended are kept: the page, not the slot, is the limit.
    assert_eq!(exp(&comp.resume), 5);
    assert!(layout.section("experience").unwrap().max_bullets < 5);
    // Trimming to fit takes the last bullet of the longest entry and leaves education alone.
    let mut resume = comp.resume.clone();
    let edu_before = resume.sections.iter().find(|s| s.id == "education").unwrap().entries.len();
    let cut = copilot::service::trim_one(&mut resume, &layout).unwrap();
    assert!(cut.contains("Kafka consumer"), "{cut}");
    assert_eq!(exp(&resume), 4);
    assert_eq!(resume.sections.iter().find(|s| s.id == "education").unwrap().entries.len(), edu_before);
}

#[test]
fn education_is_always_included_and_skills_are_checked() {
    let (history, layout, ctx) = env();
    let out = ComposeOutput {
        requirements: vec![],
        sections: vec![],
        notes: String::new(),
        skills: vec![SkillGroupOut { label: "Data".into(), items: vec!["Kafka".into(), "dbt".into()] }],
    };
    let comp = compose(&history, &layout, &out, &ctx, "t");
    let edu = comp.resume.sections.iter().find(|s| s.id == "education").unwrap();
    assert_eq!(edu.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["state-university"]);
    assert!(!edu.entries[0].bullets.is_empty());
    let skills = comp.resume.sections.iter().find(|s| s.id == "skills").unwrap();
    assert_eq!(skills.groups[0].items, ["Kafka"]);
    assert_eq!(comp.skills[0].dropped, ["dbt"]);
}

#[test]
fn selection_ranks_relevant_entries_and_hides_unverified() {
    let (history, layout, _) = env();
    let selected = select_history(&history, &layout, &job());
    let ranked: Vec<&str> = selected.iter().map(|(e, _)| e.id.as_str()).collect();
    assert_eq!(ranked[0], "state-university"); // include_all entries come first
    let pos = |id: &str| ranked.iter().position(|r| *r == id).unwrap();
    assert!(pos("northwind") < pos("cs-ta"));
    assert!(selected.iter().all(|(e, _)| e.facts.iter().all(|f| f.verified())));
}

#[test]
fn archive_entries_are_never_used() {
    let (history, layout, _) = env();
    let mut archived = history.clone();
    archived.entries[0].kind = "archive".into(); // state-university
    assert!(!select_history(&archived, &layout, &job()).iter().any(|(e, _)| e.id == "state-university"));
    let empty = ComposeOutput { requirements: vec![], sections: vec![], skills: vec![], notes: String::new() };
    let comp = compose(&archived, &layout, &empty, &build_context(&archived, &job(), 200, &[], HashSet::new()), "t");
    assert!(comp.resume.sections.iter().find(|s| s.id == "education").unwrap().entries.is_empty());
    assert!(!comp.left_out.iter().any(|e| e.id == "state-university"));
}

#[test]
fn job_terms_skip_sentence_starts() {
    let terms = job_terms("Build pipelines with Spark and Kafka. Write code in C++ and Node.js on AWS.");
    for t in ["Spark", "Kafka", "C++", "Node.js", "AWS"] {
        assert!(terms.contains(t), "{t} missing from {terms:?}");
    }
    assert!(!terms.contains("Build") && !terms.contains("Write"));
}

#[test]
fn sample_reply_end_to_end() {
    let (history, layout, _) = env();
    let out = ComposeOutput::from_reply(&std::fs::read_to_string(root().join("examples/sample_reply.json")).unwrap()).unwrap();
    let ctx = build_context(&history, &job(), layout.max_bullet_chars, &out.gaps(), HashSet::new());
    let comp = compose(&history, &layout, &out, &ctx, "t");
    let dropped = comp.all_bullets().filter(|b| !b.kept()).count();
    assert_eq!(dropped, 4);
    assert_eq!(comp.all_bullets().filter(|b| b.kept()).count(), 7);
    let left: HashSet<&str> = comp.left_out.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(left, HashSet::from(["cs-ta", "studyspot"]));
    let tex = render_tex(&comp.resume).unwrap();
    assert!(tex.contains(r"\begin{document}") && !tex.contains("BigQuery") && !tex.contains("Kubernetes"));
}
