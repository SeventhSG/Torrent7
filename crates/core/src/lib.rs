//! Torrent7 without a window or an engine: formatting, input recognition, the queue,
//! schedules, settings and the session file. All of it is testable headless.

pub mod format;
pub mod input;
pub mod log;
pub mod paths;
pub mod policy;
pub mod safety;
pub mod session;
pub mod settings;
pub mod speed;
pub mod trackers;

use std::{fs, io, path::Path};

/// Writes beside the target and swaps it in, so a crash or a power cut mid write leaves
/// the previous file rather than half of a new one.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    fs::write(&temp, contents)?;
    fs::rename(&temp, path)
}
