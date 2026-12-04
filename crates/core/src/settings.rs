//! Everything the user can change. Limits are KiB/s and 0 means unlimited. The JSON
//! field names are the ones 0.2.0 wrote.

use std::{collections::hash_map::RandomState, fs, hash::BuildHasher, io};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{
    paths::{DataDir, default_download_dir},
    write_atomic,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncryptionMode {
    #[default]
    Prefer,
    Require,
    Allow,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub download_dir: String,
    pub show_add_dialog: bool,
    pub start_immediately: bool,
    pub listen_port: u32,
    #[serde(rename = "DownloadLimitKiB")]
    pub download_limit_kib: i64,
    #[serde(rename = "UploadLimitKiB")]
    pub upload_limit_kib: i64,
    pub slow_mode: bool,
    #[serde(rename = "SlowDownloadLimitKiB")]
    pub slow_download_limit_kib: i64,
    #[serde(rename = "SlowUploadLimitKiB")]
    pub slow_upload_limit_kib: i64,
    pub schedule_enabled: bool,
    pub schedule_from_minute: i64,
    pub schedule_to_minute: i64,
    pub max_connections: i64,
    pub max_connections_per_torrent: i64,
    pub max_half_open: i64,
    pub max_active_downloads: i64,
    #[serde(rename = "DiskCacheMiB")]
    pub disk_cache_mib: i64,
    pub tracker_boost: bool,
    pub dht: bool,
    pub local_peer_discovery: bool,
    pub port_forwarding: bool,
    pub encryption: EncryptionMode,
    /// Stop seeding a finished torrent at this share ratio. 0 keeps seeding.
    pub seed_ratio_limit: f64,
    /// When every download has finished: 0 nothing, 1 quit, 2 sleep, 3 shut down.
    pub finished_action: u32,
    pub watch_folder: Option<String>,
    pub watch_clipboard: bool,
    pub notify_on_complete: bool,
    /// Closing the window keeps transfers going from the tray instead of quitting.
    pub close_to_tray: bool,
    pub scan_downloads: bool,
    pub virus_total_key: Option<String>,
    pub measured_down_bps: i64,
    pub measured_up_bps: i64,
    /// The last few speed test results, newest first.
    pub speed_tests: Vec<SpeedTestEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SpeedTestEntry {
    pub when_utc: Timestamp,
    pub down_bps: i64,
    pub up_bps: i64,
    pub latency_ms: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: default_download_dir().to_string_lossy().into_owned(),
            show_add_dialog: true,
            start_immediately: true,
            listen_port: 0,
            download_limit_kib: 0,
            upload_limit_kib: 0,
            slow_mode: false,
            slow_download_limit_kib: 2048,
            slow_upload_limit_kib: 256,
            schedule_enabled: false,
            schedule_from_minute: 9 * 60,
            schedule_to_minute: 23 * 60,
            max_connections: 500,
            max_connections_per_torrent: 150,
            max_half_open: 64,
            max_active_downloads: 5,
            disk_cache_mib: 64,
            tracker_boost: true,
            dht: true,
            local_peer_discovery: true,
            port_forwarding: true,
            encryption: EncryptionMode::Prefer,
            seed_ratio_limit: 0.0,
            finished_action: 0,
            watch_folder: None,
            watch_clipboard: true,
            notify_on_complete: true,
            close_to_tray: true,
            scan_downloads: true,
            virus_total_key: None,
            measured_down_bps: 0,
            measured_up_bps: 0,
            speed_tests: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load(dir: &DataDir) -> Self {
        fs::read_to_string(dir.settings())
            .ok()
            .and_then(|text| serde_json::from_str::<Self>(text.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
            .normalised()
    }

    pub fn save(&self, dir: &DataDir) -> io::Result<()> {
        fs::create_dir_all(&dir.root)?;
        write_atomic(&dir.settings(), &serde_json::to_string_pretty(self)?)
    }

    /// Pulls hand edited or older files back into range.
    pub fn normalised(mut self) -> Self {
        if !(1024..=65535).contains(&self.listen_port) {
            // RandomState is seeded from the OS, which is plenty for picking a port.
            self.listen_port = 49160 + (RandomState::new().hash_one(0u8) % (65000 - 49160)) as u32;
        }
        if self.download_dir.trim().is_empty() {
            self.download_dir = default_download_dir().to_string_lossy().into_owned();
        }
        // The engine counts bytes in a 32 bit int, so cap limits where that still holds.
        let cap = i64::from(i32::MAX) / 1024;
        for v in [
            &mut self.download_limit_kib,
            &mut self.upload_limit_kib,
            &mut self.slow_download_limit_kib,
            &mut self.slow_upload_limit_kib,
        ] {
            *v = (*v).clamp(0, cap);
        }
        self.max_connections = self.max_connections.clamp(20, 4000);
        self.max_connections_per_torrent = self.max_connections_per_torrent.clamp(5, self.max_connections);
        self.max_half_open = self.max_half_open.clamp(4, 500);
        self.max_active_downloads = self.max_active_downloads.clamp(1, 100);
        self.disk_cache_mib = self.disk_cache_mib.clamp(0, 1024);
        self.schedule_from_minute = self.schedule_from_minute.clamp(0, 24 * 60 - 1);
        self.schedule_to_minute = self.schedule_to_minute.clamp(0, 24 * 60 - 1);
        self.seed_ratio_limit = self.seed_ratio_limit.max(0.0);
        if self.finished_action > 3 {
            self.finished_action = 0;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises() {
        let s = |f: fn(&mut Settings)| {
            let mut s = Settings::default();
            f(&mut s);
            s.normalised()
        };
        assert!((1024..=65535).contains(&s(|s| s.listen_port = 5).listen_port));
        assert_eq!(s(|s| s.max_connections = 1).max_connections, 20);
        assert_eq!(s(|s| s.download_limit_kib = -5).download_limit_kib, 0);
        assert_eq!(s(|s| s.max_active_downloads = 0).max_active_downloads, 1);
    }

    #[test]
    fn round_trips() {
        let dir = DataDir::at(std::env::temp_dir().join(format!("t7-settings-{}", std::process::id())));
        let saved = Settings {
            download_limit_kib: 4321,
            seed_ratio_limit: 1.5,
            encryption: EncryptionMode::Require,
            watch_clipboard: false,
            ..Settings::default()
        }
        .normalised();
        saved.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), saved);
        std::fs::remove_dir_all(&dir.root).unwrap();
    }

    #[test]
    fn reads_what_0_2_0_wrote() {
        let json = r#"{
          "DownloadDir": "D:\\Torrents", "ListenPort": 51234, "DownloadLimitKiB": 10,
          "SlowUploadLimitKiB": 77, "DiskCacheMiB": 128, "Encryption": "Allow",
          "WatchFolder": null, "VirusTotalKey": null, "MeasuredDownBps": 94000000,
          "SpeedTests": [{ "WhenUtc": "2026-10-22T18:20:47.1234567Z", "DownBps": 1, "UpBps": 2, "LatencyMs": 12.5 }],
          "SomethingNewer": 1
        }"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(
            (s.listen_port, s.download_limit_kib, s.slow_upload_limit_kib, s.disk_cache_mib),
            (51234, 10, 77, 128)
        );
        assert_eq!(s.encryption, EncryptionMode::Allow);
        assert_eq!(s.speed_tests[0].latency_ms, 12.5);
        let out = serde_json::to_string(&s).unwrap();
        for name in ["DownloadLimitKiB", "DiskCacheMiB", "VirusTotalKey", "MeasuredDownBps", "CloseToTray"] {
            assert!(out.contains(&format!("\"{name}\"")), "{name} missing");
        }
    }
}
