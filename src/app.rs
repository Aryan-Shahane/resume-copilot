//! Desktop app: a local web UI in its own Edge app window.
//!
//! - The server listens on 127.0.0.1 only, on a random port, and every API call must carry a
//!   random per-launch token, so other websites and other users can't drive it.
//! - The window is Microsoft Edge in app mode with its own profile. When the window closes (and
//!   the page stops sending heartbeats), the server exits.
//! - All work goes through `service`, the same code the command line uses.

use crate::models::{History, Resume};
use crate::render::{find_edge, find_engine, find_printer};
use crate::{progress, prompts, reviewer, service, spotlight, store, writer};
use anyhow::Result;
use base64::Engine as _;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response};

pub const UI: &str = include_str!("../assets/ui.html");
const SERVABLE: &[(&str, &str)] = &[
    ("resume.pdf", "application/pdf"),
    ("resume.html", "text/html; charset=utf-8"),
    ("resume.tex", "text/plain; charset=utf-8"),
    ("changes.md", "text/plain; charset=utf-8"),
    ("prompt.md", "text/plain; charset=utf-8"),
];

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    pub message: String,
    pub status: u16,
}

fn api_err(message: impl Into<String>) -> anyhow::Error {
    ApiError { message: message.into(), status: 400 }.into()
}

