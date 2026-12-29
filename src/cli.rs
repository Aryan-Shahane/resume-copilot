//! Command line: `ResumeCopilot <command>`. With no command, opens the desktop app.
//!
//!   app                           open the desktop app
//!   check                         lint history.yaml and preferences.yaml
//!   tailor <job.txt> [...]        build a resume for a job from your history
//!   render <application>          rebuild .tex/.html/.pdf after editing resume.yaml
//!   status <application> <stage>  record application progress
//!   spotlight add|list|stats|learn  reference resumes and the practices learned from them

use crate::{service, spotlight, store};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const USAGE: &str = "Resume Copilot

Usage: ResumeCopilot [command]

  (no command)                    open the desktop app
  check                           lint history.yaml and preferences.yaml
  tailor <job.txt> [--company C] [--title T] [--url U] [--model M] [--dry-run | --reply FILE] [--force]
                                  build a resume for a job posting from your history
  render <application>            rebuild .tex/.html/.pdf after editing resume.yaml
  status <application> <stage> [--note N]
                                  record application progress (submitted, oa, interview, ...)
  spotlight add <files...> | list | stats | learn [--dry-run | --reply FILE]
                                  reference resumes and the practices learned from them
";

/// Flags and positional arguments, parsed by hand (the CLI is small).
struct Args {
    positional: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

impl Args {
    fn parse(argv: &[String], valued: &[&str]) -> Args {
        let (mut positional, mut flags) = (vec![], vec![]);
        let mut it = argv.iter();
        while let Some(a) = it.next() {
            if let Some(name) = a.strip_prefix("--") {
                if let Some((k, v)) = name.split_once('=') {
                    flags.push((k.to_string(), Some(v.to_string())));
                } else if valued.contains(&name) {
                    flags.push((name.to_string(), it.next().cloned()));
                } else {
                    flags.push((name.to_string(), None));
                }
            } else {
                positional.push(a.clone());
            }
        }
        Args { positional, flags }
    }
    fn get(&self, name: &str) -> Option<&str> {
        self.flags.iter().find(|(k, _)| k == name).and_then(|(_, v)| v.as_deref())
    }
    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(k, _)| k == name)
    }
}

