//! ResumeCopilot.exe: with no arguments it opens the desktop app; with a command it runs the CLI.
// A windowed app (no console flashes up when you double-click it). The CLI reattaches to the
// console it was started from.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if !args.is_empty() {
        // SAFETY: plain Win32 call with a constant argument.
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
    }
    // Windows gives the main thread 1 MB of stack; YAML parsing and PDF work need more.
    let code = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || copilot::cli::main(&args))
        .expect("couldn't start")
        .join()
        .unwrap_or(101);
    std::process::exit(code);
}
