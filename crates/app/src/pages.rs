//! The details panel, the settings page, the speed test and making a torrent.

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use t7_core::{
    format,
    session::Priority,
    settings::{EncryptionMode, Settings, SpeedTestEntry},
    speed::SpeedTestResult,
};
use t7_engine::{create_torrent_file, service::AddRequest, service::relative_path};
use t7_net::speedtest::{self, Phase, Progress};

use crate::{
    Fact, FileRow, HistoryRow, PeerRow, SettingsData, TrackerRow,
    app::{App, later, sync},
    platform, view,
};

#[derive(Default)]
pub struct SpeedRun {
    cancel: Option<Arc<AtomicBool>>,
    result: Option<SpeedTestResult>,
    down: Vec<u64>,
    up: Vec<u64>,
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn pick_folder(app: &App, title: &str, start: &str, then: impl FnOnce(&mut App, String) + 'static) {
    let picked = rfd::AsyncFileDialog::new()
        .set_title(title)
        .set_directory(start)
        .set_parent(&app.ui.window().window_handle())
        .pick_folder();
    let _ = slint::spawn_local(async move {
        if let Some(folder) = picked.await {
            let folder = folder.path().to_string_lossy().into_owned();
            crate::app::with(|app| then(app, folder));
        }
    });
}

impl App {
    // ------------------------------------------------------------------ details

    /// `fresh` when a different torrent or tab is shown, which resets what the user edits.
    pub fn refresh_details(&mut self, fresh: bool) {
        let id = match self.selection.as_slice() {
            [one] => one.clone(),
            _ => {
                self.ui.set_show_details(false);
                return;
            }
        };
        let Some(entry) = self.service.entry(&id) else {
            self.ui.set_show_details(false);
            return;
        };
        let ui = &self.ui;
        ui.set_show_details(true);
        ui.set_details_name(entry.name().into());
        if fresh {
            ui.set_details_sequential(entry.record.sequential);
            ui.set_details_down_limit(entry.record.down_limit_kib.to_string().into());
            ui.set_details_up_limit(entry.record.up_limit_kib.to_string().into());
        }
        match ui.get_details_tab() {
            0 => {
                let meta = entry.meta.as_ref();
                let mut facts: Vec<(&str, String)> = Vec::new();
                if let Some(m) = meta {
                    facts.push(("Size", format::size(m.total_size.max(0) as u64)));
                    facts.push(("Pieces", format!("{} of {}", m.pieces, format::size(m.piece_length.max(0) as u64))));
                    let kind = match (m.private_torrent, m.files.len()) {
                        (true, _) => "Private".to_string(),
                        (false, 1) => "Single file".to_string(),
                        (false, n) => format!("{n} files"),
                    };
                    facts.push(("Type", kind));
                }
                facts.push(("Downloaded", format::size(entry.record.downloaded.max(0) as u64)));
                facts.push(("Uploaded", format::size(entry.record.uploaded.max(0) as u64)));
                facts.push(("Share ratio", format::ratio(entry.ratio())));
                facts.push(("Added", view::added_text(entry)));
                if let Some(done) = entry.record.completed_utc {
                    let local = done.to_zoned(jiff::tz::TimeZone::system());
                    facts.push(("Completed", local.strftime("%Y-%m-%d %H:%M").to_string()));
                }
                facts.push(("Saved in", entry.record.save_dir.clone()));
                facts.push(("Info hash", id.clone()));
                if let Some(scan) = entry.record.scan_message.clone() {
                    facts.push(("Virus scan", scan));
                }
                if let Some(error) = entry.error.clone() {
                    facts.push(("Error", error));
                }
                if let Some(m) = meta.filter(|m| !m.comment.is_empty()) {
                    facts.push(("Comment", m.comment.chars().take(300).collect()));
                }
                let facts = facts.into_iter().map(|(l, v)| Fact { label: l.into(), value: v.into() }).collect();
                sync(ui.get_facts(), facts, |m| ui.set_facts(m));
                let pieces = self.service.piece_map(&id);
                let have = pieces.iter().filter(|p| **p != 0).count();
                ui.set_piece_summary(if pieces.is_empty() {
                    "Nothing on disk yet".into()
                } else {
                    format!("{have} of {} pieces", pieces.len()).into()
                });
                sync(ui.get_pieces(), view::piece_buckets(&pieces, 160), |m| ui.set_pieces(m));
            }
            1 => {
                let rows = match &entry.meta {
                    Some(meta) => self
                        .service
                        .files(&id)
                        .into_iter()
                        .map(|f| {
                            let path = relative_path(meta, &f.path);
                            // What was chosen, which the engine applies a moment later.
                            let chosen = entry.record.file_priorities.get(&path).copied().unwrap_or(Priority::Normal);
                            let share = if f.size > 0 { f.done as f64 / f.size as f64 } else { 1.0 };
                            FileRow {
                                path: path.as_str().into(),
                                name: path.as_str().into(),
                                size: format::size(f.size.max(0) as u64).into(),
                                progress: share as f32,
                                percent: format::percent(share * 100.0).into(),
                                priority: match chosen {
                                    Priority::Lowest | Priority::Low => 0,
                                    Priority::DoNotDownload | Priority::Normal => 1,
                                    Priority::High | Priority::Highest | Priority::Immediate => 2,
                                },
                                include: chosen != Priority::DoNotDownload,
                            }
                        })
                        .collect(),
                    None => Vec::new(),
                };
                sync(ui.get_files(), rows, |m| ui.set_files(m));
            }
            2 => {
                let speed = |v: i32| if v > 0 { format::speed(v as u64) } else { String::new() };
                let rows = self
                    .service
                    .peers(&id)
                    .into_iter()
                    .map(|p| {
                        let mut notes = Vec::new();
                        if p.web_seed {
                            notes.push("web seed");
                        }
                        notes.push(if p.incoming { "incoming" } else { "outgoing" });
                        if p.encrypted {
                            notes.push("encrypted");
                        }
                        if p.utp {
                            notes.push("uTP");
                        }
                        PeerRow {
                            address: p.address.into(),
                            client: p.client.into(),
                            down: speed(p.down_rate).into(),
                            up: speed(p.up_rate).into(),
                            has: format!("{:.0}%", f64::from(p.progress) * 100.0).into(),
                            notes: notes.join(", ").into(),
                        }
                    })
                    .collect();
                sync(ui.get_peers(), rows, |m| ui.set_peers(m));
            }
            _ => {
                let rows = self
                    .service
                    .trackers(&id)
                    .into_iter()
                    .map(|t| TrackerRow {
                        url: t.url.into(),
                        status: if t.updating { "Asking" } else if t.working { "Working" } else if t.message.is_empty() { "Waiting" } else { "Not reached" }.into(),
                        seeds: SharedString::new(),
                        peers: SharedString::new(),
                        message: t.message.into(),
                    })
                    .collect();
                sync(ui.get_trackers(), rows, |m| ui.set_trackers(m));
            }
        }
    }

