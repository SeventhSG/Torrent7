//! What counts as a program, and what counts as a program dressed up as something else.

use std::path::Path;

/// Files that run code when opened. These are what malware in torrents hides in.
const PROGRAMS: &[&str] = &[
    "exe", "msi", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse", "wsf",
    "hta", "jar", "lnk", "dll", "reg", "cpl", "msc", "apk", "sh", "appimage", "deb", "rpm", "run",
    // Shortcuts and installers that run something when opened.
    "url", "desktop", "chm", "scf", "wsh", "ws", "msp", "msix", "appx", "application", "appref-ms",
    "settingcontent-ms",
    // Run by an interpreter or add-in host that may well be installed.
    "py", "pyw", "pyz", "pyzw", "vb", "sct", "wsc", "xll", "inf", "diagcab", "appxbundle",
    "msixbundle", "library-ms", "searchconnector-ms",
];

const MEDIA: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "mp3", "flac", "wav", "jpg", "png", "pdf", "epub", "txt", "srt",
];

fn has_extension(path: &Path, list: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| list.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Windows ignores trailing dots and spaces, so "a.exe . " still runs.
fn trimmed(path: &str) -> &Path {
    Path::new(path.trim_end_matches(['.', ' ']))
}

pub fn is_program(path: &str) -> bool {
    has_extension(trimmed(path), PROGRAMS)
}

/// "movie.mp4.exe", the oldest trick there is.
pub fn is_disguised(path: &str) -> bool {
    is_program(path) && trimmed(path).file_stem().is_some_and(|s| has_extension(Path::new(s), MEDIA))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs() {
        assert!(is_program("Game/setup.exe"));
        assert!(is_program("Game/setup.EXE. "));
        assert!(!is_program("Film/movie.mkv"));
        assert!(is_program("tool.pyw") && is_program("addin.XLL"));
        assert!(is_disguised("Film/movie.mp4.exe"));
        assert!(!is_disguised("setup.exe"));
    }
}