fn log(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(store::data().join("app.log")) {
        let _ = writeln!(f, "{} {line}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

// ---------------------------------------------------------------- API

fn state() -> Value {
    let refs = spotlight::load_references();
    let check = service::check().unwrap_or_else(|e| json!({"error": format!("{e:#}"), "data": store::data().display().to_string()}));
    let mode = writer::writer_mode();
    let pdf_engine = if find_engine().is_some() {
        json!("LaTeX")
    } else {
        match find_printer() {
            Some((_, "chrome")) => json!("Google Chrome"),
            Some(_) => json!("Microsoft Edge"),
            None => Value::Null,
        }
    };
    json!({
        "check": check,
        "has_key": writer::has_api_key(),
        "writer": mode,
        "can_write": writer::can_write(),
        "model": writer::default_model(),
        "pdf_engine": pdf_engine,
        "has_gemini": reviewer::has_gemini_key(),
        "has_apollo": crate::outreach::has_key(),
        "has_python": crate::outreach::find_python().is_some(),
        "outreach_titles": crate::outreach::DEFAULT_TITLES,
        "sound": store::env("COPILOT_SOUND") != "off",
        "reviewer": reviewer::reviewer_on(),
        "reviewer_model": reviewer::reviewer_model(),
        "references": refs.iter().map(|(n, t)| json!({"name": n, "bullets": spotlight::bullets_of(t).len(), "chars": t.chars().count()})).collect::<Vec<_>>(),
        "stats": spotlight::style_stats(&refs),
        "practices": spotlight::load_practices(),
        "applications": service::list_applications(),
        "stages": service::STAGES,
        "data": store::data().display().to_string(),
    })
}

/// The review report as HTML. It embeds model-written text, so raw HTML in it is escaped, not rendered.
pub fn markdown_html(md: &str) -> String {
    use pulldown_cmark::{html, Event, Options, Parser};
    let parser = Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH).map(|ev| match ev {
        Event::Html(t) | Event::InlineHtml(t) => Event::Text(t),
        other => other,
    });
    let mut out = String::new();
    html::push_html(&mut out, parser);
    out
}

fn read_opt(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn application(name: &str) -> Result<Value> {
    let d = service::app_path(name)?;
    let meta = service::read_meta(&d)?;
    let p = progress::snapshot();
    let building = p["active"].as_bool() == Some(true) && p["app"].as_str() == Some(name);
    let paste = if meta.get("result").is_none() { service::paste_prompt(&service::Draft::load(&d)?) } else { String::new() };
    Ok(json!({
        "name": name,
        "meta": meta,
        "changes_html": markdown_html(&read_opt(&d.join("changes.md"))),
        "resume_yaml": read_opt(&d.join("resume.yaml")),
        "job": read_opt(&d.join("job.txt")),
        "files": SERVABLE.iter().filter(|(f, _)| d.join(f).exists()).map(|(f, _)| *f).collect::<Vec<_>>(),
        "paste_prompt": paste,
        "chat": service::load_chat(&d),
        "replay": replay(&d),
        "building": building,
        "contacts": crate::outreach::load(&d),
        "domain_guess": crate::outreach::guess_domain(&meta),
    }))
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// What the Review replay tab animates: the writer's first draft, Gemini's critique, the draft
/// after revision (and any chat edits), and which bullets survived the fact checks.
fn replay(d: &Path) -> Value {
    let Some(first) = read_json(&d.join("first_draft.json")) else { return Value::Null };
    let kept: Vec<String> = store::load_resume(&d.join("resume.yaml"))
        .map(|r| r.bullets().map(|b| b.text.clone()).collect())
        .unwrap_or_default();
    let entries: serde_json::Map<String, Value> = store::load_history()
        .map(|h| h.entries.iter().map(|e| (e.id.clone(), json!({"heading": e.heading, "subheading": e.subheading}))).collect())
        .unwrap_or_default();
    let sections: serde_json::Map<String, Value> =
        store::load_layout().map(|l| l.sections.iter().map(|s| (s.id.clone(), json!(s.title))).collect()).unwrap_or_default();
    json!({
        "first": first,
        "review": read_json(&d.join("review.json")),
        "final": read_json(&d.join("writer_output.json")),
        "kept": kept,
        "entries": entries,
        "sections": sections,
    })
}

enum Kind {
    History,
    Layout,
    Resume,
}

fn save_validated(path: &Path, text: &str, kind: Kind) -> Result<()> {
    match kind {
        Kind::History => {
            store::parse_yaml::<History>(text)?;
        }
        Kind::Layout => {
            store::layout_from(&store::parse_yaml::<serde_yaml::Value>(text)?)?;
        }
        Kind::Resume => {
            store::parse_yaml::<Resume>(text)?;
        }
    }
    if path.exists() {
        std::fs::copy(path, path.with_extension("bak.yaml"))?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// Open a file in Notepad, or anything else with its default app.
fn open_path(path: &Path) -> Result<()> {
    if !path.exists() {
        return Err(api_err(format!("{} doesn't exist yet.", path.file_name().unwrap_or_default().to_string_lossy())));
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ["yaml", "md", "tex", "txt"].contains(&ext.as_str()) {
        std::process::Command::new("notepad.exe").arg(path).spawn()?;
    } else {
        std::process::Command::new("explorer.exe").arg(path).spawn()?;
    }
    Ok(())
}

fn s<'a>(body: &'a Value, key: &str) -> &'a str {
    body[key].as_str().unwrap_or("")
}

fn opt<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body[key].as_str().filter(|v| !v.is_empty())
}

fn who() -> &'static str {
    if writer::writer_mode() == "chatgpt" { "ChatGPT" } else { "The writer" }
}

/// Run `f` with the progress panel showing `stages`, always clearing it afterwards.
fn with_progress<T>(stages: Vec<(&str, String)>, f: impl FnOnce() -> Result<T>) -> Result<T> {
    progress::start(&stages);
    let out = f();
    progress::finish();
    out
}

pub fn handle(method: &str, path: &str, body: &Value) -> Result<Value> {
    let parts: Vec<String> = path
        .trim_matches('/')
        .split('/')
        .skip(1)
        .map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned())
        .collect();
    let first = parts.first().map(String::as_str).unwrap_or("");

    match (method, first) {
        ("GET", "state") => Ok(state()),
        ("POST", "heartbeat") => Ok(json!({"ok": true})),

        // ---- tailoring
        ("POST", "tailor") => {
            let draft = service::new_application(
                s(body, "job"),
                service::NewApp {
                    company: opt(body, "company"),
                    title: opt(body, "title"),
                    url: opt(body, "url"),
                    label: None,
                    force: body["force"].as_bool().unwrap_or(false),
                },
            )?;
            if s(body, "mode") == "api" {
                let mut stages = vec![("write", format!("{} writes a draft", who()))];
                if reviewer::reviewer_on() {
                    stages.push(("review", "Gemini reviews it".into()));
                    stages.push(("revise", format!("{} revises", who())));
                }
                stages.push(("check", "Checking every bullet against your facts".into()));
                stages.push(("pdf", "Printing the PDF".into()));
                let name = draft.app_dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
                with_progress(stages, || {
                    progress::set_app(&name);
                    let (output, info) = service::run_writer(&draft, opt(body, "model"), None)?;
                    service::finish(&draft.app_dir, &output, info)
                })?;
            }
            application(&draft.app_dir.file_name().unwrap_or_default().to_string_lossy())
        }
        ("POST", "delete") => {
            let where_ = service::delete_application(s(body, "app"))?;
            Ok(json!({"ok": true, "where": where_, "applications": service::list_applications()}))
        }
        ("POST", "chat") => {
            let d = service::app_path(s(body, "app"))?;
            let stages = vec![
                ("write", format!("{} considers your request", who())),
                ("check", "Checking every bullet against your facts".into()),
                ("pdf", "Printing the PDF".into()),
            ];
            let mut out = with_progress(stages, || service::chat(&d, s(body, "message"), opt(body, "model")))?;
            out["application"] = application(s(body, "app"))?;
            Ok(out)
        }
        ("GET", "prompts") => Ok(json!({"prompts": prompts::listing()})),
        ("POST", "prompts") => {
            if body["reset"].as_bool().unwrap_or(false) {
                prompts::reset(s(body, "key"))?;
            } else {
                prompts::save(s(body, "key"), s(body, "text"))?;
            }
            Ok(json!({"prompts": prompts::listing()}))
        }
        ("GET", "progress") => Ok(progress::snapshot()),
        // The replay data so far for an application being built: the first draft once it's
        // written, Gemini's review once it's in, the final draft and kept bullets once it's done.
        ("POST", "live") => Ok(replay(&service::app_path(s(body, "app"))?)),
        ("POST", "reply") => {
            let d = service::app_path(s(body, "app"))?;
            service::finish(&d, &service::parse_reply(s(body, "reply"))?, json!({"mode": "paste"}))?;
            application(s(body, "app"))
        }

        // ---- applications
        ("GET", "app") if parts.len() == 2 => application(&parts[1]),
        ("POST", "status") => {
            service::set_status(&service::app_path(s(body, "app"))?, s(body, "stage"), opt(body, "note"))?;
            application(s(body, "app"))
        }
        ("POST", "rerender") => {
            let d = service::app_path(s(body, "app"))?;
            if let Some(text) = opt(body, "resume_yaml") {
                save_validated(&d.join("resume.yaml"), text, Kind::Resume)?;
            }
            let r = service::rerender(&d)?;
            let mut meta = service::read_meta(&d)?;
            if !meta["result"].is_object() {
                meta["result"] = json!({});
            }
            meta["result"]["pdf"] = json!(r.pdf_path.as_ref().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()));
            meta["result"]["pages"] = json!(r.pages);
            meta["result"]["engine"] = json!(r.engine);
            meta["result"]["problems"] = json!(r.problems);
            service::write_meta(&d, &meta)?;
            let mut out = application(s(body, "app"))?;
            out["problems"] = json!(r.problems);
            Ok(out)
        }
        // ---- outreach (Apollo.io): search is free, reveal costs 1 Apollo credit, drafting uses the writer
        ("POST", "outreach_search") => {
            let d = service::app_path(s(body, "app"))?;
            let titles: Vec<String> = s(body, "titles").split(',').map(|t| t.trim().to_string()).collect();
            crate::outreach::search(&d, s(body, "domain"), &titles)?;
            application(s(body, "app"))
        }
        ("POST", "outreach_reveal") => {
            crate::outreach::reveal(&service::app_path(s(body, "app"))?, s(body, "id"))?;
            application(s(body, "app"))
        }
        ("POST", "outreach_draft") => {
            let d = service::app_path(s(body, "app"))?;
            let stages = vec![("write", format!("{} drafts the message", who()))];
            with_progress(stages, || crate::outreach::draft(&d, s(body, "id"), opt(body, "model")))?;
            application(s(body, "app"))
        }
        ("POST", "download") => {
            // Copy the submission PDF into Downloads and point Explorer at it, ready to attach.
            let d = service::app_path(s(body, "app"))?;
            let Some(name) = service::export_pdf(&d)? else { return Err(api_err("Build the PDF first.")) };
            let downloads = dirs::download_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"));
            std::fs::create_dir_all(&downloads)?;
            let target = downloads.join(&name);
            std::fs::copy(d.join(&name), &target)?;
            let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", target.display())).spawn();
            Ok(json!({"name": name, "path": target.display().to_string()}))
        }
        ("POST", "open") => {
            let what = s(body, "what");
            match what {
                "data" => {
                    std::process::Command::new("explorer.exe").arg(store::data()).spawn()?;
                }
                "history" | "preferences" => open_path(&store::data().join(format!("{what}.yaml")))?,
                "folder" => {
                    std::process::Command::new("explorer.exe").arg(service::app_path(s(body, "app"))?).spawn()?;
                }
                "resume.pdf" => {
                    // Open the copy with the submission name (First_Last_Company_N.pdf), so that's the file you attach.
                    let d = service::app_path(s(body, "app"))?;
                    let named = service::export_pdf(&d)?.map(|n| d.join(n)).unwrap_or_else(|| d.join("resume.pdf"));
                    open_path(&named)?
                }
                f if SERVABLE.iter().any(|(n, _)| *n == f) => open_path(&service::app_path(s(body, "app"))?.join(f))?,
                _ => return Err(api_err("Unknown file.")),
            }
            Ok(json!({"ok": true}))
        }

        // ---- history and layout
        ("GET", "raw") => {
            let name = parts.get(1).map(String::as_str).unwrap_or("");
            if !["history", "preferences"].contains(&name) {
                return Err(api_err("Unknown file."));
            }
            Ok(json!({"text": store::read_text(&store::data().join(format!("{name}.yaml")))?}))
        }
        ("POST", "raw") => {
            let name = s(body, "name");
            let kind = match name {
                "history" => Kind::History,
                "preferences" => Kind::Layout,
                _ => return Err(api_err("Unknown file.")),
            };
            save_validated(&store::data().join(format!("{name}.yaml")), s(body, "text"), kind)?;
            Ok(state())
        }

        // ---- spotlight
        ("POST", "reference") => {
            let text = if let Some(data) = opt(body, "data") {
                let raw = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| api_err("That file couldn't be read."))?;
                let name = opt(body, "name").unwrap_or("x.txt");
                let suffix = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "txt".into());
                if !["pdf", "docx", "txt", "md", "tex"].contains(&suffix.as_str()) {
                    return Err(api_err("Use a PDF, DOCX, TXT, MD or TEX file."));
                }
                let tmp = tempfile::tempdir()?;
                let p = tmp.path().join(format!("upload.{suffix}"));
                std::fs::write(&p, raw)?;
                spotlight::extract_text(&p)?
            } else {
                s(body, "text").to_string()
            };
            if text.trim().chars().count() < 200 {
                return Err(api_err(
                    "That doesn't look like a resume (too little text). Scanned PDFs have no text; paste it instead.",
                ));
            }
            spotlight::add_reference(opt(body, "name").unwrap_or("reference"), &text)?;
            Ok(state())
        }
        ("POST", "unreference") => {
            spotlight::remove_reference(s(body, "name"));
            Ok(state())
        }
        ("POST", "learn") => {
            if s(body, "mode") == "paste" {
                return Ok(json!({"paste_prompt": service::learn_paste_prompt()?}));
            }
            let mut out = service::learn_practices(opt(body, "model"))?;
            out["state"] = state();
            Ok(out)
        }
        ("POST", "learn_reply") => {
            let mut out = service::save_learned(&service::parse_practices_reply(s(body, "reply"))?, None)?;
            out["state"] = state();
            Ok(out)
        }
        ("POST", "practices") => {
            let list: Vec<String> = body["practices"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(String::from).collect();
            spotlight::save_practices(&list, None)?;
            Ok(state())
        }

        // ---- settings
        ("GET", "codex") => Ok(writer::codex_status()),
        ("POST", "settings") => {
            if let Some(w) = body["writer"].as_str().filter(|w| ["chatgpt", "openai", "paste"].contains(w)) {
                store::save_env_value("COPILOT_WRITER", w)?;
            }
            if let Some(k) = body["api_key"].as_str() {
                store::save_env_value("OPENAI_API_KEY", k.trim())?;
            }
            if let Some(m) = opt(body, "model") {
                store::save_env_value("COPILOT_WRITER_MODEL", m.trim())?;
            }
            if let Some(key) = body["gemini_key"].as_str() {
                let key = key.trim();
                if key.is_empty() {
                    store::save_env_value("GEMINI_API_KEY", "")?;
                } else {
                    if let Some(problem) = reviewer::test_key(key) {
                        return Err(api_err(format!("Gemini didn't accept that key: {problem}")));
                    }
                    store::save_env_value("GEMINI_API_KEY", key)?;
                    store::save_env_value("COPILOT_REVIEWER", "gemini")?; // a new key turns the review on
                }
            }
            if let Some(k) = body["apollo_key"].as_str() {
                store::save_env_value("APOLLO_API_KEY", k.trim())?;
            }
            if let Some(on) = body["sound"].as_bool() {
                store::save_env_value("COPILOT_SOUND", if on { "on" } else { "off" })?;
            }
            if let Some(on) = body["reviewer"].as_bool() {
                store::save_env_value("COPILOT_REVIEWER", if on { "gemini" } else { "off" })?;
            }
            Ok(state())
        }

        _ => Err(ApiError { message: "Not found.".into(), status: 404 }.into()),
    }
}

