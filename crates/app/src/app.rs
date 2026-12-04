//! The running app: the engine service, the window, the tray and what keeps them in step.
//! Everything lives on the interface thread; slow work goes to other threads and comes
//! back through `later`.

use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use t7_core::{
    format, log, paths::DataDir, policy, session::ScanVerdict, settings::EncryptionMode,
};
use t7_engine::service::{EntryStatus, Event, Service};
use t7_net::{fetch, scan};

use crate::{
    AppWindow, Column, Nav, Row, Toast, Tray, actions::AddFlow, pages::SpeedRun, platform, uistate,
    uistate::UiState, view,
};

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs against the app if it is free. Callbacks are not expected to nest.
pub fn with(f: impl FnOnce(&mut App)) {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => {
            if let Some(app) = guard.as_mut() {
                f(app);
            }
        }
        // A callback that arrived inside another one would otherwise vanish without a trace.
        Err(_) => log::warn("ignored a callback that arrived while the app was busy"),
    });
}

pub fn install(app: App) {
    APP.with(|cell| *cell.borrow_mut() = Some(app));
}

pub fn take() -> Option<App> {
    APP.with(|cell| cell.borrow_mut().take())
}

/// Hands a result from a worker thread back to the app.
pub fn later(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Badge {
    Idle,
    Moving,
    Slow,
}

pub struct App {
    pub service: Service,
    pub ui: AppWindow,
    pub tray: Tray,
    pub dir: DataDir,
    pub state: UiState,

    pub filter: usize,
    pub search: String,
    pub selection: Vec<String>,
    pub anchor: Option<String>,
    /// Ids in the order the table shows them.
    pub visible: Vec<String>,

    rows: Rc<VecModel<Row>>,
    filters: Rc<VecModel<Nav>>,
    toasts: Rc<VecModel<Toast>>,
    toast_times: Vec<(i32, Instant)>,
    next_toast: i32,

    pub queue: VecDeque<(String, bool)>,
    pub add: Option<AddFlow>,
    pub fetching_url: bool,
    pub removing: Vec<String>,
    pub speed: SpeedRun,
    pub offer: Option<String>,
    pub dismissed: HashSet<String>,
    watched: HashSet<PathBuf>,
    recent: Vec<String>,
    scan_queue: VecDeque<String>,
    scanning: bool,
    countdown: Option<(platform::Power, Instant)>,
    /// True once something has downloaded this session, so "when all downloads finish"
    /// never fires on a list that was already complete.
    armed: bool,
    /// Set when the computer should power off once everything has been saved.
    pub power_after_quit: Option<platform::Power>,
    badge: Option<Badge>,
    icons: [slint::Image; 3],
    ticks: u64,
    pub quitting: bool,
    pub has_tray: bool,
}

/// Puts `items` into the list already on screen, touching only rows that changed. A new
/// model would throw away the scroll position every second.
pub fn sync<T: Clone + PartialEq + 'static>(current: ModelRc<T>, items: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    let Some(model) = current.as_any().downcast_ref::<VecModel<T>>() else {
        set(ModelRc::new(VecModel::from(items)));
        return;
    };
    let length = items.len();
    for (i, item) in items.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if old == item => {}
            Some(_) => model.set_row_data(i, item),
            None => model.push(item),
        }
    }
    while model.row_count() > length {
        model.remove(model.row_count() - 1);
    }
}

fn png(bytes: &[u8]) -> slint::Image {
    // Slint loads images from files at run time, so the three tray states are decoded here.
    let decoded = image::load_from_memory(bytes).expect("the built in icon decodes").into_rgba8();
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        decoded.as_raw(),
        decoded.width(),
        decoded.height(),
    );
    slint::Image::from_rgba8(buffer)
}