fn print_result(app_dir: &Path, r: &Value) {
    let list = |k: &str| r[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    println!("Application folder: {}", app_dir.display());
    println!("  chose: {}", list("entries"));
    println!("  bullets: {} kept ({} flagged), {} dropped", r["bullets_kept"], r["flagged"], r["bullets_dropped"]);
    println!("  gaps: {} unmet requirement(s)", r["gaps"].as_array().map(Vec::len).unwrap_or(0));
    match r["pdf"].as_str() {
        Some(pdf) => println!("  pdf: {pdf} ({} page(s), via {})", r["pages"], r["engine"].as_str().unwrap_or("?")),
        None => println!("  pdf: not built"),
    }
    for p in r["problems"].as_array().into_iter().flatten() {
        println!("  ! {}", p.as_str().unwrap_or(""));
    }
    println!("  review: {}", app_dir.join("changes.md").display());
}

fn cmd_check() -> Result<i32> {
    let c = service::check()?;
    let list = |k: &str| c[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(String::from).collect::<Vec<_>>()).unwrap_or_default();
    println!("data folder: {}", c["data"].as_str().unwrap_or(""));
    let archived = list("archived");
    if !archived.is_empty() {
        println!("never placed on a resume (kind not in layout): {}", archived.join(", "));
    }
    let u = list("unverified");
    let detail = if u.is_empty() { String::new() } else { format!(": {}", u.join(", ")) };
    println!("entries: {}, facts: {} ({} unverified{detail})", c["entries"], c["facts"], u.len());
    println!("spotlight: {} reference(s), {} practice(s)", spotlight::reference_paths().len(), spotlight::load_practices().len());
    let problems = list("problems");
    for p in &problems {
        println!("  ! {p}");
    }
    if problems.is_empty() {
        println!("OK");
        Ok(0)
    } else {
        println!("{} problem(s)", problems.len());
        Ok(1)
    }
}

fn cmd_tailor(a: &Args) -> Result<i32> {
    let Some(job) = a.positional.first() else { bail!("tailor needs a job posting file") };
    let job_path = PathBuf::from(job);
    let text = store::read_text(&job_path)?;
    let stem = job_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let draft = service::new_application(
        &text,
        service::NewApp { company: a.get("company"), title: a.get("title"), url: a.get("url"), label: Some(&stem), force: a.has("force") },
    )?;
    if a.has("dry-run") {
        let mut meta = service::read_meta(&draft.app_dir)?;
        meta["writer"] = json!({"mode": "dry-run"});
        service::write_meta(&draft.app_dir, &meta)?;
        println!("Dry run: wrote {} and writer_schema.json.", draft.app_dir.join("prompt.md").display());
        println!("Paste the prompt into any chat model, ask for JSON matching the schema, save it, then run");
        println!("the same command with --reply <file.json> --force instead of --dry-run.");
        return Ok(0);
    }
    let (output, info) = if let Some(reply) = a.get("reply") {
        (service::parse_reply(&store::read_text(Path::new(reply))?)?, json!({"mode": "file", "source": reply}))
    } else {
        println!("Calling writer...");
        service::run_writer(&draft, a.get("model"), None)?
    };
    print_result(&draft.app_dir, &service::finish(&draft.app_dir, &output, info)?);
    Ok(0)
}

fn cmd_render(a: &Args) -> Result<i32> {
    let Some(target) = a.positional.first() else { bail!("render needs an application folder") };
    let mut dir = PathBuf::from(target);
    if dir.extension().is_some_and(|e| e == "yaml" || e == "yml") {
        dir = dir.parent().unwrap_or(Path::new(".")).to_path_buf();
    }
    let r = service::rerender(&dir)?;
    println!("  tex: {}", r.tex_path.display());
    if let Some(pdf) = &r.pdf_path {
        println!("  pdf: {} ({} page(s), via {})", pdf.display(), r.pages.unwrap_or(0), r.engine.as_deref().unwrap_or("?"));
    }
    for p in &r.problems {
        println!("  ! {p}");
    }
    Ok(0)
}

fn cmd_status(a: &Args) -> Result<i32> {
    let (Some(app), Some(stage)) = (a.positional.first(), a.positional.get(1)) else { bail!("status needs <application> <stage>") };
    let meta = service::set_status(Path::new(app), stage, a.get("note"))?;
    println!("{}: {stage}", meta["label"].as_str().unwrap_or(""));
    Ok(0)
}

fn cmd_spotlight(a: &Args) -> Result<i32> {
    match a.positional.first().map(String::as_str) {
        Some("add") => {
            for f in &a.positional[1..] {
                let p = spotlight::add_reference_file(Path::new(f))?;
                let n = spotlight::bullets_of(&store::read_text(&p)?).len();
                println!("added {} ({n} bullets found)", p.file_name().unwrap_or_default().to_string_lossy());
            }
        }
        Some("list") => {
            for p in spotlight::reference_paths() {
                let n = spotlight::bullets_of(&store::read_text(&p)?).len();
                println!("{}: {n} bullets", p.file_stem().unwrap_or_default().to_string_lossy());
            }
            let practices = spotlight::load_practices();
            println!("{}", if practices.is_empty() { "no practices yet" } else { "practices:" });
            for p in practices {
                println!("  - {p}");
            }
        }
        Some("stats") => println!("{}", serde_json::to_string_pretty(&spotlight::style_stats(&spotlight::load_references()))?),
        Some("learn") => {
            if a.has("dry-run") {
                let out = store::data().join("spotlight_prompt.md");
                std::fs::write(&out, service::learn_paste_prompt()?)?;
                println!("Wrote {}. Paste it into a chat model, save the JSON reply, then: spotlight learn --reply <file>", out.display());
                return Ok(0);
            }
            let r = match a.get("reply") {
                Some(f) => service::save_learned(&service::parse_practices_reply(&store::read_text(Path::new(f))?)?, None)?,
                None => service::learn_practices(a.get("model"))?,
            };
            println!("saved {} practice(s) to {}", r["practices"].as_array().map(Vec::len).unwrap_or(0), store::practices_file().display());
            for p in r["rejected"].as_array().into_iter().flatten() {
                println!("  rejected: {}", p.as_str().unwrap_or(""));
            }
        }
        _ => bail!("spotlight needs one of: add, list, stats, learn"),
    }
    Ok(0)
}

pub fn main(argv: &[String]) -> i32 {
    if let Err(e) = store::ensure_data() {
        eprintln!("error: {e:#}");
        return 1;
    }
    store::load_env();
    let Some(cmd) = argv.first() else {
        return crate::app::run(true).unwrap_or_else(|e| {
            eprintln!("error: {e:#}");
            1
        });
    };
    let rest = &argv[1..];
    let valued = ["company", "title", "url", "model", "reply", "note"];
    let result = match cmd.as_str() {
        "app" => crate::app::run(!rest.iter().any(|a| a == "--no-window")),
        "check" => cmd_check(),
        "tailor" => cmd_tailor(&Args::parse(rest, &valued)),
        "render" => cmd_render(&Args::parse(rest, &valued)),
        "status" => cmd_status(&Args::parse(rest, &valued)),
        "spotlight" => cmd_spotlight(&Args::parse(rest, &valued)),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => {
            eprint!("unknown command '{other}'\n\n{USAGE}");
            Ok(2)
        }
    };
    result.unwrap_or_else(|e| {
        eprintln!("error: {e:#}");
        1
    })
}
