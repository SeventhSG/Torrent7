//! A small rolling text log beside the settings, for the "it stopped downloading" reports.

use std::{
    fs,
    io::Write,
    sync::{Mutex, OnceLock},
};

use crate::paths::DataDir;

static GATE: Mutex<()> = Mutex::new(());
static TARGET: OnceLock<DataDir> = OnceLock::new();

/// Nothing is written until the app says where, so tests never touch a real profile.
pub fn init(dir: &DataDir) {
    let _ = TARGET.set(dir.clone());
}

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
    let Some(dir) = TARGET.get() else { return };
    let _gate = GATE.lock().unwrap_or_else(|e| e.into_inner());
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
