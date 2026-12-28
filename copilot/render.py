"""Render a Resume into LaTeX and HTML, build a PDF, and check the result.

PDF: a LaTeX engine (Tectonic or pdflatex) if installed; otherwise Google Chrome (or Edge) prints the
HTML version, so a PDF can be built on any Windows machine with nothing extra installed.
"""
from __future__ import annotations

import logging
import re
import os
import shutil
import subprocess
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

import jinja2
import markupsafe

from .models import Resume
from .store import TEMPLATES

# pypdf warns about Computer Modern font encodings it can't fully parse; text extraction still works.
logging.getLogger("pypdf").setLevel(logging.ERROR)

_TEX_SPECIALS = {
    "\\": r"\textbackslash{}",
    "&": r"\&",
    "%": r"\%",
    "$": r"\$",
    "#": r"\#",
    "_": r"\_",
    "{": r"\{",
    "}": r"\}",
    "~": r"\textasciitilde{}",
    "^": r"\textasciicircum{}",
}
_BOLD = re.compile(r"\*\*(.+?)\*\*")


def latex_escape(text: object) -> str:
    """Escape LaTeX specials so content can never inject commands; then apply **bold**."""
    escaped = "".join(_TEX_SPECIALS.get(ch, ch) for ch in str(text))
    return _BOLD.sub(r"\\textbf{\1}", escaped)


def latex_url(url: object) -> str:
    return str(url).replace("\\", "").replace("%", r"\%").replace("#", r"\#")


def _env() -> jinja2.Environment:
    env = jinja2.Environment(
        loader=jinja2.FileSystemLoader(TEMPLATES),
        block_start_string="((*", block_end_string="*))",
        variable_start_string="(((", variable_end_string=")))",
        comment_start_string="((=", comment_end_string="=))",
        trim_blocks=True, lstrip_blocks=True,
        autoescape=False, undefined=jinja2.StrictUndefined,
    )
    env.filters["tex"] = latex_escape
    env.filters["texurl"] = latex_url
    return env


def render_tex(resume: Resume, template: str = "resume.tex.j2") -> str:
    return _env().get_template(template).render(**resume.model_dump())


def _bold_html(text: object) -> markupsafe.Markup:
    escaped = str(markupsafe.escape(_dash(text)))
    return markupsafe.Markup(_BOLD.sub(r"<b>\1</b>", escaped))


def _dash(text: object) -> str:
    """LaTeX writes an en dash as `--`; HTML needs the real character."""
    return str(text).replace("--", "\u2013")


def render_html(resume: Resume, template: str = "resume.html.j2") -> str:
    env = jinja2.Environment(loader=jinja2.FileSystemLoader(TEMPLATES), autoescape=True,
                             trim_blocks=True, lstrip_blocks=True, undefined=jinja2.StrictUndefined)
    env.filters["bold"] = _bold_html
    env.filters["dash"] = _dash
    return env.get_template(template).render(**resume.model_dump())


# ---------------------------------------------------------------- compile

@dataclass
class CompileResult:
    tex_path: Path
    pdf_path: Path | None = None
    engine: str | None = None
    pages: int | None = None
    problems: list[str] = field(default_factory=list)
    log_tail: str = ""


def find_tectonic() -> str | None:
    """Tectonic on PATH, or the copy Resume Copilot keeps in its own folder (the packaged app
    doesn't inherit a shell's PATH)."""
    found = shutil.which("tectonic")
    if found:
        return found
    local = Path(os.environ.get("LOCALAPPDATA", Path.home() / "AppData/Local")) / "ResumeCopilot" / "tectonic" / "tectonic.exe"
    return str(local) if local.exists() else None


def find_engine() -> list[str] | None:
    """Prefer Tectonic (self-contained, no shell escape); fall back to pdflatex."""
    tectonic = find_tectonic()
    if tectonic:
        return [tectonic, "--keep-logs", "--outdir", "{outdir}", "{tex}"]
    if shutil.which("pdflatex"):
        return ["pdflatex", "-no-shell-escape", "-interaction=nonstopmode",
                "-halt-on-error", "-output-directory", "{outdir}", "{tex}"]
    return None


def find_edge() -> str | None:
    for base in (os.environ.get("ProgramFiles(x86)"), os.environ.get("ProgramFiles"),
                 os.environ.get("LOCALAPPDATA")):
        if base:
            p = Path(base) / "Microsoft" / "Edge" / "Application" / "msedge.exe"
            if p.exists():
                return str(p)
    return shutil.which("msedge") or shutil.which("microsoft-edge")