// ---------------------------------------------------------------- HTTP

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn new_token() -> String {
    let mut bytes = [0u8; 24];
    getrandom::getrandom(&mut bytes).expect("no randomness available");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Constant-time comparison, so the token can't be guessed byte by byte.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub struct Server {
    pub port: u16,
    pub token: String,
    last_beat: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    http: Arc<tiny_http::Server>,
}

impl Server {
    pub fn start() -> Result<Server> {
        let http = Arc::new(tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?);
        let port = http.server_addr().to_ip().map(|a| a.port()).unwrap_or(0);
        let server = Server {
            port,
            token: new_token(),
            last_beat: Arc::new(AtomicU64::new(now_secs())),
            stop: Arc::new(AtomicBool::new(false)),
            http: http.clone(),
        };
        let (token, beat, stop) = (server.token.clone(), server.last_beat.clone(), server.stop.clone());
        std::thread::spawn(move || {
            for req in http.incoming_requests() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let (token, beat) = (token.clone(), beat.clone());
                std::thread::spawn(move || serve(req, port, &token, &beat));
            }
        });
        Ok(server)
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/?t={}", self.port, self.token)
    }

    pub fn quiet_secs(&self) -> u64 {
        now_secs().saturating_sub(self.last_beat.load(Ordering::Relaxed))
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.http.unblock();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn send(req: Request, status: u16, body: Vec<u8>, ctype: &str, extra: &[(&str, &str)]) {
    let mut resp = Response::from_data(body)
        .with_status_code(status)
        .with_header(header("Content-Type", ctype))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("X-Content-Type-Options", "nosniff"));
    for (k, v) in extra {
        resp = resp.with_header(header(k, v));
    }
    let _ = req.respond(resp);
}

