//! Everything the user does to torrents: adding them and acting on the selected ones.

use std::{fs, io::Read, path::PathBuf, thread};

use slint::{ComponentHandle, SharedString};
use t7_core::{
    format,
    input::{self, InputKind},
    safety,
    session::Priority,
};
use t7_engine::{
    TorrentMeta, parse_magnet, parse_torrent,
    service::{AddRequest, Error, relative_path},
};
use t7_net::fetch;

use crate::{
    FileRow,
    app::{App, later, sync},
    platform,
};

/// What the add dialog is working on.
pub struct AddFlow {
    torrent: Option<Vec<u8>>,
    magnet: Option<String>,
    /// Paths inside the torrent, sizes and whether each is wanted.
    files: Vec<(String, u64, bool)>,
    /// Set while the swarm is being asked for the file list.
    fetching: Option<String>,
    /// The watch folder file or other text this came from.
    source: String,
}

pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

fn copy(text: String) {
    if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
        t7_core::log::warn(&format!("clipboard: {e}"));
    }
}

fn open(path: PathBuf) {
    if let Err(e) = open::that_detached(&path) {
        t7_core::log::warn(&format!("open {}: {e}", path.display()));
    }
}

fn read_torrent_file(path: &str) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    file.take(fetch::MAX_TORRENT + 1).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.len() as u64 > fetch::MAX_TORRENT {
        return Err("That file is too large to be a .torrent.".into());
    }
    Ok(out)
}

impl App {
    // ------------------------------------------------------------------ adding