impl App {
    pub fn new(service: Service, ui: AppWindow, tray: Tray, dir: DataDir) -> Self {
        let state = UiState::load(&dir);
        let rows = Rc::new(VecModel::<Row>::default());
        let filters = Rc::new(VecModel::<Nav>::default());
        let toasts = Rc::new(VecModel::<Toast>::default());
        ui.set_rows(ModelRc::from(rows.clone()));
        ui.set_filters(ModelRc::from(filters.clone()));
        ui.set_toasts(ModelRc::from(toasts.clone()));
        ui.set_details_height(state.details_height as f32);
        ui.set_registered(platform::registered());
        ui.set_app_version(env!("CARGO_PKG_VERSION").into());

        Self {
            service,
            ui,
            tray,
            dir,
            state,
            filter: 0,
            search: String::new(),
            selection: Vec::new(),
            anchor: None,
            visible: Vec::new(),
            rows,
            filters,
            toasts,
            toast_times: Vec::new(),
            next_toast: 0,
            queue: VecDeque::new(),
            add: None,
            fetching_url: false,
            removing: Vec::new(),
            speed: SpeedRun::default(),
            offer: None,
            dismissed: HashSet::new(),
            watched: HashSet::new(),
            recent: Vec::new(),
            scan_queue: VecDeque::new(),
            scanning: false,
            countdown: None,
            armed: false,
            power_after_quit: None,
            badge: None,
            icons: [
                png(include_bytes!("../assets/tray-idle.png")),
                png(include_bytes!("../assets/tray-moving.png")),
                png(include_bytes!("../assets/tray-slow.png")),
            ],
            ticks: 0,
            quitting: false,
            has_tray: false,
        }
    }

    pub fn start(&mut self) {
        let completed: Vec<String> = {
            let mut done: Vec<_> =
                self.service.entries().iter().filter(|e| e.record.completed_utc.is_some()).collect();
            done.sort_by_key(|e| e.record.completed_utc);
            done.iter().map(|e| e.id().to_string()).collect()
        };
        for id in completed {
            self.remember_finished(&id);
        }
        self.refresh_columns();
        self.refresh();
    }

    pub fn window_shown(&self) -> bool {
        self.ui.window().is_visible() && !self.ui.window().is_minimized()
    }

    /// Once a second.
    pub fn tick(&mut self) {
        self.ticks += 1;
        self.service.tick();
        for event in self.service.take_events() {
            match event {
                Event::Added(_) => {}
                Event::Completed(id) => self.completed(id),
                Event::Metadata(id) => {
                    if self.selection.first() == Some(&id) {
                        self.refresh_details(true);
                    }
                }
                Event::Problem(text) => self.toast("Something went wrong", &text, true),
            }
        }
        self.poll_add();
        // Whatever was waiting behind a dialog gets its turn.
        self.next_source();
        self.expire_toasts();
        self.watch_folder();
        self.tick_countdown();
        if self.service.entries().iter().any(|e| e.kind() == EntryStatus::Downloading) {
            self.armed = true;
        }
        // A hidden window costs nothing to leave alone; the tray still updates.
        if self.window_shown() {
            self.refresh();
        }
        self.refresh_tray();
    }

    pub fn refresh(&mut self) {
        self.refresh_filters();
        self.refresh_rows();
        self.refresh_chrome();
        self.refresh_details(false);
    }

    // ------------------------------------------------------------------ list

    fn refresh_filters(&mut self) {
        let icons = self.ui.global::<crate::Icons>();
        let icons = [
            icons.get_stack(),
            icons.get_circle_down(),
            icons.get_circle_up(),
            icons.get_circle_check(),
            icons.get_circle_pause(),
            icons.get_alert(),
        ];
        for (i, (title, icon)) in view::FILTERS.iter().zip(icons).enumerate() {
            let count = self.service.entries().iter().filter(|e| view::matches(e, i)).count() as i32;
            let nav = Nav {
                title: (*title).into(),
                icon,
                count,
                shown: i != 5 || count > 0 || self.filter == 5,
                danger: i == 5,
            };
            match self.filters.row_data(i) {
                Some(old) if old == nav => {}
                Some(_) => self.filters.set_row_data(i, nav),
                None => self.filters.push(nav),
            }
        }
    }

