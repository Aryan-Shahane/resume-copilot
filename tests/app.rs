//! Spotlight, the shared service pipeline, and the desktop app's HTTP layer.
//!
//! These share process-wide state (the data folder, environment variables, test fakes), so each
//! test holds one lock and works on its own throwaway copy of the sample data.

use copilot::models::ComposeOutput;
use copilot::render::render_html;
use copilot::reviewer::{self, ReviewError, ReviewOut};
use copilot::spotlight::{self, PracticesOut};
use copilot::validate::{build_context, check_text};
use copilot::{app, prompts, service, store, writer};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

const REFERENCE: &str = "Taylor Sample
EXPERIENCE
Acme Corp, Software Engineer Intern
• Cut checkout latency 40% by caching product lookups in Redis across twelve services
• Built an internal dashboard that the support team used daily to triage customer tickets
• Designed a retry queue that eliminated duplicate payment events during peak traffic
PROJECTS
• Shipped a budgeting app with 2,000 monthly users using React Native and Firebase
SKILLS
Python, Go, Redis
";

static LOCK: Mutex<()> = Mutex::new(());

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn sample(name: &str) -> String {
    std::fs::read_to_string(root().join("examples").join(name)).unwrap()
}

/// A throwaway copy of the sample data folder, so tests can write freely.
struct Data {
    dir: PathBuf,
    _tmp: tempfile::TempDir,
    _guard: MutexGuard<'static, ()>,
}

fn data() -> Data {
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["history.yaml", "preferences.yaml"] {
        std::fs::copy(root().join("data").join(f), dir.join(f)).unwrap();
    }
    store::set_data_dir(Some(dir.clone()));
    store::ensure_data().unwrap();
    for k in ["OPENAI_API_KEY", "COPILOT_WRITER", "COPILOT_REVIEWER", "GEMINI_API_KEY", "COPILOT_CODEX"] {
        std::env::remove_var(k);
    }
    writer::set_fake(None);
    reviewer::set_fake(None);
    reviewer::set_fake_key_test(None);
    service::USE_RECYCLE_BIN.store(false, std::sync::atomic::Ordering::Relaxed); // keep tests off the real Recycle Bin
    Data { dir, _tmp: tmp, _guard: guard }
}

fn new_app(job: &str) -> service::Draft {
    service::new_application(job, service::NewApp { company: Some("Lakeview"), title: Some("Data Intern"), ..Default::default() }).unwrap()
}

fn built_app() -> PathBuf {
    let draft = new_app(&sample("sample_job.txt"));
    service::finish(&draft.app_dir, &service::parse_reply(&sample("sample_reply.json")).unwrap(), json!({"mode": "paste"})).unwrap();
    draft.app_dir
}

// ---------------------------------------------------------------- spotlight

#[test]
fn reference_measurements() {
    let _d = data();
    spotlight::add_reference("taylor.pdf", REFERENCE).unwrap();
    let st = spotlight::style_stats(&spotlight::load_references());
    assert_eq!(st["bullets"], 4);
    assert_eq!(st["pct_with_number"], 50);
    assert!(st["top_opening_verbs"].as_array().unwrap().iter().any(|v| v == "built"));
    assert_eq!(st["common_section_order"], json!(["experience", "projects", "skills"]));
}

#[test]
fn copied_bullet_is_dropped_but_own_words_pass() {
    let _d = data();
    spotlight::add_reference("taylor", REFERENCE).unwrap();
    let history = store::load_history().unwrap();
    let ctx = build_context(&history, "", 200, &[], spotlight::reference_shingles(None));
    let fact = history.fact_index().values().find(|(_, e)| e.as_ref().is_some_and(|e| e.id == "northwind")).unwrap().0.clone();
    let copied = check_text("Built an internal dashboard that the support team used daily", &[fact.id.clone()], &ctx);
    assert!(copied.iter().any(|i| i.message.contains("Copies a reference")));
    assert!(!check_text(&fact.claim, &[fact.id.clone()], &ctx).iter().any(|i| i.message.contains("Copies a reference")));
}