    pub fn set_torrent_limits(&mut self) {
        let Some(id) = self.selection.first().cloned() else { return };
        let read = |text: SharedString| text.trim().parse::<i64>().unwrap_or(0).clamp(0, i64::from(i32::MAX) / 1024);
        let (down, up) = (read(self.ui.get_details_down_limit()), read(self.ui.get_details_up_limit()));
        self.service.set_limits(&id, down, up);
        self.ui.set_details_down_limit(down.to_string().into());
        self.ui.set_details_up_limit(up.to_string().into());
        self.ui.invoke_focus_keys();
        self.toast("Limits set", "For this torrent.", false);
    }

    // ------------------------------------------------------------------ settings

    pub fn load_settings(&mut self) {
        let s = &self.service.settings;
        let text = |v: i64| SharedString::from(v.to_string());
        let clock = |m: i64| SharedString::from(format::clock_minute(m.clamp(0, 1439) as u32));
        let key = s.virus_total_key.clone().unwrap_or_default();
        self.ui.set_settings(SettingsData {
            download_dir: s.download_dir.as_str().into(),
            ask_before_adding: s.show_add_dialog,
            start_immediately: s.start_immediately,
            max_active: text(s.max_active_downloads),
            watch_folder: s.watch_folder.clone().unwrap_or_default().into(),
            down_limit: text(s.download_limit_kib),
            up_limit: text(s.upload_limit_kib),
            slow_down: text(s.slow_download_limit_kib),
            slow_up: text(s.slow_upload_limit_kib),
            schedule: s.schedule_enabled,
            schedule_from: clock(s.schedule_from_minute),
            schedule_to: clock(s.schedule_to_minute),
            port: text(i64::from(s.listen_port)),
            forwarding: s.port_forwarding,
            dht: s.dht,
            local_peers: s.local_peer_discovery,
            encryption: App::encryption_index(s.encryption),
            max_connections: text(s.max_connections),
            per_torrent: text(s.max_connections_per_torrent),
            half_open: text(s.max_half_open),
            ratio: s.seed_ratio_limit.to_string().into(),
            tracker_boost: s.tracker_boost,
            clipboard: s.watch_clipboard,
            notify: s.notify_on_complete,
            tray: s.close_to_tray,
            cache: text(s.disk_cache_mib),
            finished_action: s.finished_action as i32,
            scan: s.scan_downloads,
            use_virus_total: !key.is_empty(),
            virus_total_key: key.into(),
        });
        self.ui.set_settings_dirty(false);
        self.ui.set_registered(platform::registered());
    }