    pub fn refresh_rows(&mut self) {
        let term = self.search.trim().to_lowercase();
        let mut shown: Vec<_> = self
            .service
            .entries()
            .iter()
            .filter(|e| view::matches(e, self.filter))
            .filter(|e| term.is_empty() || e.name().to_lowercase().contains(&term))
            .collect();
        let column = self
            .state
            .sort_column
            .as_deref()
            .and_then(|name| uistate::COLUMNS.iter().position(|c| c.0 == name));
        match column {
            Some(column) => {
                shown.sort_by(|a, b| view::compare(a, b, column as i32));
                if self.state.sort_descending {
                    shown.reverse();
                }
            }
            // Newest first until a column is chosen.
            None => shown.sort_by_key(|e| std::cmp::Reverse(e.record.added_utc)),
        }
        self.visible = shown.iter().map(|e| e.id().to_string()).collect();
        for (i, entry) in shown.iter().enumerate() {
            let row = view::row(entry, self.selection.iter().any(|s| s == entry.id()));
            match self.rows.row_data(i) {
                // Only changed rows are touched, so a quiet list redraws nothing.
                Some(old) if old == row => {}
                Some(_) => self.rows.set_row_data(i, row),
                None => self.rows.push(row),
            }
        }
        while self.rows.row_count() > shown.len() {
            self.rows.remove(self.rows.row_count() - 1);
        }

        let total = self.service.entries().len();
        self.ui.set_total_count(total as i32);
        self.ui.set_shown_text(format!("{} shown", shown.len()).into());
        let title = if term.is_empty() {
            view::FILTERS[self.filter].to_string()
        } else {
            format!("Results for \"{}\"", self.search.trim())
        };
        self.ui.set_list_title(title.into());
    }

    pub fn refresh_columns(&mut self) {
        // The header menu lists every column but Name, ticked when it is showing.
        let menu: Vec<Column> = uistate::COLUMNS
            .iter()
            .enumerate()
            .skip(1)
            .map(|(id, &(title, width, right))| Column {
                id: id as i32,
                title: title.into(),
                width,
                right,
                shown: self.state.columns.iter().any(|c| c.header == title && c.visible),
            })
            .collect();
        self.ui.set_column_menu(ModelRc::new(VecModel::from(menu)));
        let columns: Vec<Column> = self
            .state
            .columns
            .iter()
            .filter(|c| c.visible)
            .filter_map(|c| {
                let id = uistate::COLUMNS.iter().position(|k| k.0 == c.header)?;
                let (title, _, right) = uistate::COLUMNS[id];
                Some(Column { id: id as i32, title: title.into(), width: c.width, right, shown: true })
            })
            .collect();
        let others: f32 = columns.iter().filter(|c| c.id != 0).map(|c| c.width).sum();
        self.ui.set_others_width(others);
        self.ui.set_columns(ModelRc::new(VecModel::from(columns)));
        let sort = self
            .state
            .sort_column
            .as_deref()
            .and_then(|name| uistate::COLUMNS.iter().position(|c| c.0 == name));
        self.ui.set_sort_column(sort.map_or(-1, |c| c as i32));
        self.ui.set_sort_descending(self.state.sort_descending);
    }

    // ------------------------------------------------------------------ selection

    pub fn select(&mut self, ids: Vec<String>) {
        let changed = self.selection != ids;
        self.selection = ids;
        self.ui.set_selection_count(self.selection.len() as i32);
        self.ui.set_selection_text(if self.selection.len() > 1 {
            format!("{} selected", self.selection.len()).into()
        } else {
            SharedString::new()
        });
        self.refresh_rows();
        if changed {
            self.refresh_details(true);
        }
    }

    pub fn press_row(&mut self, id: String, ctrl: bool, shift: bool) {
        if shift && let Some(anchor) = self.anchor.clone() {
            let at = |id: &str| self.visible.iter().position(|v| v == id);
            if let (Some(a), Some(b)) = (at(&anchor), at(&id)) {
                let range = self.visible[a.min(b)..=a.max(b)].to_vec();
                self.select(range);
                return;
            }
        }
        let mut next = self.selection.clone();
        if ctrl {
            match next.iter().position(|s| *s == id) {
                Some(i) => {
                    next.remove(i);
                }
                None => next.push(id.clone()),
            }
        } else {
            next = vec![id.clone()];
        }
        self.anchor = Some(id);
        self.select(next);
    }

