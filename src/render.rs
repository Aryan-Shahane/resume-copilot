//! Render a Resume into LaTeX and HTML, build a PDF, and check the result.
//!
//! PDF: a LaTeX engine (Tectonic or pdflatex) if installed; otherwise Google Chrome (or Edge) prints the
//! HTML version, so a PDF can be built on any Windows machine with nothing extra installed.

use crate::models::Resume;
use crate::proc;
use anyhow::Result;
use minijinja::syntax::SyntaxConfig;
use minijinja::{AutoEscape, Environment, Value};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

pub const TEX_TEMPLATE: &str = include_str!("../templates/resume.tex.j2");
pub const HTML_TEMPLATE: &str = include_str!("../templates/resume.html.j2");

static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*(.+?)\*\*").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// Escape LaTeX specials so content can never inject commands; then apply **bold**.
pub fn latex_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str(r"\textbackslash{}"),
            '&' => out.push_str(r"\&"),
            '%' => out.push_str(r"\%"),
            '$' => out.push_str(r"\$"),
            '#' => out.push_str(r"\#"),
            '_' => out.push_str(r"\_"),
            '{' => out.push_str(r"\{"),
            '}' => out.push_str(r"\}"),
            '~' => out.push_str(r"\textasciitilde{}"),
            '^' => out.push_str(r"\textasciicircum{}"),
            c => out.push(c),
        }
    }
    BOLD.replace_all(&out, r"\textbf{$1}").into_owned()
}

pub fn latex_url(url: &str) -> String {
    url.replace('\\', "").replace('%', r"\%").replace('#', r"\#")
}

/// LaTeX writes an en dash as `--`; HTML needs the real character.
fn dash(text: &str) -> String {
    text.replace("--", "\u{2013}")
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&#34;").replace('\'', "&#39;")
}

fn value_str(v: &Value) -> String {
    if v.is_undefined() || v.is_none() {
        String::new()
    } else {
        v.to_string()
    }
}

pub fn render_tex(resume: &Resume) -> Result<String> {
    let mut env = Environment::new();
    env.set_syntax(
        SyntaxConfig::builder()
            .block_delimiters("((*", "*))")
            .variable_delimiters("(((", ")))")
            .comment_delimiters("((=", "=))")
            .build()?,
    );
    env.set_trim_blocks(true);
    env.set_lstrip_blocks(true);
    env.set_auto_escape_callback(|_| AutoEscape::None);
    env.add_filter("tex", |v: Value| latex_escape(&value_str(&v)));
    env.add_filter("texurl", |v: Value| latex_url(&value_str(&v)));
    env.add_template("resume.tex.j2", TEX_TEMPLATE)?;
    Ok(env.get_template("resume.tex.j2")?.render(Value::from_serialize(resume))?)
}

pub fn render_html(resume: &Resume) -> Result<String> {
    let mut env = Environment::new();
    env.set_trim_blocks(true);
    env.set_lstrip_blocks(true);
    env.set_auto_escape_callback(|_| AutoEscape::Html);
    env.add_filter("bold", |v: Value| {
        let escaped = html_escape(&dash(&value_str(&v)));
        Value::from_safe_string(BOLD.replace_all(&escaped, "<b>$1</b>").into_owned())
    });
    env.add_filter("dash", |v: Value| dash(&value_str(&v)));
    env.add_template("resume.html.j2", HTML_TEMPLATE)?;
    Ok(env.get_template("resume.html.j2")?.render(Value::from_serialize(resume))?)
}

// ---------------------------------------------------------------- compile

#[derive(Debug, Clone, Default)]
pub struct CompileResult {
    pub tex_path: PathBuf,
    pub pdf_path: Option<PathBuf>,
    pub engine: Option<String>,
    pub pages: Option<usize>,
    pub problems: Vec<String>,
    pub log_tail: String,
}