def find_chrome() -> str | None:
    for base in (os.environ.get("ProgramFiles"), os.environ.get("ProgramFiles(x86)"),
                 os.environ.get("LOCALAPPDATA")):
        if base:
            p = Path(base) / "Google" / "Chrome" / "Application" / "chrome.exe"
            if p.exists():
                return str(p)
    return shutil.which("chrome") or shutil.which("google-chrome")


def find_printer() -> tuple[str, str] | None:
    """(path, name) of the browser that prints PDFs: Chrome first, Edge as the fallback."""
    if (p := find_chrome()):
        return p, "chrome"
    if (p := find_edge()):
        return p, "edge"
    return None


def print_html_to_pdf(html_path: Path, pdf_path: Path, max_pages: int | None = 1,
                      expect_text: list[str] | None = None) -> CompileResult:
    """Print the HTML resume to PDF with headless Chrome, or Edge if Chrome isn't installed."""
    result = CompileResult(tex_path=html_path.with_suffix(".tex"))
    printer = find_printer()
    if printer is None:
        result.problems.append("No PDF engine found (install Google Chrome or Tectonic). Wrote .tex/.html only.")
        return result
    browser, result.engine = printer
    label = "Chrome" if result.engine == "chrome" else "Edge"
    pdf_path.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory() as profile:  # own profile: works while the browser is open
        args = [browser, "--headless=new", "--disable-gpu", "--no-first-run", "--disable-extensions",
                f"--user-data-dir={profile}", "--no-pdf-header-footer",
                f"--print-to-pdf={pdf_path}", html_path.resolve().as_uri()]
        try:
            subprocess.run(args, capture_output=True, timeout=90)
        except subprocess.TimeoutExpired:
            result.problems.append(f"{label} timed out printing the PDF.")
            return result
    if not pdf_path.exists():
        result.problems.append(f"{label} did not produce a PDF.")
        return result
    result.pdf_path = pdf_path
    _check_pdf(result, max_pages, expect_text or [])
    return result


def build_outputs(resume: Resume, out_dir: Path, max_pages: int | None = 1) -> CompileResult:
    """Write resume.tex and resume.html, then build resume.pdf with whatever engine exists."""
    out_dir.mkdir(parents=True, exist_ok=True)
    tex_path = out_dir / "resume.tex"
    html_path = out_dir / "resume.html"
    tex_path.write_text(render_tex(resume), encoding="utf-8")
    html_path.write_text(render_html(resume), encoding="utf-8")
    expect = [b.text.replace("**", "") for _, _, b in resume.iter_bullets()]
    if find_engine() is not None:
        return compile_pdf(tex_path, max_pages=max_pages, expect_text=expect)
    result = print_html_to_pdf(html_path, out_dir / "resume.pdf", max_pages, expect)
    result.tex_path = tex_path
    return result


def compile_pdf(tex_path: Path, max_pages: int | None = 1,
                expect_text: list[str] | None = None) -> CompileResult:
    result = CompileResult(tex_path=tex_path)
    cmd = find_engine()
    if cmd is None:
        result.problems.append("No LaTeX engine found (install Tectonic). Wrote .tex only.")
        return result
    result.engine = cmd[0]
    args = [a.format(outdir=str(tex_path.parent), tex=str(tex_path)) for a in cmd]
    try:
        proc = subprocess.run(args, capture_output=True, text=True, timeout=180,
                              cwd=tex_path.parent)
    except subprocess.TimeoutExpired:
        result.problems.append("LaTeX compilation timed out.")
        return result
    result.log_tail = (proc.stdout + proc.stderr)[-2000:]
    pdf = tex_path.with_suffix(".pdf")
    if proc.returncode != 0 or not pdf.exists():
        result.problems.append(f"LaTeX compilation failed (exit {proc.returncode}).")
        return result
    result.pdf_path = pdf
    _check_pdf(result, max_pages, expect_text or [])
    return result


def _check_pdf(result: CompileResult, max_pages: int | None, expect_text: list[str]) -> None:
    try:
        from pypdf import PdfReader
    except ImportError:
        result.problems.append("pypdf not installed; skipped page-count and text checks.")
        return
    reader = PdfReader(str(result.pdf_path))
    result.pages = len(reader.pages)
    if max_pages and result.pages > max_pages:
        result.problems.append(f"PDF is {result.pages} pages; target is {max_pages}.")
    # ATS-style check: can the text be pulled back out of the PDF?
    text = re.sub(r"\s+", " ", " ".join(p.extract_text() or "" for p in reader.pages)).lower()
    missing = [t for t in expect_text if re.sub(r"\s+", " ", t).lower()[:40] not in text]
    if missing:
        result.problems.append(
            f"{len(missing)} expected phrase(s) not extractable from the PDF, e.g. {missing[0][:60]!r}.")