    pub fn step_selection(&mut self, by: i32, extend: bool) {
        if self.visible.is_empty() {
            return;
        }
        let at = |id: &String| self.visible.iter().position(|v| v == id);
        let anchor = self.anchor.as_ref().and_then(at);
        // With an extended range, the moving end is the one away from the anchor.
        let positions: Vec<usize> = self.selection.iter().filter_map(at).collect();
        let current = match (positions.iter().min(), positions.iter().max(), anchor) {
            (Some(&low), Some(&high), Some(a)) => Some(if low < a { low } else { high }),
            (Some(&low), _, _) => Some(low),
            _ => None,
        };
        let last = self.visible.len() as i32 - 1;
        let next = match current {
            Some(c) => (c as i32 + by).clamp(0, last) as usize,
            None => 0,
        };
        let id = self.visible[next].clone();
        match anchor.filter(|_| extend) {
            Some(a) => {
                let range = self.visible[a.min(next)..=a.max(next)].to_vec();
                self.select(range);
            }
            None => {
                self.anchor = Some(id.clone());
                self.select(vec![id]);
            }
        }
        self.scroll_to(next);
    }

    fn scroll_to(&self, index: usize) {
        self.ui.set_reveal_index(index as i32);
        self.ui.set_reveal_tick(self.ui.get_reveal_tick().wrapping_add(1));
    }

    /// Shows a torrent that was just added or was already there.
    pub fn reveal(&mut self, id: &str) {
        self.search.clear();
        self.ui.set_search(SharedString::new());
        self.filter = 0;
        self.ui.set_filter(0);
        self.ui.set_page(0);
        self.anchor = Some(id.to_string());
        self.select(vec![id.to_string()]);
        self.refresh_filters();
        if let Some(i) = self.visible.iter().position(|v| v == id) {
            self.scroll_to(i);
        }
    }

    /// Drops ids that no longer exist after a removal.
    pub fn prune_selection(&mut self) {
        let kept: Vec<String> =
            self.selection.iter().filter(|id| self.service.entry(id).is_some()).cloned().collect();
        self.select(kept);
    }

    // ------------------------------------------------------------------ chrome

    pub fn refresh_chrome(&mut self) {
        let s = &self.service.settings;
        let ui = &self.ui;
        ui.set_down_rate(format::speed(self.service.down_rate()).into());
        ui.set_up_rate(format::speed(self.service.up_rate()).into());
        let (down, up) = view::graphs(&self.service.history);
        ui.set_graph_down(down.into());
        ui.set_graph_up(up.into());

        let now = jiff::Zoned::now();
        let minute = i64::from(now.hour()) * 60 + i64::from(now.minute());
        let (down, up) = policy::effective_limits(s, minute);
        let side = |v: i64| if v > 0 { format::speed(v as u64) } else { "any".into() };
        ui.set_limit_text(if down == 0 && up == 0 {
            "No limits".into()
        } else {
            format!("Limited to {} down, {} up", side(down), side(up)).into()
        });
        let kib = |v: i64| format::limit(v.clamp(0, i64::from(u32::MAX)) as u32);
        let at = |m: i64| format::clock_minute(m.clamp(0, 1439) as u32);
        ui.set_slow_mode(s.slow_mode);
        ui.set_slow_text(
            if s.slow_mode {
                "On until you turn it off".to_string()
            } else if self.service.slow_active {
                format!("On until {}", at(s.schedule_to_minute))
            } else if s.schedule_enabled {
                format!("Turns on at {}", at(s.schedule_from_minute))
            } else {
                format!("{} down, {} up", kib(s.slow_download_limit_kib), kib(s.slow_upload_limit_kib))
            }
            .into(),
        );

        ui.set_dht_text(if !s.dht {
            "DHT off".into()
        } else if self.service.dht_nodes > 0 {
            format!("DHT {} nodes", self.service.dht_nodes).into()
        } else {
            "DHT connecting".into()
        });
        let mapped = match (s.port_forwarding, self.service.port_mapped) {
            (false, _) => "",
            (true, true) => " open",
            (true, false) => " not forwarded",
        };
        ui.set_port_text(format!("Port {}{mapped}", s.listen_port).into());
        ui.set_peers_text(format!("{} peers", self.service.connections().max(0)).into());
        // Disk space does not change fast enough to ask every second.
        if self.ticks.is_multiple_of(10) || ui.get_free_text().is_empty() {
            let free = platform::free_space(s.download_dir.as_ref());
            ui.set_free_text(free.map_or_else(String::new, |f| format!("{} free", format::size(f))).into());
        }
        let total = |f: fn(&t7_core::session::Record) -> i64| {
            format::size(self.service.entries().iter().map(|e| f(&e.record).max(0) as u64).sum())
        };
        ui.set_totals_text(
            format!("{} down, {} up in total", total(|r| r.downloaded), total(|r| r.uploaded)).into(),
        );
    }