#[test]
fn your_own_resume_as_a_reference_doesnt_block_your_facts() {
    let _d = data();
    let history = store::load_history().unwrap();
    let fact = history.fact_index().values().find(|(_, e)| e.as_ref().is_some_and(|e| e.id == "northwind")).unwrap().0.clone();
    spotlight::add_reference("my old resume", &(format!("• {}\n", fact.claim).repeat(3) + REFERENCE)).unwrap();
    let ctx = build_context(&history, "", 200, &[], spotlight::reference_shingles(None));
    assert!(!check_text(&fact.claim, &[fact.id.clone()], &ctx).iter().any(|i| i.message.contains("Copies")));
}

#[test]
fn practices_that_quote_a_reference_are_rejected() {
    let _d = data();
    let out = PracticesOut {
        practices: vec!["Lead with the measured result, then the method.".into(), "Say you cut checkout latency 40% by caching".into()],
        notes: String::new(),
    };
    let (kept, rejected) = spotlight::check_practices(&out, &BTreeMap::from([("t".to_string(), REFERENCE.to_string())]));
    assert_eq!(kept, ["Lead with the measured result, then the method."]);
    assert_eq!(rejected.len(), 1);
}

#[test]
fn practices_reach_the_writer_prompt() {
    let _d = data();
    spotlight::save_practices(&["Open with the outcome.".into()], None).unwrap();
    let draft = service::new_application(
        "Data Engineer Intern. Python, SQL, Airflow.",
        service::NewApp { company: Some("Acme"), title: Some("Intern"), ..Default::default() },
    )
    .unwrap();
    assert!(draft.user.contains("Open with the outcome."));
    assert!(!draft.user.contains(REFERENCE.lines().nth(3).unwrap())); // reference text itself is never sent
}

// ---------------------------------------------------------------- service

#[test]
fn paste_flow_end_to_end() {
    let _d = data();
    let draft = new_app(&sample("sample_job.txt"));
    assert!(service::paste_prompt(&draft).contains("\"requirements\""));
    let reply = format!("Here you go:\n```json\n{}\n```", sample("sample_reply.json"));
    let result = service::finish(&draft.app_dir, &service::parse_reply(&reply).unwrap(), json!({"mode": "paste"})).unwrap();
    assert_eq!(result["bullets_dropped"], 4);
    assert!(draft.app_dir.join("resume.html").exists() && draft.app_dir.join("changes.md").exists());
    assert_eq!(service::list_applications()[0]["status"], "ready");
    service::set_status(&draft.app_dir, "submitted", None).unwrap();
    assert_eq!(service::read_meta(&draft.app_dir).unwrap()["status"], "submitted");
}

#[test]
fn app_path_refuses_escapes() {
    let _d = data();
    for bad in ["../history.yaml", "..", "a/b", "C:\\x", ""] {
        assert!(service::is_not_found(&service::app_path(bad).unwrap_err()), "{bad}");
    }
}

#[test]
fn html_resume_escapes_content() {
    let _d = data();
    let out = ComposeOutput::from_reply(&sample("sample_reply.json")).unwrap();
    let history = store::load_history().unwrap();
    let mut resume = copilot::compose::compose(&history, &store::load_layout().unwrap(), &out, &build_context(&history, "", 200, &[], Default::default()), "t").resume;
    resume.sections[1].entries[0].bullets[0].text = "Built <script>x</script> **fast** things".into();
    let html = render_html(&resume).unwrap();
    assert!(!html.contains("<script>x") && html.contains("&lt;script&gt;") && html.contains("<b>fast</b>"));
}

// ---------------------------------------------------------------- HTTP layer