    pub fn save_settings(&mut self) {
        let form = self.ui.get_settings();
        let old = self.service.settings.clone();
        // A field that does not read as a number keeps what it had.
        let number = |text: &SharedString, was: i64| text.trim().parse::<i64>().unwrap_or(was);
        let clock = |text: &SharedString, was: i64| format::parse_clock(text).map_or(was, i64::from);
        let key = form.virus_total_key.trim().to_string();
        let watch = form.watch_folder.trim().to_string();
        let next = Settings {
            download_dir: form.download_dir.to_string(),
            show_add_dialog: form.ask_before_adding,
            start_immediately: form.start_immediately,
            listen_port: form.port.trim().parse().unwrap_or(old.listen_port),
            download_limit_kib: number(&form.down_limit, old.download_limit_kib),
            upload_limit_kib: number(&form.up_limit, old.upload_limit_kib),
            slow_download_limit_kib: number(&form.slow_down, old.slow_download_limit_kib),
            slow_upload_limit_kib: number(&form.slow_up, old.slow_upload_limit_kib),
            schedule_enabled: form.schedule,
            schedule_from_minute: clock(&form.schedule_from, old.schedule_from_minute),
            schedule_to_minute: clock(&form.schedule_to, old.schedule_to_minute),
            max_connections: number(&form.max_connections, old.max_connections),
            max_connections_per_torrent: number(&form.per_torrent, old.max_connections_per_torrent),
            max_half_open: number(&form.half_open, old.max_half_open),
            max_active_downloads: number(&form.max_active, old.max_active_downloads),
            disk_cache_mib: number(&form.cache, old.disk_cache_mib),
            tracker_boost: form.tracker_boost,
            dht: form.dht,
            local_peer_discovery: form.local_peers,
            port_forwarding: form.forwarding,
            encryption: match form.encryption {
                1 => EncryptionMode::Require,
                2 => EncryptionMode::Allow,
                _ => EncryptionMode::Prefer,
            },
            seed_ratio_limit: form.ratio.trim().replace(',', ".").parse().ok().filter(|r: &f64| r.is_finite()).unwrap_or(old.seed_ratio_limit),
            finished_action: u32::try_from(form.finished_action).unwrap_or(0),
            watch_folder: (!watch.is_empty()).then_some(watch),
            watch_clipboard: form.clipboard,
            notify_on_complete: form.notify,
            close_to_tray: form.tray,
            scan_downloads: form.scan,
            virus_total_key: (form.use_virus_total && !key.is_empty()).then_some(key),
            ..old
        };
        match self.service.apply_settings(next) {
            Ok(()) => self.toast("Settings saved", "", false),
            Err(e) => self.toast("Could not apply the settings", &e.to_string(), true),
        }
        self.load_settings();
        self.refresh_chrome();
    }

    fn edit_settings(&mut self, change: impl FnOnce(&mut SettingsData)) {
        let mut form = self.ui.get_settings();
        change(&mut form);
        self.ui.set_settings(form);
        self.ui.set_settings_dirty(true);
    }

    pub fn pick_download_dir(&mut self) {
        let start = self.ui.get_settings().download_dir.to_string();
        pick_folder(self, "Save new downloads in", &start, |app, dir| {
            app.edit_settings(|f| f.download_dir = dir.into());
        });
    }

    pub fn pick_watch_folder(&mut self) {
        let start = self.ui.get_settings().watch_folder.to_string();
        pick_folder(self, "Watch folder", &start, |app, dir| {
            app.edit_settings(|f| f.watch_folder = dir.into());
        });
    }

    pub fn clear_watch_folder(&mut self) {
        self.edit_settings(|f| f.watch_folder = SharedString::new());
    }

    pub fn random_port(&mut self) {
        let port = Settings { listen_port: 0, ..self.service.settings.clone() }.normalised().listen_port;
        self.edit_settings(|f| f.port = port.to_string().into());
    }

    pub fn register(&mut self, on: bool) {
        match platform::set_registered(on) {
            Ok(message) => self.toast("This computer", message, false),
            Err(e) => self.toast("That did not work", &e, true),
        }
        self.ui.set_registered(platform::registered());
    }

