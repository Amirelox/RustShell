use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Opt-in diagnostics: set `RUSTSHELL_TRACE=1` to append shell events to
/// `%TEMP%\rustshell.log`. Kept in the shipped binary because it is the only
/// way to debug AppBar / tray problems that depend on a live shell.
pub fn init() {
    if std::env::var_os("RUSTSHELL_TRACE").is_some() {
        ENABLED.store(true, Ordering::Relaxed);
        line("--- trace start ---");
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn line(message: &str) {
    if !enabled() {
        return;
    }
    let path = std::env::temp_dir().join("rustshell.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}