fn call(s: &app::Server, path: &str, body: Option<Value>, token: bool, host: Option<&str>) -> (u16, String) {
    let url = format!("http://127.0.0.1:{}{path}", s.port);
    let agent = ureq::agent();
    let mut req = if body.is_some() { agent.post(&url) } else { agent.get(&url) };
    if token {
        req = req.set("X-Token", &s.token);
    }
    if let Some(h) = host {
        req = req.set("Host", h);
    }
    let res = match body {
        Some(b) => req.send_string(&b.to_string()),
        None => req.call(),
    };
    match res {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn api_requires_token_and_local_host() {
    let _d = data();
    let s = app::Server::start().unwrap();
    assert_eq!(call(&s, "/api/state", None, false, None).0, 403);
    assert_eq!(call(&s, "/api/state", None, true, Some("evil.example")).0, 403);
    assert_eq!(call(&s, "/", None, true, None).0, 403); // page needs ?t=
    let (status, body) = call(&s, &format!("/?t={}", s.token), None, false, None);
    assert!(status == 200 && body.contains(&s.token));
    let (status, body) = call(&s, "/api/state", None, true, None);
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["check"]["sample"], true);
}

#[test]
fn api_builds_a_resume_and_serves_its_files() {
    let _d = data();
    let s = app::Server::start().unwrap();
    let (status, body) = call(&s, "/api/tailor", Some(json!({"job": sample("sample_job.txt"), "company": "Lakeview", "mode": "paste"})), true, None);
    let a: Value = serde_json::from_str(&body).unwrap();
    assert!(status == 200 && !a["paste_prompt"].as_str().unwrap().is_empty(), "{body}");
    let name = a["name"].as_str().unwrap();
    let (status, body) = call(&s, "/api/reply", Some(json!({"app": name, "reply": sample("sample_reply.json")})), true, None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["meta"]["result"]["bullets_kept"], 7);
    assert_eq!(call(&s, &format!("/file/{name}/resume.html?t={}", s.token), None, false, None).0, 200);
    assert_eq!(call(&s, &format!("/file/{name}/meta.json?t={}", s.token), None, false, None).0, 404);
    assert_eq!(call(&s, &format!("/file/{name}/resume.html?t=wrong"), None, false, None).0, 403);
}

#[test]
fn api_refuses_invalid_history() {
    let d = data();
    let s = app::Server::start().unwrap();
    let before = std::fs::read_to_string(d.dir.join("history.yaml")).unwrap();
    let (status, _) = call(&s, "/api/raw", Some(json!({"name": "history", "text": "entries: [{id: x}]"})), true, None);
    assert_eq!(status, 400);
    assert_eq!(std::fs::read_to_string(d.dir.join("history.yaml")).unwrap(), before);
}

// ---------------------------------------------------------------- one-box paste

const BOARD_PASTE: &str = "Software Engineer: Intern Opportunities for University Students, CoreAI, Redmond, WA
Redmond, WA
Internship
91%
STRONG MATCH
Skill
Acme is hiring a Software Engineering Intern for AI projects.
Insider Connection @Acme
2 email credits available today
Beyond your network
E
N
Pat Placeholder & 4 connections
From your previous company
Previously@Example University and...
Find Any Email
Responsibilities
Build and test AI-enabled software in Python
https://jobs.example.com/acme/123
";

#[test]
fn job_board_extras_and_other_peoples_names_are_removed() {
    let clean = service::clean_posting(BOARD_PASTE);
    for gone in ["Pat Placeholder", "STRONG MATCH", "91%", "email credits", "Previously@", "\nE\n"] {
        assert!(!clean.contains(gone), "{gone}");
    }
    assert!(clean.contains("Build and test AI-enabled software in Python"));
    assert_eq!(
        service::guess_company_title(&clean),
        (Some("Acme".into()), Some("Software Engineer: Intern Opportunities for University Students".into()))
    );
}

#[test]
fn one_box_names_the_application_and_keeps_duplicates() {
    let _d = data();
    let a = service::new_application(BOARD_PASTE, Default::default()).unwrap();
    let b = service::new_application(BOARD_PASTE, Default::default()).unwrap();
    let an = a.app_dir.file_name().unwrap().to_string_lossy().into_owned();
    assert!(an.contains("acme-software-engineer"), "{an}");
    assert_eq!(b.app_dir.file_name().unwrap().to_string_lossy(), format!("{an}-2"));
    let meta = service::read_meta(&a.app_dir).unwrap();
    assert_eq!(meta["company"], "Acme");
    assert_eq!(meta["url"], "https://jobs.example.com/acme/123");
    assert!(!a.user.contains("Pat Placeholder") && a.app_dir.join("job_raw.txt").exists());
}

// ---------------------------------------------------------------- ChatGPT account writer

const FAKE_CODEX: &str = r#"$a = $args
if ($a[0] -ne 'exec' -or $a -notcontains '--sandbox') { exit 3 }
$schema = Get-Content -Raw $a[[array]::IndexOf($a, '--output-schema') + 1] | ConvertFrom-Json
if ($schema.additionalProperties -ne $false) { exit 4 }   # strict schema was passed
$prompt = [Console]::In.ReadToEnd()
if (-not $prompt.Contains('<job_posting>')) { exit 5 }     # the full prompt arrived on stdin
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'reply.json') -Destination $a[[array]::IndexOf($a, '-o') + 1]
"#;