    pub fn set_slow_mode(&mut self, on: bool) {
        let next = Settings { slow_mode: on, ..self.service.settings.clone() };
        if let Err(e) = self.service.apply_settings(next) {
            self.toast("Could not switch slow mode", &e.to_string(), true);
        }
        self.refresh_chrome();
        self.refresh_tray();
    }

    // ------------------------------------------------------------------ speed test

    pub fn show_speed_page(&mut self) {
        if self.speed.cancel.is_some() {
            return;
        }
        let history: Vec<HistoryRow> = self
            .service
            .settings
            .speed_tests
            .iter()
            .map(|t| HistoryRow {
                when: t.when_utc.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string().into(),
                down: format::megabits(t.down_bps.max(0) as u64).into(),
                up: format::megabits(t.up_bps.max(0) as u64).into(),
                latency: format!("{:.0} ms", t.latency_ms).into(),
            })
            .collect();
        self.ui.set_st_history(model(history));
        if self.speed.result.is_none() {
            self.ui.set_st_status("Measures your line so Torrent7 can be set to suit it. Transfers wait while it runs.".into());
        }
    }

    pub fn speed_start(&mut self) {
        if self.speed.cancel.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.speed = SpeedRun { cancel: Some(cancel.clone()), ..SpeedRun::default() };
        self.service.suspend_traffic(true);
        let ui = &self.ui;
        ui.set_st_running(true);
        ui.set_st_has_result(false);
        ui.set_st_progress(0.0);
        ui.set_st_down("0".into());
        ui.set_st_up("0".into());
        ui.set_st_latency("0".into());
        ui.set_st_down_path(SharedString::new());
        ui.set_st_up_path(SharedString::new());
        ui.set_st_status("Measuring latency".into());
        thread::spawn(move || {
            let result = speedtest::run(&speedtest::Options::default(), &cancel, &mut |p| {
                later(move |app| app.speed_progress(p));
            });
            later(move |app| app.speed_done(result, cancel));
        });
    }

    fn speed_progress(&mut self, p: Progress) {
        if self.speed.cancel.is_none() {
            return;
        }
        let mbps = |bps: u64| {
            let v = bps as f64 / 1e6;
            SharedString::from(if v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") })
        };
        self.ui.set_st_progress(p.fraction as f32);
        self.ui.set_st_latency(format!("{:.0}", p.latency_ms).into());
        match p.phase {
            Phase::Latency => {}
            Phase::Download => {
                self.ui.set_st_status("Measuring download".into());
                self.ui.set_st_down(mbps(p.bps));
                self.speed.down.push(p.bps);
            }
            Phase::Upload => {
                self.ui.set_st_status("Measuring upload".into());
                self.ui.set_st_up(mbps(p.bps));
                self.speed.up.push(p.bps);
            }
        }
        let peak = self.speed.down.iter().chain(&self.speed.up).copied().max().unwrap_or(1);
        let line = |v: &[u64]| view::graph(v.iter().copied(), v.len().max(40), peak);
        self.ui.set_st_down_path(line(&self.speed.down).into());
        self.ui.set_st_up_path(line(&self.speed.up).into());
    }

    fn speed_done(&mut self, result: Result<SpeedTestResult, String>, cancel: Arc<AtomicBool>) {
        // A cancelled run that finishes late must not overwrite a newer one.
        if !self.speed.cancel.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cancel)) {
            return;
        }
        self.speed.cancel = None;
        self.service.suspend_traffic(false);
        self.ui.set_st_running(false);
        let result = match result {
            Ok(result) => result,
            Err(e) => {
                self.ui.set_st_status(e.into());
                return;
            }
        };
        let mbps = |bps: u64| {
            let v = bps as f64 / 1e6;
            SharedString::from(if v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") })
        };
        self.ui.set_st_down(mbps(result.down_bps));
        self.ui.set_st_up(mbps(result.up_bps));
        self.ui.set_st_latency(format!("{:.0}", result.latency_ms).into());
        self.ui.set_st_status(format!("Done. Latency varied by {:.0} ms.", result.jitter_ms).into());
        self.ui.set_st_upload_advice(format::limit(result.suggested_upload_limit_kib()).into());
        self.ui.set_st_peers_advice(
            format!(
                "{} in total, {} per torrent",
                result.suggested_max_connections(),
                (result.suggested_max_connections() / 3).max(50)
            )
            .into(),
        );
        self.ui.set_st_has_result(true);
        self.speed.result = Some(result);

        let mut next = self.service.settings.clone();
        next.measured_down_bps = result.down_bps as i64;
        next.measured_up_bps = result.up_bps as i64;
        next.speed_tests.insert(
            0,
            SpeedTestEntry {
                when_utc: jiff::Timestamp::now(),
                down_bps: result.down_bps as i64,
                up_bps: result.up_bps as i64,
                latency_ms: result.latency_ms,
            },
        );
        next.speed_tests.truncate(8);
        if let Err(e) = self.service.apply_settings(next) {
            t7_core::log::warn(&format!("saving the speed test: {e}"));
        }
        self.show_speed_page();
    }