    /// Queues every line of pasted or dropped text. `quiet` skips the dialog.
    pub fn add_text(&mut self, text: &str, quiet: bool) {
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            self.queue.push_back((line.to_string(), quiet));
        }
        self.next_source();
    }

    pub fn paste(&mut self) {
        let text = clipboard_text().unwrap_or_default();
        let lines: Vec<&str> =
            text.lines().filter(|l| input::classify(l).0 != InputKind::None).collect();
        if lines.is_empty() {
            self.toast("Nothing to add", "The clipboard has no magnet link, info hash or torrent link on it.", false);
            return;
        }
        let joined = lines.join("\n");
        self.add_text(&joined, false);
    }

    /// Takes queued sources one at a time; the dialog holds the rest back.
    pub fn next_source(&mut self) {
        while self.add.is_none() && !self.fetching_url && self.ui.get_dialog() == 0 {
            let Some((text, quiet)) = self.queue.pop_front() else { break };
            let (kind, value) = input::classify(&text);
            match kind {
                InputKind::None => self.toast(
                    "Not a torrent",
                    "Use a magnet link, an info hash, or a link to a .torrent file.",
                    true,
                ),
                InputKind::Magnet | InputKind::InfoHash => self.offer_magnet(value, quiet, text),
                InputKind::File => match read_torrent_file(&value) {
                    Ok(bytes) => self.offer_torrent(bytes, quiet, text),
                    Err(e) => self.toast("Could not read that file", &e, true),
                },
                InputKind::Url => {
                    self.fetching_url = true;
                    self.ui.set_adding(true);
                    thread::spawn(move || {
                        let result = fetch::torrent(&value);
                        later(move |app| {
                            app.fetching_url = false;
                            app.ui.set_adding(false);
                            match result {
                                Ok(bytes) => app.offer_torrent(bytes, quiet, text),
                                Err(e) => app.toast("Could not download the torrent", &e, true),
                            }
                            app.next_source();
                        });
                    });
                }
            }
        }
    }

    fn already_listed(&mut self, id: &str, source: &str) -> bool {
        let Some(name) = self.service.entry(id).map(|e| e.name().to_string()) else { return false };
        self.reveal(id);
        self.toast("Already in your list", &name, false);
        self.watch_done(source);
        true
    }

    fn offer_magnet(&mut self, uri: String, quiet: bool, source: String) {
        let Ok(parsed) = parse_magnet(&uri) else {
            self.toast("That magnet link is broken", "Its info hash is missing or damaged.", true);
            return;
        };
        if self.already_listed(&parsed.id, &source) {
            return;
        }
        if quiet || !self.service.settings.show_add_dialog {
            self.add_now(None, Some(uri), source);
            return;
        }
        let fetching = match self.service.fetch_metadata(&uri) {
            Ok(id) => Some(id),
            Err(e) => {
                self.ui.set_add_fetch_error(format!("Could not get the file list: {e}").into());
                None
            }
        };
        let name = if parsed.name.is_empty() { "Magnet link".to_string() } else { parsed.name };
        self.add = Some(AddFlow { torrent: None, magnet: Some(uri), files: Vec::new(), fetching, source });
        self.open_add_dialog(&name, false);
    }

    fn offer_torrent(&mut self, bytes: Vec<u8>, quiet: bool, source: String) {
        let meta = match parse_torrent(&bytes) {
            Ok(meta) => meta,
            Err(e) => {
                self.toast("That is not a valid torrent", e.what(), true);
                return;
            }
        };
        if self.already_listed(&meta.id, &source) {
            return;
        }
        if quiet || !self.service.settings.show_add_dialog {
            self.add_now(Some(bytes), None, source);
            return;
        }
        self.add = Some(AddFlow { torrent: Some(bytes), magnet: None, files: Vec::new(), fetching: None, source });
        self.open_add_dialog(&meta.name, meta.private_torrent);
        self.load_files(&meta);
    }

    fn open_add_dialog(&mut self, name: &str, private: bool) {
        let ui = &self.ui;
        ui.set_add_name(name.into());
        ui.set_add_private(private);
        ui.set_add_save_dir(self.service.settings.download_dir.as_str().into());
        ui.set_add_start(self.service.settings.start_immediately);
        ui.set_add_sequential(false);
        ui.set_add_risk(SharedString::new());
        ui.set_add_risk_severe(false);
        if self.add.as_ref().is_some_and(|a| a.fetching.is_some()) {
            ui.set_add_fetch_error(SharedString::new());
        }
        ui.set_add_fetching(self.add.as_ref().is_some_and(|a| a.fetching.is_some()));
        ui.set_page(0);
        self.refresh_add();
        self.ui.set_dialog(2);
        self.show_window();
    }

    fn load_files(&mut self, meta: &TorrentMeta) {
        let mut files: Vec<(String, u64, bool)> = meta
            .files
            .iter()
            .map(|f| (relative_path(meta, &f.path), f.size.max(0) as u64, true))
            .collect();
        files.sort_by_cached_key(|f| f.0.to_lowercase());

        let name = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string();
        let disguised: Vec<String> =
            files.iter().filter(|f| safety::is_disguised(&f.0)).map(|f| name(&f.0)).collect();
        let programs: Vec<String> =
            files.iter().filter(|f| safety::is_program(&f.0)).map(|f| name(&f.0)).collect();
        let risk = if let Some(first) = disguised.first() {
            format!(
                "{first} is a program pretending to be another kind of file. That is a classic malware trick: untick it, or do not add this torrent."
            )
        } else if !programs.is_empty() {
            let count = if programs.len() == 1 { "a program".to_string() } else { format!("{} programs", programs.len()) };
            let shown = programs.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
            let more = if programs.len() > 2 { ", ..." } else { "" };
            format!(
                "Contains {count} ({shown}{more}). Only run programs from people you trust. Torrent7 scans downloads when they finish."
            )
        } else {
            String::new()
        };
        self.ui.set_add_risk(risk.into());
        self.ui.set_add_risk_severe(!disguised.is_empty());
        if let Some(add) = &mut self.add {
            add.files = files;
        }
        self.refresh_add();
    }

    /// The file list, the totals under it and whether Add makes sense.
    pub fn refresh_add(&mut self) {
        let Some(add) = &self.add else { return };
        let rows: Vec<FileRow> = add
            .files
            .iter()
            .map(|f| FileRow {
                path: f.0.as_str().into(),
                name: f.0.as_str().into(),
                size: format::size(f.1).into(),
                include: f.2,
                ..FileRow::default()
            })
            .collect();
        sync(self.ui.get_add_files(), rows, |m| self.ui.set_add_files(m));
        let chosen = add.files.iter().filter(|f| f.2).count();
        let bytes: u64 = add.files.iter().filter(|f| f.2).map(|f| f.1).sum();
        let total = add.files.len();
        let summary = if total == 0 {
            if add.fetching.is_some() { "Asking peers for the file list".into() } else { "Files appear once the download starts".into() }
        } else if chosen == total {
            format!("{total} {}, {}", if total == 1 { "file" } else { "files" }, format::size(bytes))
        } else {
            format!("{chosen} of {total} files, {}", format::size(bytes))
        };
        self.ui.set_add_summary(summary.into());
        let folder = self.ui.get_add_save_dir();
        let space = platform::free_space(folder.as_str().as_ref()).filter(|_| total > 0);
        self.ui.set_add_space_short(space.is_some_and(|f| f < bytes));
        self.ui.set_add_space(match space {
            Some(f) if f < bytes => format!("Not enough space: {} needed, {} free", format::size(bytes), format::size(f)).into(),
            Some(f) => format!("{} free on this drive", format::size(f)).into(),
            None => SharedString::new(),
        });
        let full_path = std::path::Path::new(folder.trim()).is_absolute();
        self.ui.set_add_can(add.fetching.is_none() && (total == 0 || chosen > 0) && full_path);
    }

    pub fn add_include(&mut self, path: Option<&str>, on: bool) {
        if let Some(add) = &mut self.add {
            for f in add.files.iter_mut().filter(|f| path.is_none_or(|p| p == f.0)) {
                f.2 = on;
            }
        }
        self.refresh_add();
    }

    /// Called every second while a magnet's file list is awaited.
    pub fn poll_add(&mut self) {
        let Some(id) = self.add.as_ref().and_then(|a| a.fetching.clone()) else { return };
        let Some(bytes) = self.service.poll_metadata(&id) else { return };
        let Ok(meta) = parse_torrent(&bytes) else { return };
        if let Some(add) = &mut self.add {
            add.fetching = None;
            add.torrent = Some(bytes);
        }
        self.ui.set_add_fetching(false);
        self.ui.set_add_name(meta.name.as_str().into());
        self.ui.set_add_private(meta.private_torrent);
        self.load_files(&meta);
    }

    /// `wait` false adds a magnet as it is, before its file list has arrived.
    pub fn confirm_add(&mut self, wait: bool) {
        let Some(add) = self.add.take() else { return };
        if wait && add.fetching.is_some() {
            self.add = Some(add);
            return;
        }
        if let Some(id) = &add.fetching {
            self.service.cancel_metadata(id);
        }
        let request = AddRequest {
            torrent: add.torrent,
            magnet: add.magnet,
            save_dir: self.ui.get_add_save_dir().trim().to_string(),
            start: self.ui.get_add_start(),
            sequential: self.ui.get_add_sequential(),
            skip: add.files.iter().filter(|f| !f.2).map(|f| f.0.clone()).collect(),
        };
        self.ui.set_dialog(0);
        self.submit(request, &add.source);
        self.ui.invoke_focus_keys();
        self.next_source();
    }

    pub fn cancel_add(&mut self) {
        if let Some(add) = self.add.take()
            && let Some(id) = &add.fetching {
                self.service.cancel_metadata(id);
            }
            // A watched file the user declined stays where it is.
    }

    fn add_now(&mut self, torrent: Option<Vec<u8>>, magnet: Option<String>, source: String) {
        let request = AddRequest {
            torrent,
            magnet,
            save_dir: self.service.settings.download_dir.clone(),
            start: self.service.settings.start_immediately,
            ..AddRequest::default()
        };
        self.submit(request, &source);
    }

    fn submit(&mut self, request: AddRequest, source: &str) {
        match self.service.add(request) {
            Ok(id) => {
                self.watch_done(source);
                self.reveal(&id);
            }
            Err(Error::Duplicate { id, name }) => {
                self.reveal(&id);
                self.toast("Already in your list", &name, false);
            }
            Err(e) => self.toast("Could not add the torrent", &e.to_string(), true),
        }
    }

    /// A magnet link on the clipboard, offered once when the window is switched to.
    pub fn offer_clipboard(&mut self) {
        if !self.service.settings.watch_clipboard || platform::quiet().is_some() {
            return;
        }
        let Some(text) = clipboard_text() else { return };
        if !input::is_worth_offering(&text) {
            return;
        }
        let (_, value) = input::classify(&text);
        let Ok(parsed) = parse_magnet(&value) else { return };
        if self.dismissed.contains(&value) || self.service.entry(&parsed.id).is_some() {
            return;
        }
        let words = if parsed.name.is_empty() || parsed.name == parsed.id {
            "You copied a magnet link.".to_string()
        } else {
            format!("You copied \"{}\".", parsed.name)
        };
        self.offer = Some(value);
        self.ui.set_clipboard_offer(words.into());
    }

    pub fn answer_clipboard(&mut self, accept: bool) {
        self.ui.set_clipboard_offer(SharedString::new());
        if let Some(value) = self.offer.take() {
            self.dismissed.insert(value.clone());
            if accept {
                self.add_text(&value, false);
            }
        }
    }

    // ------------------------------------------------------------------ the selection

    pub fn action(&mut self, name: &str) {
        let ids = self.selection.clone();
        let Some(first) = ids.first().cloned() else { return };
        match name {
            "resume" => ids.iter().for_each(|id| self.service.resume(id, false)),
            "force" => ids.iter().for_each(|id| self.service.resume(id, true)),
            "pause" => ids.iter().for_each(|id| self.service.pause(id)),
            "toggle-pause" => {
                let running = ids.iter().any(|id| self.service.entry(id).is_some_and(|e| e.record.wants_to_run));
                self.action(if running { "pause" } else { "resume" });
                return;
            }
            "recheck" => ids.iter().for_each(|id| self.service.recheck(id)),
            "sequential" => {
                let on = self.service.entry(&first).is_some_and(|e| e.record.sequential);
                self.service.set_sequential(&first, !on);
                self.refresh_details(true);
            }
            "open-folder" => {
                if let Some(entry) = self.service.entry(&first) {
                    let save = PathBuf::from(&entry.record.save_dir);
                    let folder = self.content_path(&first).filter(|p| p.is_dir()).unwrap_or(save);
                    open(folder);
                }
            }
            "magnet" => {
                let links: Vec<String> = ids.iter().filter_map(|id| self.magnet_for(id)).collect();
                if links.is_empty() {
                    return;
                }
                copy(links.join("\n"));
                let title = if links.len() == 1 { "Magnet link copied".to_string() } else { format!("{} magnet links copied", links.len()) };
                self.toast(&title, "Ready to paste.", false);
            }
            "move" => self.move_selected(first),
            "remove" => {
                self.removing = ids;
                let what = if self.removing.len() == 1 {
                    self.service.entry(&first).map_or_else(String::new, |e| e.name().to_string())
                } else {
                    format!("{} torrents", self.removing.len())
                };
                let has_files = self.removing.iter().any(|id| self.service.entry(id).is_some_and(|e| e.has_metadata()));
                self.ui.set_remove_what(what.into());
                self.ui.set_remove_can_delete(has_files);
                self.ui.set_remove_delete_files(false);
                self.ui.set_dialog(3);
            }
            _ => {}
        }
        self.refresh();
    }

    pub fn confirm_remove(&mut self) {
        let delete = self.ui.get_remove_delete_files();
        for id in std::mem::take(&mut self.removing) {
            self.service.remove(&id, delete);
        }
        self.ui.set_dialog(0);
        self.ui.invoke_focus_keys();
        self.prune_selection();
        self.refresh();
    }

    fn magnet_for(&self, id: &str) -> Option<String> {
        let entry = self.service.entry(id)?;
        let Some(meta) = &entry.meta else { return entry.record.magnet.clone() };
        let encode = |s: &str| {
            s.bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' => (b as char).to_string(),
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>()
        };
        let hash = if meta.id.len() == 64 { format!("urn:btmh:1220{}", meta.id) } else { format!("urn:btih:{}", meta.id) };
        let mut link = format!("magnet:?xt={hash}&dn={}&xl={}", encode(&meta.name), meta.total_size);
        for tracker in &meta.trackers {
            link.push_str("&tr=");
            link.push_str(&encode(tracker));
        }
        Some(link)
    }

    fn move_selected(&mut self, id: String) {
        let Some(from) = self.service.entry(&id).map(|e| e.record.save_dir.clone()) else { return };
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Move files to")
            .set_directory(&from)
            .set_parent(&self.ui.window().window_handle());
        let picked = dialog.pick_folder();
        let _ = slint::spawn_local(async move {
            let Some(folder) = picked.await else { return };
            let to = folder.path().to_string_lossy().into_owned();
            crate::app::with(|app| {
                if to == from {
                    return;
                }
                match app.service.move_to(&id, &to) {
                    Ok(()) => app.toast("Moving the files", &format!("To {to}"), false),
                    Err(e) => app.toast("Could not move the files", &e.to_string(), true),
                }
            });
        });
    }

    // ------------------------------------------------------------------ one torrent's files

    pub fn set_file_wanted(&mut self, relative: Option<&str>, on: bool) {
        let Some(id) = self.selection.first().cloned() else { return };
        let Some(meta) = self.service.entry(&id).and_then(|e| e.meta.clone()) else { return };
        let priority = if on { Priority::Normal } else { Priority::DoNotDownload };
        for file in &meta.files {
            let path = relative_path(&meta, &file.path);
            if relative.is_none_or(|r| r == path) {
                self.service.set_file_priority(&id, &path, priority);
            }
        }
        self.refresh_details(false);
    }

    pub fn set_file_priority(&mut self, relative: &str, index: i32) {
        let Some(id) = self.selection.first().cloned() else { return };
        let priority = match index {
            0 => Priority::Low,
            2 => Priority::High,
            _ => Priority::Normal,
        };
        self.service.set_file_priority(&id, relative, priority);
        self.refresh_details(false);
    }

    pub fn open_file(&mut self, relative: &str) {
        let Some(id) = self.selection.first().cloned() else { return };
        let Some(meta) = self.service.entry(&id).and_then(|e| e.meta.clone()) else { return };
        let Some(file) = meta.files.iter().find(|f| relative_path(&meta, &f.path) == relative) else { return };
        // Opening a program from a double click is how people get hurt.
        if safety::is_program(&file.path) {
            self.toast("That is a program", "Torrent7 does not run programs. Open its folder if you trust it.", false);
            return;
        }
        if let Some(path) = self.file_path(&id, &file.path).filter(|p| p.is_file()) {
            open(path);
        }
    }

    pub fn copy_hash(&mut self) {
        if let Some(id) = self.selection.first().cloned() {
            copy(id);
            self.toast("Info hash copied", "Ready to paste.", false);
        }
    }

    pub fn open_downloads(&self) {
        open(PathBuf::from(&self.service.settings.download_dir));
    }

    pub fn open_recent(&mut self, index: usize) {
        let Some(id) = self.recent_id(index) else { return };
        let save = self.service.entry(&id).map(|e| PathBuf::from(&e.record.save_dir));
        if let Some(path) = self.content_path(&id).filter(|p| p.is_dir()).or(save) {
            open(path);
        }
    }

    pub fn open_data_folder(&self) {
        open(self.dir.root.clone());
    }
}