#[test]
fn chatgpt_writer_runs_codex_and_checks_the_reply() {
    let _d = data();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("fake_codex.ps1"), FAKE_CODEX).unwrap();
    std::fs::copy(root().join("examples/sample_reply.json"), tmp.path().join("reply.json")).unwrap();
    let launcher = tmp.path().join("codex.cmd");
    let script = tmp.path().join("fake_codex.ps1");
    std::fs::write(&launcher, format!("@powershell -NoProfile -ExecutionPolicy Bypass -File \"{}\" %*\r\n", script.display())).unwrap();
    std::env::set_var("COPILOT_CODEX", &launcher);
    std::env::set_var("COPILOT_WRITER", "chatgpt");

    let draft = new_app(&sample("sample_job.txt"));
    let (output, info) = service::run_writer(&draft, None, Some(false)).unwrap();
    assert_eq!(info["mode"], "chatgpt");
    let result = service::finish(&draft.app_dir, &output, info).unwrap();
    assert_eq!(result["bullets_dropped"], 4); // same checks as any other writer
}

// ---------------------------------------------------------------- Gemini reviewer

fn fake_writer_and_gemini(review: Result<Value, String>) -> Arc<Mutex<Vec<String>>> {
    let first: Value = serde_json::from_str(&sample("sample_reply.json")).unwrap();
    let calls = Arc::new(Mutex::new(vec![]));
    let c = calls.clone();
    writer::set_fake(Some(Box::new(move |_s: &str, user: &str, _schema: &Value| {
        c.lock().unwrap().push(user.to_string());
        Ok((first.clone(), json!({"mode": "openai", "model": "fake"})))
    })));
    reviewer::set_fake(Some(Box::new(move |_s: &str, user: &str| {
        assert!(user.contains("<draft>") && user.contains("<writer_brief>"));
        match &review {
            Ok(v) => Ok(serde_json::from_value::<ReviewOut>(v.clone()).unwrap()),
            Err(e) => Err(ReviewError(e.clone())),
        }
    })));
    calls
}

fn review() -> Value {
    json!({"requirements": ["SQL"], "missed_requirements": ["Team communication"], "unshown_strengths": [],
           "issues": [{"where": "a bullet", "problem": "vague", "suggestion": "lead with the result"}],
           "verdict": "Solid but generic."})
}

#[test]
fn gemini_review_revises_once_and_reports() {
    let _d = data();
    let calls = fake_writer_and_gemini(Ok(review()));
    let draft = new_app(&sample("sample_job.txt"));
    let (output, info) = service::run_writer(&draft, None, Some(true)).unwrap();
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].contains("independent reviewer's critique")); // one revision
    }
    assert_eq!(info["review"]["revised"], true);
    service::finish(&draft.app_dir, &output, info).unwrap();
    let report = std::fs::read_to_string(draft.app_dir.join("changes.md")).unwrap();
    assert!(report.contains("## Gemini review") && report.contains("Solid but generic."));
    assert!(report.find("## Gemini review").unwrap() < report.find("## Requirements").unwrap());
    writer::set_fake(None);
    reviewer::set_fake(None);
}

#[test]
fn gemini_failure_never_blocks_the_resume() {
    let _d = data();
    let calls = fake_writer_and_gemini(Err("quota exceeded".into()));
    let draft = new_app(&sample("sample_job.txt"));
    let (output, info) = service::run_writer(&draft, None, Some(true)).unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert!(info["review"]["error"].as_str().unwrap().contains("quota exceeded"));
    let result = service::finish(&draft.app_dir, &output, info).unwrap();
    assert!(result["bullets_kept"].as_u64().unwrap() > 0);
    assert!(std::fs::read_to_string(draft.app_dir.join("changes.md")).unwrap().contains("review didn't run"));
    writer::set_fake(None);
    reviewer::set_fake(None);
}