    pub fn speed_cancel(&mut self) {
        if let Some(cancel) = self.speed.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
            self.service.suspend_traffic(false);
            self.ui.set_st_running(false);
            self.ui.set_st_status("Cancelled.".into());
        }
    }

    pub fn speed_apply(&mut self) {
        let Some(result) = self.speed.result else { return };
        let next = Settings {
            upload_limit_kib: i64::from(result.suggested_upload_limit_kib()),
            max_connections: i64::from(result.suggested_max_connections()),
            max_connections_per_torrent: i64::from((result.suggested_max_connections() / 3).max(50)),
            max_half_open: i64::from(result.suggested_half_open()),
            ..self.service.settings.clone()
        };
        match self.service.apply_settings(next) {
            Ok(()) => self.toast("Tuned to your line", "Change it any time under Settings.", false),
            Err(e) => self.toast("Could not apply", &e.to_string(), true),
        }
        self.load_settings();
        self.refresh_chrome();
    }

    // ------------------------------------------------------------------ making a torrent

    pub fn open_create(&mut self) {
        self.ui.set_create_source(SharedString::new());
        self.ui.set_create_trackers(SharedString::new());
        self.ui.set_create_private(false);
        self.ui.set_create_busy(false);
        self.ui.set_dialog(4);
    }

    pub fn create_pick(&mut self, folder: bool) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("What to share")
            .set_directory(&self.service.settings.download_dir)
            .set_parent(&self.ui.window().window_handle());
        let _ = slint::spawn_local(async move {
            let picked = if folder { dialog.pick_folder().await } else { dialog.pick_file().await };
            if let Some(picked) = picked {
                let path = picked.path().to_string_lossy().into_owned();
                crate::app::with(|app| app.ui.set_create_source(path.into()));
            }
        });
    }

    pub fn create_confirm(&mut self) {
        let source = PathBuf::from(self.ui.get_create_source().as_str());
        let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
        let trackers: Vec<String> = self
            .ui
            .get_create_trackers()
            .lines()
            .map(str::trim)
            .filter(|l| ["udp://", "http://", "https://"].iter().any(|p| l.starts_with(p)))
            .map(String::from)
            .collect();
        let private = self.ui.get_create_private();
        if private && trackers.is_empty() {
            self.toast("A private torrent needs a tracker", "Private torrents do not use DHT.", true);
            return;
        }
        let save = rfd::AsyncFileDialog::new()
            .set_title("Save the torrent")
            .set_file_name(format!("{name}.torrent"))
            .add_filter("Torrent", &["torrent"])
            .set_parent(&self.ui.window().window_handle())
            .save_file();
        let _ = slint::spawn_local(async move {
            let Some(target) = save.await else { return };
            let target = target.path().to_path_buf();
            crate::app::with(|app| app.ui.set_create_busy(true));
            thread::spawn(move || {
                // Hashing reads every byte, so it stays off the interface thread.
                let result = create_torrent_file(&source.to_string_lossy(), 0, 0, private, &trackers)
                    .map_err(|e| e.what().to_string())
                    .and_then(|bytes| fs::write(&target, &bytes).map(|()| bytes).map_err(|e| e.to_string()));
                later(move |app| app.created(result, source));
            });
        });
    }

    fn created(&mut self, result: Result<Vec<u8>, String>, source: PathBuf) {
        self.ui.set_create_busy(false);
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(e) => {
                self.toast("Could not create the torrent", &e, true);
                return;
            }
        };
        if self.ui.get_dialog() == 4 {
            self.ui.set_dialog(0);
        }
        if !self.ui.get_create_seed() {
            self.toast("Torrent created", "", false);
            return;
        }
        let request = AddRequest {
            torrent: Some(bytes),
            save_dir: source.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            start: true,
            ..AddRequest::default()
        };
        match self.service.add(request) {
            Ok(id) => {
                self.reveal(&id);
                self.toast("Torrent created", "Seeding it now. Send the .torrent or its magnet link to others.", false);
            }
            Err(e) => self.toast("Created, but could not seed it", &e.to_string(), true),
        }
    }
}