/// Tectonic on PATH, or the copy Resume Copilot keeps in its own folder (the app
/// doesn't inherit a shell's PATH).
pub fn find_tectonic() -> Option<PathBuf> {
    if let Some(p) = proc::which("tectonic") {
        return Some(p);
    }
    let local = crate::store::state_dir().join("tectonic").join("tectonic.exe");
    local.exists().then_some(local)
}

pub enum Engine {
    Tectonic(PathBuf),
    Pdflatex(PathBuf),
}

/// Prefer Tectonic (self-contained, no shell escape); fall back to pdflatex.
pub fn find_engine() -> Option<Engine> {
    find_tectonic().map(Engine::Tectonic).or_else(|| proc::which("pdflatex").map(Engine::Pdflatex))
}

fn browser_at(rel: &[&str]) -> Option<PathBuf> {
    for base in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(b) = proc::env_path(base) {
            let p = rel.iter().fold(b, |p, part| p.join(part));
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

pub fn find_edge() -> Option<PathBuf> {
    browser_at(&["Microsoft", "Edge", "Application", "msedge.exe"]).or_else(|| proc::which("msedge"))
}

pub fn find_chrome() -> Option<PathBuf> {
    browser_at(&["Google", "Chrome", "Application", "chrome.exe"]).or_else(|| proc::which("chrome"))
}

/// (path, name) of the browser that prints PDFs: Chrome first, Edge as the fallback.
pub fn find_printer() -> Option<(PathBuf, &'static str)> {
    find_chrome().map(|p| (p, "chrome")).or_else(|| find_edge().map(|p| (p, "edge")))
}

fn file_url(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/");
    let s = s.trim_start_matches("//?/");
    let encoded = percent_encoding::utf8_percent_encode(s, &percent_encoding::NON_ALPHANUMERIC)
        .to_string()
        .replace("%2F", "/")
        .replace("%3A", ":")
        .replace("%2D", "-")
        .replace("%2E", ".")
        .replace("%5F", "_");
    format!("file:///{encoded}")
}

/// Print the HTML resume to PDF with headless Chrome, or Edge if Chrome isn't installed.
pub fn print_html_to_pdf(html_path: &Path, pdf_path: &Path, max_pages: Option<usize>, expect: &[String]) -> CompileResult {
    let mut result = CompileResult { tex_path: html_path.with_extension("tex"), ..Default::default() };
    let Some((browser, name)) = find_printer() else {
        result.problems.push("No PDF engine found (install Google Chrome or Tectonic). Wrote .tex/.html only.".into());
        return result;
    };
    result.engine = Some(name.to_string());
    let label = if name == "chrome" { "Chrome" } else { "Edge" };
    let _ = std::fs::remove_file(pdf_path);
    let Ok(profile) = tempfile::tempdir() else {
        result.problems.push("Couldn't make a temporary folder.".into());
        return result;
    };
    let mut cmd = proc::command(&browser);
    cmd.args([
        "--headless=new",
        "--disable-gpu",
        "--no-first-run",
        "--disable-extensions",
        &format!("--user-data-dir={}", profile.path().display()),
        "--no-pdf-header-footer",
        &format!("--print-to-pdf={}", pdf_path.display()),
        &file_url(html_path),
    ]);
    if let Err(proc::RunError::Timeout) = proc::run(cmd, None, Duration::from_secs(90)) {
        result.problems.push(format!("{label} timed out printing the PDF."));
        return result;
    }
    if !pdf_path.exists() {
        result.problems.push(format!("{label} did not produce a PDF."));
        return result;
    }
    result.pdf_path = Some(pdf_path.to_path_buf());
    check_pdf(&mut result, max_pages, expect);
    result
}

/// Write resume.tex and resume.html, then build resume.pdf with whatever engine exists.
pub fn build_outputs(resume: &Resume, out_dir: &Path, max_pages: Option<usize>) -> Result<CompileResult> {
    std::fs::create_dir_all(out_dir)?;
    let tex_path = out_dir.join("resume.tex");
    let html_path = out_dir.join("resume.html");
    std::fs::write(&tex_path, render_tex(resume)?)?;
    std::fs::write(&html_path, render_html(resume)?)?;
    let expect: Vec<String> = resume.bullets().map(|b| b.text.replace("**", "")).collect();
    if find_engine().is_some() {
        return Ok(compile_pdf(&tex_path, max_pages, &expect));
    }
    let mut result = print_html_to_pdf(&html_path, &out_dir.join("resume.pdf"), max_pages, &expect);
    result.tex_path = tex_path;
    Ok(result)
}

pub fn compile_pdf(tex_path: &Path, max_pages: Option<usize>, expect: &[String]) -> CompileResult {
    let mut result = CompileResult { tex_path: tex_path.to_path_buf(), ..Default::default() };
    let Some(engine) = find_engine() else {
        result.problems.push("No LaTeX engine found (install Tectonic). Wrote .tex only.".into());
        return result;
    };
    let outdir = tex_path.parent().unwrap_or(Path::new("."));
    let cmd = match &engine {
        Engine::Tectonic(p) => {
            result.engine = Some(p.display().to_string());
            let mut c = proc::command(p);
            c.args(["--keep-logs", "--outdir"]).arg(outdir).arg(tex_path);
            c
        }
        Engine::Pdflatex(p) => {
            result.engine = Some("pdflatex".into());
            let mut c = proc::command(p);
            c.args(["-no-shell-escape", "-interaction=nonstopmode", "-halt-on-error", "-output-directory"]).arg(outdir).arg(tex_path);
            c
        }
    };
    let mut cmd = cmd;
    cmd.current_dir(outdir);
    let out = match proc::run(cmd, None, Duration::from_secs(180)) {
        Ok(o) => o,
        Err(proc::RunError::Timeout) => {
            result.problems.push("LaTeX compilation timed out.".into());
            return result;
        }
        Err(e) => {
            result.problems.push(format!("Couldn't start the LaTeX engine: {e}"));
            return result;
        }
    };
    let log = format!("{}{}", out.stdout, out.stderr);
    result.log_tail = log.chars().rev().take(2000).collect::<Vec<_>>().into_iter().rev().collect();
    let pdf = tex_path.with_extension("pdf");
    if !out.success() || !pdf.exists() {
        result.problems.push(format!(
            "LaTeX compilation failed (exit {}).",
            out.code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())
        ));
        return result;
    }
    result.pdf_path = Some(pdf);
    check_pdf(&mut result, max_pages, expect);
    result
}

fn normalize(text: &str) -> String {
    SPACES.replace_all(text, " ").to_lowercase()
}

/// Text that can be pulled back out of the PDF (what an applicant tracking system reads).
pub fn pdf_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    // Some fonts trip the extractor; a failed read is reported, not fatal.
    std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&bytes).ok()).ok().flatten()
}

pub fn pdf_pages(path: &Path) -> Option<usize> {
    lopdf::Document::load(path).ok().map(|d| d.get_pages().len())
}

fn check_pdf(result: &mut CompileResult, max_pages: Option<usize>, expect: &[String]) {
    let path = result.pdf_path.clone().unwrap();
    result.pages = pdf_pages(&path);
    if let (Some(max), Some(pages)) = (max_pages, result.pages) {
        if max > 0 && pages > max {
            result.problems.push(format!("PDF is {pages} pages; target is {max}."));
        }
    }
    // ATS-style check: can the text be pulled back out of the PDF?
    let Some(text) = pdf_text(&path) else {
        result.problems.push("Couldn't read the text back out of the PDF to check it.".into());
        return;
    };
    let text = normalize(&text);
    let missing: Vec<&String> =
        expect.iter().filter(|t| !text.contains(&normalize(t).chars().take(40).collect::<String>())).collect();
    if let Some(first) = missing.first() {
        result.problems.push(format!(
            "{} expected phrase(s) not extractable from the PDF, e.g. '{}'.",
            missing.len(),
            first.chars().take(60).collect::<String>()
        ));
    }
}