#[test]
fn gemini_key_is_tested_before_saving() {
    let _d = data();
    reviewer::set_fake_key_test(Some(Box::new(|_| Some("API key not valid".into()))));
    let err = app::handle("POST", "/api/settings", &json!({"gemini_key": "not-a-real-key"})).unwrap_err();
    assert!(err.downcast_ref::<app::ApiError>().is_some());
    assert!(!reviewer::has_gemini_key());
    reviewer::set_fake_key_test(None);
}

#[test]
fn delete_application_removes_it_from_the_list() {
    let _d = data();
    let app_dir = built_app();
    let where_ = service::delete_application(&app_dir.file_name().unwrap().to_string_lossy()).unwrap();
    assert!(!app_dir.exists() && Path::new(&where_).exists() && where_.contains(".trash"));
    assert!(service::list_applications().is_empty());
    assert!(service::delete_application("../outside").is_err());
}

#[test]
fn chat_revises_the_resume_through_the_same_checks() {
    let _d = data();
    let app_dir = built_app();
    let mut draft: Value = serde_json::from_str(&std::fs::read_to_string(app_dir.join("writer_output.json")).unwrap()).unwrap();
    draft["sections"][0]["entries"].as_array_mut().unwrap().truncate(1); // the "revision": keep only the first entry
    let prompts_seen = Arc::new(Mutex::new(vec![]));
    let p = prompts_seen.clone();
    writer::set_fake(Some(Box::new(move |_s: &str, user: &str, _schema: &Value| {
        p.lock().unwrap().push(user.to_string());
        Ok((json!({"reply": "Kept only your strongest entry.", "changed": true, "output": draft.clone()}), json!({"mode": "chatgpt"})))
    })));
    std::env::set_var("COPILOT_WRITER", "chatgpt");
    let out = service::chat(&app_dir, "cut it down to my best entry", None).unwrap();
    assert!(out["changed"] == true && out["result"]["bullets_kept"].as_u64().unwrap() > 0);
    {
        let seen = prompts_seen.lock().unwrap();
        assert!(seen[0].contains("cut it down to my best entry") && seen[0].contains("## The current draft"));
    }
    assert!(app_dir.join("writer_output.prev.json").exists());
    let roles: Vec<Value> = service::load_chat(&app_dir).iter().map(|t| t["role"].clone()).collect();
    assert_eq!(roles, [json!("user"), json!("assistant")]);
    service::chat(&app_dir, "and now?", None).unwrap();
    let seen = prompts_seen.lock().unwrap();
    assert!(seen[1].contains("Conversation so far") && seen[1].contains("cut it down"));
    writer::set_fake(None);
}

#[test]
fn chat_needs_a_writer() {
    let _d = data();
    let app_dir = built_app();
    std::env::set_var("COPILOT_WRITER", "paste");
    let err = service::chat(&app_dir, "shorter please", None).unwrap_err();
    assert!(err.to_string().contains("needs a writer"));
}

#[test]
fn edited_prompts_are_used_and_can_be_reset() {
    let _d = data();
    let listing = prompts::listing();
    assert!(!listing.as_array().unwrap().iter().any(|p| p["custom"] == true));
    prompts::save("writer", &format!("Write like Hemingway.\n{}", prompts::default("writer").unwrap())).unwrap();
    let draft = new_app(&sample("sample_job.txt"));
    assert!(draft.system.starts_with("Write like Hemingway."));
    assert!(std::fs::read_to_string(draft.app_dir.join("prompt.md")).unwrap().starts_with("# System\n\nWrite like Hemingway."));
    assert!(prompts::save("chat", "no placeholder here").unwrap_err().to_string().contains("message"));
    assert!(prompts::save("reviewer", "   ").unwrap_err().to_string().contains("empty"));
    prompts::reset("writer").unwrap();
    assert_eq!(prompts::get("writer"), prompts::default("writer").unwrap());
    prompts::save("chat", prompts::default("chat").unwrap()).unwrap(); // saving the default is the same as no edit
    assert!(!prompts::folder().join("chat.md").exists());
}