    pub fn refresh_tray(&mut self) {
        let slow = self.service.slow_active || self.service.settings.slow_mode;
        let (down, up) = (self.service.down_rate(), self.service.up_rate());
        let badge = if slow {
            Badge::Slow
        } else if down + up > 16 * 1024 {
            Badge::Moving
        } else {
            Badge::Idle
        };
        if self.badge != Some(badge) {
            self.badge = Some(badge);
            self.tray.set_badge(self.icons[badge as usize].clone());
        }
        let downloading =
            self.service.entries().iter().filter(|e| e.kind() == EntryStatus::Downloading).count();
        let seeding = self.service.entries().iter().filter(|e| e.kind() == EntryStatus::Seeding).count();
        let speeds = format!("Down {}   Up {}", format::speed(down), format::speed(up));
        let mut status = format!("Torrent7\n{speeds}\n{downloading} downloading, {seeding} seeding");
        if slow {
            status.push_str("\nSlow mode on");
        }
        self.tray.set_status(status.into());
        let summary = if self.service.entries().is_empty() {
            "No torrents".to_string()
        } else {
            format!("{downloading} downloading, {seeding} seeding")
        };
        self.tray.set_summary(summary.into());
        self.tray.set_slow(self.service.settings.slow_mode);
        self.tray.set_has_torrents(!self.service.entries().is_empty());
    }

