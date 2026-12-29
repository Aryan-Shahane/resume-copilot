//! A `dlltool` for the Rust GNU toolchain on a machine without MinGW.
//!
//! rustc calls dlltool to make import libraries for `raw-dylib` imports. The toolchain's own
//! dlltool needs an assembler it doesn't ship. LLVM's dlltool works, but GNU ld mis-merges its
//! import tables with MinGW's when both name the same DLL (kernel32 slots left unbound, so the
//! exe crashes calling CloseHandle). So: when the toolchain ships MinGW's import library for the
//! DLL, hand that back; otherwise use LLVM's. A function missing from MinGW's library fails the
//! link loudly, never at runtime.
//!
//! Build: rustc -O tools/dlltool-shim.rs -o %USERPROFILE%/.cargo/tools/dlltool-shim.exe
use std::path::PathBuf;
use std::process::{exit, Command};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let (Some(dll), Some(out)) = (get("-D"), get("-l")) else {
        eprintln!("dlltool-shim: expected -D <dll> and -l <output>");
        exit(2);
    };
    let tools = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let sysroot = PathBuf::from(std::env::var("USERPROFILE").unwrap())
        .join(".rustup/toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu/lib/self-contained");
    let stem = dll.to_lowercase().trim_end_matches(".dll").to_string();
    let mingw = sysroot.join(format!("lib{stem}.a"));
    if mingw.exists() {
        std::fs::copy(&mingw, &out).expect("copy import library");
        return;
    }
    // LLVM's dlltool takes -d/-D/-l/-m; drop the GNU-only flags rustc adds.
    let mut keep = vec![];
    for flag in ["-d", "-D", "-l", "-m"] {
        if let Some(v) = get(flag) {
            keep.push(flag.to_string());
            keep.push(v);
        }
    }
    let status = Command::new(tools.join("llvm-dlltool.exe")).args(&keep).status().expect("run llvm-dlltool");
    exit(status.code().unwrap_or(1));
}