#[test]
fn submitted_pdf_is_named_first_last_company_count() {
    let _d = data();
    store::set_data_dir(Some(store::data())); // same throwaway folder
    let draft = new_app(&sample("sample_job.txt"));
    std::fs::write(draft.app_dir.join("resume.pdf"), b"%PDF-1.4 stand-in").unwrap();
    assert_eq!(service::export_pdf(&draft.app_dir).unwrap().as_deref(), Some("Jordan_Example_Lakeview_1.pdf"));
    assert!(draft.app_dir.join("Jordan_Example_Lakeview_1.pdf").exists());
    assert_eq!(service::export_pdf(&draft.app_dir).unwrap().as_deref(), Some("Jordan_Example_Lakeview_1.pdf")); // rebuilding keeps the name
    let second = new_app(&sample("sample_job.txt"));
    std::fs::write(second.app_dir.join("resume.pdf"), b"%PDF-1.4 stand-in").unwrap();
    assert_eq!(service::export_pdf(&second.app_dir).unwrap().as_deref(), Some("Jordan_Example_Lakeview_2.pdf"));
}

// ---------------------------------------------------------------- outreach (Python + Apollo stand-in)

/// A local stand-in for Apollo's API, so the real apollo.py runs end to end without a key or credits.
fn fake_apollo() -> (u16, std::thread::JoinHandle<()>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let handle = std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok(req) = server.recv() else { return };
            let url = req.url().to_string();
            assert_eq!(req.headers().iter().find(|h| h.field.equiv("x-api-key")).map(|h| h.value.as_str()), Some("test-key"));
            let body = if url.contains("mixed_people/api_search") {
                assert!(url.contains("q_organization_domains_list%5B%5D=lakeview.example"), "{url}");
                json!({"total_entries": 1, "people": [{"id": "p1", "first_name": "Sam", "last_name_obfuscated": "Ri***s",
                    "title": "University Recruiter", "has_email": true, "organization": {"name": "Lakeview"}}]})
            } else {
                json!({"person": {"id": "p1", "first_name": "Sam", "last_name": "Rivers", "name": "Sam Rivers",
                    "title": "University Recruiter", "email": "sam@lakeview.example", "email_status": "verified",
                    "linkedin_url": "https://linkedin.com/in/sam-example", "organization": {"name": "Lakeview"}}})
            };
            let _ = req.respond(tiny_http::Response::from_string(body.to_string()));
        }
    });
    (port, handle)
}

#[test]
fn outreach_finds_reveals_and_drafts_from_the_resume() {
    let _d = data();
    let app_dir = built_app();
    let (port, server) = fake_apollo();
    std::env::set_var("APOLLO_API_BASE", format!("http://127.0.0.1:{port}/api/v1"));
    std::env::set_var("APOLLO_API_KEY", "test-key");

    let found = copilot::outreach::search(&app_dir, "lakeview.example", &[]).unwrap();
    assert_eq!(found["people"][0]["last_name"], "Ri***s");
    assert!(found["people"][0].get("email").is_none()); // search never has contact details
    let shown = copilot::outreach::reveal(&app_dir, "p1").unwrap();
    assert_eq!(shown["people"][0]["email"], "sam@lakeview.example");
    server.join().unwrap();

    let seen = Arc::new(Mutex::new(String::new()));
    let s2 = seen.clone();
    writer::set_fake(Some(Box::new(move |_s: &str, user: &str, _schema: &Value| {
        *s2.lock().unwrap() = user.to_string();
        Ok((json!({"subject": "Data Intern role", "message": "Hi Sam, I cut costs by 93% at Northwind. Jordan"}), json!({"mode": "chatgpt"})))
    })));
    let drafted = copilot::outreach::draft(&app_dir, "p1", None).unwrap();
    let d = &drafted["people"][0]["draft"];
    assert_eq!(d["subject"], "Data Intern role");
    assert!(d["warning"].as_str().unwrap().contains("93"), "an invented number is flagged");
    let prompt = seen.lock().unwrap().clone();
    assert!(prompt.contains("Sam Rivers") && prompt.contains("<job_posting>") && prompt.contains("Kafka"));
    assert_eq!(copilot::outreach::load(&app_dir)["people"][0]["draft"]["subject"], "Data Intern role"); // kept with the application
    writer::set_fake(None);
    for k in ["APOLLO_API_BASE", "APOLLO_API_KEY"] {
        std::env::remove_var(k);
    }
}