fn send_json(req: Request, status: u16, v: &Value) {
    send(req, status, v.to_string().into_bytes(), "application/json", &[]);
}

fn query_token(url: &str) -> Option<String> {
    let (_, q) = url.split_once('?')?;
    q.split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == "t")
        .map(|(_, v)| percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned())
}

fn header_value(req: &Request, name: &str) -> Option<String> {
    req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string())
}

/// Requests being handled right now. A build is one long request, so while this is
/// above zero the app must not exit, however quiet the window has gone.
static BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Busy;
impl Busy {
    fn enter() -> Busy {
        BUSY.fetch_add(1, Ordering::SeqCst);
        Busy
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, Ordering::SeqCst);
    }
}

fn serve(mut req: Request, port: u16, token: &str, beat: &AtomicU64) {
    let _busy = Busy::enter();
    let url = req.url().to_string();
    let path = url.split('?').next().unwrap_or("").to_string();
    let host_ok = header_value(&req, "Host").as_deref() == Some(&format!("127.0.0.1:{port}"));
    let allowed = |t: Option<String>| host_ok && t.is_some_and(|t| same(&t, token));
    let method = req.method().clone();

    if method == Method::Get && path == "/" {
        if !allowed(query_token(&url)) {
            return send(req, 403, b"Forbidden".to_vec(), "text/plain", &[]);
        }
        let html = UI.replace("__TOKEN__", token);
        let csp = "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'unsafe-inline'; frame-src 'self'; img-src 'self' data:";
        return send(req, 200, html.into_bytes(), "text/html; charset=utf-8", &[("Content-Security-Policy", csp)]);
    }
    if method == Method::Get && path.starts_with("/file/") {
        if !allowed(query_token(&url)) {
            return send(req, 403, b"Forbidden".to_vec(), "text/plain", &[]);
        }
        let mut it = path.splitn(4, '/').skip(2);
        let (name, fname) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
        let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy().into_owned();
        let found = SERVABLE.iter().find(|(f, _)| *f == fname);
        let file = service::app_path(&name).ok().map(|d| d.join(fname)).filter(|p| p.exists());
        return match (found, file) {
            (Some((f, ctype)), Some(p)) => {
                let extra: &[(&str, &str)] =
                    if f.ends_with(".html") { &[("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'")] } else { &[] };
                send(req, 200, std::fs::read(p).unwrap_or_default(), ctype, extra)
            }
            _ => send(req, 404, b"Not found".to_vec(), "text/plain", &[]),
        };
    }
    if !path.starts_with("/api/") {
        return send(req, 404, b"Not found".to_vec(), "text/plain", &[]);
    }
    let body: Value = if method == Method::Post {
        if req.body_length().unwrap_or(0) > 30_000_000 {
            return send_json(req, 413, &json!({"error": "Too large."}));
        }
        let mut raw = Vec::new();
        let _ = req.as_reader().take(30_000_001).read_to_end(&mut raw);
        if raw.is_empty() {
            json!({})
        } else {
            match serde_json::from_slice::<Value>(&raw) {
                Ok(v) if v.is_object() => v,
                Ok(_) => json!({}),
                Err(_) => return send_json(req, 400, &json!({"error": "Bad JSON."})),
            }
        }
    } else {
        json!({})
    };
    if !allowed(header_value(&req, "X-Token")) {
        return send_json(req, 403, &json!({"error": "Forbidden."}));
    }
    beat.store(now_secs(), Ordering::Relaxed);
    let m = if method == Method::Post { "POST" } else { "GET" };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(m, &path, &body)));
    match result {
        Ok(Ok(v)) => send_json(req, 200, &v),
        Ok(Err(e)) => {
            let (status, msg) = match e.downcast_ref::<ApiError>() {
                Some(a) => (a.status, a.message.clone()),
                None => (400, friendly(&e)),
            };
            send_json(req, status, &json!({"error": msg}))
        }
        Err(panic) => {
            let what = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            log(&format!("unhandled error on {m} {path}: {what}"));
            let file = store::data().join("app.log");
            send_json(req, 500, &json!({"error": format!("Unexpected error: {what}. Details are in {}.", file.display())}))
        }
    }
}

