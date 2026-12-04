//! Where Torrent7 keeps its own files. A file named `portable` next to the executable
//! keeps everything beside it instead, so the app runs from a USB stick without leaving
//! anything behind. Same places as 0.2.0, so an update finds the old data.

use std::{env, fs, path::PathBuf, sync::OnceLock};

#[derive(Clone, Debug)]
pub struct DataDir {
    pub root: PathBuf,
    pub portable: bool,
}

impl DataDir {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), portable: false }
    }

    pub fn settings(&self) -> PathBuf {
        self.root.join("settings.json")
    }
    pub fn session(&self) -> PathBuf {
        self.root.join("session.json")
    }
    pub fn torrents(&self) -> PathBuf {
        self.root.join("torrents")
    }
    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }
    pub fn log(&self) -> PathBuf {
        self.root.join("torrent7.log")
    }
    pub fn tracker_list(&self) -> PathBuf {
        self.root.join("trackers.txt")
    }
}

fn home() -> PathBuf {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default()
}

fn exe_dir() -> Option<PathBuf> {
    env::current_exe().ok()?.parent().map(PathBuf::from)
}

pub fn data_dir() -> &'static DataDir {
    static DIR: OnceLock<DataDir> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = exe_dir()
            && (dir.join("portable").is_file() || dir.join("portable.txt").is_file())
        {
            return DataDir { root: dir.join("Torrent7-data"), portable: true };
        }
        let root = if cfg!(windows) {
            env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join("AppData/Roaming"))
                .join("Torrent7")
        } else {
            env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".config"))
                .join("torrent7")
        };
        DataDir::at(root)
    })
}

pub fn default_download_dir() -> PathBuf {
    if cfg!(target_os = "linux")
        && let Ok(text) = fs::read_to_string(home().join(".config/user-dirs.dirs"))
    {
        // XDG names the folder per locale, so ask for it before guessing.
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("XDG_DOWNLOAD_DIR=") {
                let v = v.trim().trim_matches('"').replace("$HOME", &home().to_string_lossy());
                if !v.is_empty() {
                    return PathBuf::from(v);
                }
            }
        }
    }
    home().join("Downloads")
}
