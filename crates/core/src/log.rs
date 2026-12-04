//! A small rolling text log beside the settings, for the "it stopped downloading" reports.

use std::{fs, io::Write, sync::Mutex};

use crate::paths::data_dir;

static GATE: Mutex<()> = Mutex::new(());

pub fn info(message: &str) {
    write("info", message)
}
pub fn warn(message: &str) {
    write("warn", message)
}
pub fn error(message: &str) {
    write("error", message)
}

fn write(level: &str, message: &str) {
    // Tests exercise error paths; they must not write into the real profile.
    if cfg!(test) {
        return;
    }
    let _gate = GATE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = data_dir();
    let file = dir.log();
    // A log that cannot be written is not worth stopping a download over.
    let _ = fs::create_dir_all(&dir.root);
    if fs::metadata(&file).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = fs::rename(&file, file.with_extension("log.old"));
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&file) {
        // Names from torrents reach the log, so keep each entry to its own line.
        let message = message.replace(['\r', '\n'], " ");
        let _ = writeln!(f, "{} {level:<5} {message}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}