fn friendly(e: &anyhow::Error) -> String {
    let msg = format!("{e:#}");
    if msg.chars().count() < 1500 { msg } else { format!("{}...", msg.chars().take(1500).collect::<String>()) }
}

// ---------------------------------------------------------------- launch

fn open_window(url: &str) -> Option<std::process::Child> {
    let Some(edge) = find_edge() else {
        let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
        return None;
    };
    let profile: PathBuf = store::state_dir().join("window");
    let _ = std::fs::create_dir_all(&profile);
    std::process::Command::new(edge)
        .arg(format!("--app={url}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(["--no-first-run", "--no-default-browser-check", "--window-size=1320,900"])
        .spawn()
        .ok()
}

/// `window: false` prints the address instead of opening a window (for development).
pub fn run(window: bool) -> Result<i32> {
    store::ensure_data()?;
    store::load_env();
    let server = Server::start()?;
    log(&format!("serving on port {}, data {}", server.port, store::data().display()));
    if !window {
        println!("{}", server.url());
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }
    let mut child = if window { open_window(&server.url()) } else { None };
    let started = std::time::Instant::now();
    // Exit when the window is gone. Never while a request (a build) is running. The
    // launcher process can end while the window stays open (Edge hands the window to a
    // process it already has), and a minimized or background window sends heartbeats
    // only about once a minute, so a window counts as gone only after 90 quiet
    // seconds, or 3 minutes if its process is still alive.
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if BUSY.load(Ordering::SeqCst) > 0 {
            continue;
        }
        let quiet = server.quiet_secs();
        let closed = child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(Some(_)))) && started.elapsed() > Duration::from_secs(5);
        if (closed && quiet > 90) || quiet > 180 {
            break;
        }
    }
    server.shutdown();
    log("window closed; exiting");
    Ok(0)
}