    fn remember_finished(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_string());
        self.recent.truncate(5);
        let names: Vec<SharedString> = self
            .recent
            .iter()
            .filter_map(|id| self.service.entry(id))
            .map(|e| e.name().into())
            .collect();
        self.tray.set_recent(ModelRc::new(VecModel::from(names)));
    }

    pub fn recent_id(&self, index: usize) -> Option<String> {
        self.recent.iter().filter(|id| self.service.entry(id).is_some()).nth(index).cloned()
    }

    // ------------------------------------------------------------------ messages

    pub fn toast(&mut self, title: &str, text: &str, error: bool) {
        // With no window to show it in, it goes to the system instead.
        if !self.window_shown() {
            platform::notify(title, text);
            return;
        }
        self.next_toast += 1;
        self.toasts.push(Toast { id: self.next_toast, title: title.into(), text: text.into(), error });
        let life = Duration::from_secs(if error { 12 } else { 6 });
        self.toast_times.push((self.next_toast, Instant::now() + life));
        while self.toasts.row_count() > 3 {
            self.toasts.remove(0);
        }
    }

    pub fn close_toast(&mut self, id: i32) {
        if let Some(i) = (0..self.toasts.row_count()).find(|&i| self.toasts.row_data(i).is_some_and(|t| t.id == id)) {
            self.toasts.remove(i);
        }
    }

    fn expire_toasts(&mut self) {
        let now = Instant::now();
        let gone: Vec<i32> = self.toast_times.iter().filter(|t| t.1 <= now).map(|t| t.0).collect();
        self.toast_times.retain(|t| t.1 > now);
        for id in gone {
            self.close_toast(id);
        }
    }

    // ------------------------------------------------------------------ finishing

    fn completed(&mut self, id: String) {
        self.remember_finished(&id);
        let Some(name) = self.service.entry(&id).map(|e| e.name().to_string()) else { return };
        if self.service.settings.scan_downloads {
            self.scan_queue.push_back(id);
            self.next_scan();
        } else {
            if self.service.settings.notify_on_complete {
                self.announce("Download finished", &name, false);
            }
            self.maybe_finished_all();
        }
    }

    /// Finishing is news even when the window is open but behind something else.
    fn announce(&mut self, title: &str, text: &str, error: bool) {
        if self.window_shown() {
            self.toast(title, text, error);
        }
        platform::notify(title, text);
    }

    /// One scan at a time; scanners are heavy.
    fn next_scan(&mut self) {
        if self.scanning {
            return;
        }
        let Some(id) = self.scan_queue.pop_front() else { return };
        let files: Vec<PathBuf> = self
            .service
            .files(&id)
            .iter()
            .filter(|f| f.priority > 0)
            .filter_map(|f| self.file_path(&id, &f.path))
            .collect();
        let Some(root) = self.content_path(&id) else { return self.next_scan() };
        let key = self.service.settings.virus_total_key.clone().filter(|k| !k.trim().is_empty());
        self.set_scanning(&id, true);
        self.scanning = true;
        thread::spawn(move || {
            let mut result = scan::local(&root);
            if result.verdict != ScanVerdict::Threat
                && let Some(key) = key
            {
                let present: Vec<PathBuf> = files.into_iter().filter(|f| f.is_file()).collect();
                let remote = scan::virus_total(key.trim(), &present);
                if remote.verdict == ScanVerdict::Threat {
                    result = remote;
                }
            }
            later(move |app| app.scanned(id, result));
        });
    }

    fn set_scanning(&mut self, id: &str, on: bool) {
        if let Some(e) = self.service.entry_mut(id) {
            e.scanning = on;
        }
    }

    fn scanned(&mut self, id: String, result: scan::ScanResult) {
        self.scanning = false;
        self.set_scanning(&id, false);
        if let Some(e) = self.service.entry_mut(&id) {
            e.record.scan_verdict = Some(result.verdict);
            e.record.scan_message = Some(result.message.clone());
            let name = e.name().to_string();
            log::info(&format!("scan {name}: {:?} {}", result.verdict, result.message));
            if result.verdict == ScanVerdict::Threat {
                self.announce(&format!("Threat found in {name}"), &result.message, true);
            } else if self.service.settings.notify_on_complete {
                let text = if result.verdict == ScanVerdict::Clean {
                    format!("{name}. Scanned, nothing found.")
                } else {
                    format!("{name}. {}", result.message)
                };
                self.announce("Download finished", &text, false);
            }
            self.service.save_session();
        }
        self.next_scan();
        self.maybe_finished_all();
    }

    /// Where a file of a torrent is on disk.
    pub fn file_path(&self, id: &str, path: &str) -> Option<PathBuf> {
        let entry = self.service.entry(id)?;
        Some(PathBuf::from(&entry.record.save_dir).join(path))
    }

    /// The torrent's own folder, or its one file.
    pub fn content_path(&self, id: &str) -> Option<PathBuf> {
        let entry = self.service.entry(id)?;
        let save = PathBuf::from(&entry.record.save_dir);
        let Some(meta) = &entry.meta else { return Some(save) };
        let first = meta.files.first()?;
        Some(if meta.multi_file {
            save.join(PathBuf::from(&first.path).components().next()?)
        } else {
            save.join(&first.path)
        })
    }

    fn maybe_finished_all(&mut self) {
        let busy = self.scanning
            || !self.scan_queue.is_empty()
            || self.service.entries().iter().any(|e| e.record.wants_to_run && !e.is_complete());
        let action = self.service.settings.finished_action;
        if busy || !self.armed || action == 0 || self.countdown.is_some() {
            return;
        }
        // A threat is something to look at, not to sleep on.
        if self.service.entries().iter().any(view::threat) {
            return;
        }
        self.armed = false;
        match action {
            1 => crate::quit(),
            action => {
                let power = if action == 2 { platform::Power::Sleep } else { platform::Power::ShutDown };
                // The countdown takes the dialog's place, so a half finished add is dropped.
                self.cancel_add();
                self.countdown = Some((power, Instant::now() + Duration::from_secs(60)));
                self.ui.set_countdown_title(
                    if action == 2 { "This computer goes to sleep" } else { "This computer shuts down" }.into(),
                );
                self.ui.set_countdown_seconds(60);
                self.ui.set_dialog(5);
                self.show_window();
            }
        }
    }

    fn tick_countdown(&mut self) {
        let Some((power, at)) = self.countdown else { return };
        let left = at.saturating_duration_since(Instant::now()).as_secs();
        self.ui.set_countdown_seconds(left as i32);
        if left == 0 {
            self.countdown_fire(power);
        }
    }

    fn countdown_fire(&mut self, power: platform::Power) {
        self.cancel_countdown();
        match power {
            platform::Power::Sleep => {
                self.service.save_session();
                platform::power(power);
            }
            // The engine stops cleanly first, so nothing needs rechecking next time.
            platform::Power::ShutDown => {
                self.power_after_quit = Some(power);
                crate::quit();
            }
        }
    }

    pub fn countdown_now(&mut self) {
        if let Some((power, _)) = self.countdown {
            self.countdown_fire(power);
        }
    }

    pub fn cancel_countdown(&mut self) {
        if self.countdown.take().is_some() {
            self.ui.set_dialog(0);
        }
    }

    // ------------------------------------------------------------------ window and files

    pub fn show_window(&mut self) {
        if let Err(e) = self.ui.show() {
            log::error(&format!("window: {e}"));
        }
        if platform::quiet().is_none() {
            self.ui.window().set_minimized(false);
            slint::winit_030::WinitWindowAccessor::with_winit_window(self.ui.window(), |w| w.focus_window());
        }
        self.ui.invoke_focus_keys();
        self.refresh();
    }

    fn watch_folder(&mut self) {
        // Looking every few seconds is cheap and needs no platform watcher.
        if self.ticks % 3 != 1 {
            return;
        }
        let Some(folder) = self.service.settings.watch_folder.clone() else { return };
        let Ok(entries) = std::fs::read_dir(folder) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let torrent = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"));
            // Left alone for a moment, so whatever is writing it can finish.
            let settled = entry.metadata().ok().is_some_and(|m| {
                m.is_file() && m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() >= 1)
            });
            if torrent && settled && self.watched.insert(path.clone()) {
                self.queue.push_back((path.to_string_lossy().into_owned(), true));
            }
        }
    }

    /// Renames a file the watch folder delivered so it is not taken twice.
    pub fn watch_done(&mut self, path: &str) {
        let path = PathBuf::from(path);
        if self.watched.contains(&path) {
            let mut renamed = path.clone().into_os_string();
            renamed.push(".added");
            if let Err(e) = std::fs::rename(&path, renamed) {
                log::warn(&format!("watch folder rename: {e}"));
            } else {
                self.watched.remove(&path);
            }
        }
    }

    pub fn check_for_updates(&self) {
        let dir = self.dir.clone();
        thread::spawn(move || {
            if let Some(list) = fetch::tracker_list(&dir) {
                later(move |app| app.service.set_tracker_list(list));
            }
            if let Some(version) = fetch::newer_release(env!("CARGO_PKG_VERSION")) {
                later(move |app| app.ui.set_update_text(format!("Update to {version} available").into()));
            }
        });
    }

    pub fn encryption_index(mode: EncryptionMode) -> i32 {
        match mode {
            EncryptionMode::Prefer => 0,
            EncryptionMode::Require => 1,
            EncryptionMode::Allow => 2,
        }
    }
}
