//! What Torrent7 remembers about each torrent between runs. The engine's resume data
//! covers which pieces are on disk; this covers what the user asked for.

use std::{collections::BTreeMap, fs, io};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{log, paths::DataDir, write_atomic};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Priority {
    DoNotDownload,
    Lowest,
    Low,
    #[default]
    Normal,
    High,
    Highest,
    Immediate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanVerdict {
    Clean,
    Threat,
    Unavailable,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub torrent_file: Option<String>,
    pub magnet: Option<String>,
    pub save_dir: String,
    /// The user's intent. The queue decides whether it is actually moving.
    pub wants_to_run: bool,
    pub forced: bool,
    pub sequential: bool,
    #[serde(rename = "DownLimitKiB")]
    pub down_limit_kib: i64,
    #[serde(rename = "UpLimitKiB")]
    pub up_limit_kib: i64,
    pub added_utc: DateTime<Utc>,
    pub completed_utc: Option<DateTime<Utc>>,
    /// All time payload bytes, so the ratio survives a restart.
    pub downloaded: i64,
    pub uploaded: i64,
    /// Files changed from Normal, keyed by their path inside the torrent's own folder,
    /// with the platform's separator, as 0.2.0 stored them.
    pub file_priorities: BTreeMap<String, Priority>,
    pub scan_verdict: Option<ScanVerdict>,
    pub scan_message: Option<String>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            torrent_file: None,
            magnet: None,
            save_dir: String::new(),
            wants_to_run: true,
            forced: false,
            sequential: false,
            down_limit_kib: 0,
            up_limit_kib: 0,
            added_utc: Utc::now(),
            completed_utc: None,
            downloaded: 0,
            uploaded: 0,
            file_priorities: BTreeMap::new(),
            scan_verdict: None,
            scan_message: None,
        }
    }
}

pub fn load(dir: &DataDir) -> Vec<Record> {
    let Ok(text) = fs::read_to_string(dir.session()) else { return Vec::new() };
    match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(records) => records,
        Err(e) => {
            // Keep the unreadable file for the user rather than overwriting their list on next save.
            log::error(&format!("session.json unreadable, kept as session.json.bad: {e}"));
            let _ = fs::copy(dir.session(), dir.root.join("session.json.bad"));
            Vec::new()
        }
    }
}

pub fn save(dir: &DataDir, records: &[Record]) -> io::Result<()> {
    fs::create_dir_all(&dir.root)?;
    write_atomic(&dir.session(), &serde_json::to_string_pretty(records)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_0_2_0_wrote() {
        let json = r#"[{
          "Id": "0123456789abcdef0123456789abcdef01234567", "Name": "Loopback", "TorrentFile": null,
          "Magnet": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567", "SaveDir": "C:\\dl",
          "WantsToRun": false, "Forced": false, "Sequential": true, "DownLimitKiB": 5, "UpLimitKiB": 6,
          "AddedUtc": "2026-10-22T18:20:47.1234567Z", "CompletedUtc": null, "Downloaded": 10, "Uploaded": 20,
          "FilePriorities": { "skip-me.bin": "DoNotDownload" }, "ScanVerdict": "Clean", "ScanMessage": "ok"
        }]"#;
        let records: Vec<Record> = serde_json::from_str(json).unwrap();
        let r = &records[0];
        assert!(!r.wants_to_run && r.sequential);
        assert_eq!((r.down_limit_kib, r.up_limit_kib), (5, 6));
        assert_eq!(r.file_priorities["skip-me.bin"], Priority::DoNotDownload);
        assert_eq!(r.scan_verdict, Some(ScanVerdict::Clean));
        let out = serde_json::to_string(&records).unwrap();
        assert!(out.contains("\"DownLimitKiB\":5") && out.contains("\"FilePriorities\""));
    }
}
