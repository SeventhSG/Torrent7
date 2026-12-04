//! Owns the engine and every torrent in it. The interface drives it through these
//! methods and reads the entries; `tick` runs once a second and does the housekeeping:
//! limits, the queue, ratios, completion and saving.

use std::{
    collections::{HashMap, HashSet},
    fmt, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use cxx::UniquePtr;
use jiff::{Timestamp, Zoned};
use t7_core::{
    format, log,
    paths::DataDir,
    policy::{self, QueueEntry},
    session::{self, Priority, Record},
    settings::{EncryptionMode, Settings},
    speed::SpeedHistory,
    trackers,
};

use crate::ffi::bridge::{self, AddSpec, Config, Session, Status, TorrentMeta};

const ALERT_RESUME: u8 = 1;
const ALERT_RESUME_FAILED: u8 = 2;
const ALERT_METADATA: u8 = 3;
const ALERT_ERROR: u8 = 4;
const ALERT_MOVED: u8 = 5;
const ALERT_MOVE_FAILED: u8 = 6;
const ALERT_LISTEN_FAILED: u8 = 7;
const ALERT_PORT_MAPPED: u8 = 8;
const ALERT_DHT_NODES: u8 = 9;

// libtorrent's torrent states.
const CHECKING_FILES: u8 = 1;
const DOWNLOADING_METADATA: u8 = 2;
const CHECKING_RESUME: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    Queued,
    Metadata,
    Downloading,
    Seeding,
    Done,
    Paused,
    Checking,
    Moving,
    Error,
}

#[derive(Debug)]
pub enum Event {
    Added(String),
    Completed(String),
    Metadata(String),
    Problem(String),
}

#[derive(Debug)]
pub enum Error {
    Duplicate { id: String, name: String },
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Duplicate { name, .. } => write!(f, "\"{name}\" is already in the list."),
            Error::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

impl From<cxx::Exception> for Error {
    fn from(e: cxx::Exception) -> Self {
        Error::Other(e.what().to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Other(e.to_string())
    }
}

/// What the add dialog hands over: a .torrent or a magnet, and where it goes.
#[derive(Default)]
pub struct AddRequest {
    pub torrent: Option<Vec<u8>>,
    pub magnet: Option<String>,
    pub save_dir: String,
    pub start: bool,
    pub sequential: bool,
    /// Files to leave out, by their path inside the torrent's own folder.
    pub skip: HashSet<String>,
}

/// One torrent: what we remember about it, and what the engine last said.
pub struct Entry {
    pub record: Record,
    pub status: Status,
    pub meta: Option<TorrentMeta>,
    pub error: Option<String>,
    pub moving: bool,
    pub scanning: bool,
    /// The last minute of speed, one sample a second.
    pub history: SpeedHistory,
    last_download: i64,
    last_upload: i64,
    checking_only: bool,
}

impl Entry {
    fn new(record: Record) -> Self {
        Self {
            record,
            status: Status { paused: true, state: CHECKING_RESUME, ..Status::default() },
            meta: None,
            error: None,
            moving: false,
            scanning: false,
            history: SpeedHistory::new(60),
            last_download: 0,
            last_upload: 0,
            checking_only: false,
        }
    }

    pub fn id(&self) -> &str {
        &self.record.id
    }

    pub fn name(&self) -> &str {
        match &self.meta {
            Some(m) => &m.name,
            None if !self.record.name.is_empty() => &self.record.name,
            None if !self.status.name.is_empty() => &self.status.name,
            None => &self.record.id,
        }
    }

    pub fn has_metadata(&self) -> bool {
        self.meta.is_some()
    }
    pub fn is_private(&self) -> bool {
        self.meta.as_ref().is_some_and(|m| m.private_torrent)
    }
    pub fn size(&self) -> u64 {
        self.meta.as_ref().map_or(0, |m| m.total_size.max(0) as u64)
    }
    /// Bytes of the files the user wants, which is what "done" means.
    pub fn wanted(&self) -> u64 {
        self.status.total_wanted.max(0) as u64
    }
    pub fn wanted_done(&self) -> u64 {
        self.status.total_wanted_done.max(0) as u64
    }

    /// 0 to 100, counting only wanted files.
    pub fn progress(&self) -> f64 {
        if !self.has_metadata() {
            0.0
        } else if self.wanted() > 0 {
            self.wanted_done() as f64 * 100.0 / self.wanted() as f64
        } else {
            f64::from(self.status.progress) * 100.0
        }
    }

    fn checking(&self) -> bool {
        matches!(self.status.state, CHECKING_FILES | CHECKING_RESUME)
    }

    pub fn is_complete(&self) -> bool {
        if !self.has_metadata() {
            return false;
        }
        // While the files are being checked the engine's numbers are not a verdict yet.
        if self.checking() {
            return self.record.completed_utc.is_some();
        }
        self.wanted() > 0 && self.wanted_done() >= self.wanted()
    }

    pub fn down_rate(&self) -> u64 {
        self.status.down_rate.max(0) as u64
    }
    pub fn up_rate(&self) -> u64 {
        self.status.up_rate.max(0) as u64
    }

    /// Uploaded over downloaded. Files that were already on disk downloaded nothing, so
    /// their size stands in, the way other clients count it.
    pub fn ratio(&self) -> f64 {
        let basis = if self.record.downloaded > 0 { self.record.downloaded as u64 } else { self.wanted() };
        if basis > 0 { self.record.uploaded as f64 / basis as f64 } else { 0.0 }
    }

    pub fn eta(&self) -> Option<Duration> {
        if self.is_complete() {
            Some(Duration::ZERO)
        } else {
            format::eta_for(self.wanted().saturating_sub(self.wanted_done()), self.down_rate())
        }
    }

    pub fn is_running(&self) -> bool {
        !self.status.paused && self.error.is_none()
    }

    pub fn kind(&self) -> EntryStatus {
        if self.moving {
            return EntryStatus::Moving;
        }
        if self.error.is_some() {
            return EntryStatus::Error;
        }
        if self.checking() && !self.status.paused {
            return EntryStatus::Checking;
        }
        // Paused means paused from the moment it is asked.
        if !self.record.wants_to_run {
            return if self.is_complete() { EntryStatus::Done } else { EntryStatus::Paused };
        }
        if self.status.paused {
            return if self.is_complete() { EntryStatus::Done } else { EntryStatus::Queued };
        }
        match self.status.state {
            DOWNLOADING_METADATA => EntryStatus::Metadata,
            _ if self.is_complete() => EntryStatus::Seeding,
            _ => EntryStatus::Downloading,
        }
    }
}

struct MetadataFetch {
    id: String,
    started: Instant,
}

pub struct Service {
    session: UniquePtr<Session>,
    pub settings: Settings,
    dir: DataDir,
    bind: Option<String>,
    entries: Vec<Entry>,
    events: Vec<Event>,
    pending_resume: HashSet<String>,
    fetches: Vec<MetadataFetch>,
    tracker_list: Vec<String>,
    applied: Option<(i64, i64)>,
    suspended: bool,
    ticks: u64,
    /// The last two minutes, for the graph.
    pub history: SpeedHistory,
    pub dht_nodes: i64,
    pub port_mapped: bool,
    pub slow_active: bool,
}

fn config(s: &Settings, bind: Option<&str>, limits: (i64, i64)) -> Config {
    let port = s.listen_port;
    let listen_interfaces = match bind {
        Some(ip) => format!("{ip}:{port}"),
        None => format!("0.0.0.0:{port},[::]:{port}"),
    };
    Config {
        listen_interfaces,
        user_agent: concat!("Torrent7/", env!("CARGO_PKG_VERSION")).to_string(),
        dht: s.dht,
        lsd: s.local_peer_discovery,
        upnp: s.port_forwarding,
        natpmp: s.port_forwarding,
        // The loopback tests stay on TCP, which is deterministic.
        utp: bind.is_none(),
        encryption: match s.encryption {
            EncryptionMode::Prefer => 0,
            EncryptionMode::Require => 1,
            EncryptionMode::Allow => 2,
        },
        connections: s.max_connections as i32,
        connection_speed: s.max_half_open as i32,
        down_limit: limits.0.clamp(0, i64::from(i32::MAX)) as i32,
        up_limit: limits.1.clamp(0, i64::from(i32::MAX)) as i32,
        disk_queue_bytes: (s.disk_cache_mib.max(1) * 1024 * 1024) as i32,
    }
}

fn minute_of_day() -> i64 {
    let now = Zoned::now();
    i64::from(now.hour()) * 60 + i64::from(now.minute())
}

fn priority_value(p: Priority) -> u8 {
    match p {
        Priority::DoNotDownload => 0,
        Priority::Lowest => 1,
        Priority::Low => 2,
        Priority::Normal => 4,
        Priority::High => 5,
        Priority::Highest => 6,
        Priority::Immediate => 7,
    }
}

/// A file's path inside the torrent's own folder, which is how records name files.
pub fn relative_path(meta: &TorrentMeta, full: &str) -> String {
    match full.split_once(['/', '\\']) {
        Some((_, rest)) if meta.multi_file => rest.to_string(),
        _ => full.to_string(),
    }
}

fn priorities_for(meta: &TorrentMeta, record: &Record) -> Vec<u8> {
    if record.file_priorities.is_empty() {
        return Vec::new();
    }
    // Slots not listed are padding files, which are never downloaded.
    let mut out = vec![0u8; meta.file_slots.max(0) as usize];
    for file in &meta.files {
        let wanted = record.file_priorities.get(&relative_path(meta, &file.path));
        if let Some(slot) = out.get_mut(file.index as usize) {
            *slot = priority_value(wanted.copied().unwrap_or_default());
        }
    }
    out
}

/// Records are keyed by the engine's id, and become file names, so only hex is allowed.
fn is_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Service {
    /// Starts the engine and restores the session. `bind` limits listening to one
    /// address, which the tests use to stay on 127.0.0.1.
    pub fn start(settings: Settings, dir: DataDir, bind: Option<String>) -> Result<Self, Error> {
        fs::create_dir_all(dir.torrents())?;
        fs::create_dir_all(dir.cache())?;
        let dht_state = fs::read(dir.cache().join("dht.state")).unwrap_or_default();
        let limits = policy::effective_limits(&settings, minute_of_day());
        let session = bridge::new_session(&config(&settings, bind.as_deref(), limits), &dht_state)?;

        let tracker_list = fs::read_to_string(dir.tracker_list())
            .map(|t| trackers::parse(&t))
            .unwrap_or_default();

        let mut service = Self {
            session,
            settings,
            dir,
            bind,
            entries: Vec::new(),
            events: Vec::new(),
            pending_resume: HashSet::new(),
            fetches: Vec::new(),
            tracker_list,
            applied: Some(limits),
            suspended: false,
            ticks: 0,
            history: SpeedHistory::new(120),
            dht_nodes: 0,
            port_mapped: false,
            slow_active: false,
        };

        for record in session::load(&service.dir) {
            let name = record.name.clone();
            if let Err(e) = service.restore(record) {
                log::error(&format!("could not restore {name}: {e}"));
                service.events.push(Event::Problem(format!("Could not restore \"{name}\": {e}")));
            }
        }
        service.session.post_updates();
        log::info(&format!(
            "started, {} torrents, port {}",
            service.entries.len(),
            service.settings.listen_port
        ));
        Ok(service)
    }

    fn resume_file(&self, id: &str) -> PathBuf {
        self.dir.cache().join(format!("{id}.resume"))
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.record.id == id)
    }

    /// For what the app records about a torrent, such as a virus scan.
    pub fn entry_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.record.id == id)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn down_rate(&self) -> u64 {
        self.entries.iter().map(Entry::down_rate).sum()
    }
    pub fn up_rate(&self) -> u64 {
        self.entries.iter().map(Entry::up_rate).sum()
    }
    pub fn connections(&self) -> i64 {
        self.entries.iter().map(|e| i64::from(e.status.connections)).sum()
    }
    pub fn listen_port(&self) -> u16 {
        self.session.listen_port()
    }

    fn restore(&mut self, mut record: Record) -> Result<(), Error> {
        record.id.make_ascii_lowercase();
        if !is_id(&record.id) {
            return Err(Error::Other("its record is damaged".into()));
        }
        // A portable folder carried to another machine keeps its torrents under a new path.
        let local = self.dir.torrents().join(format!("{}.torrent", record.id));
        if record.torrent_file.as_ref().is_none_or(|f| !Path::new(f).is_file()) && local.is_file() {
            record.torrent_file = Some(local.to_string_lossy().into_owned());
        }
        let torrent = record.torrent_file.as_ref().and_then(|f| fs::read(f).ok());
        if torrent.is_none() && record.magnet.is_none() {
            return Err(Error::Other(
                "its .torrent file is gone and there is no magnet link to fall back on".into(),
            ));
        }
        let resume = fs::read(self.resume_file(&record.id)).unwrap_or_default();
        let meta = torrent.as_deref().and_then(|t| bridge::parse_torrent(t).ok());
        // With nothing to say which pieces are on disk (an update from 0.2.0), check
        // the files once, even for a torrent that is paused.
        let check_only = resume.is_empty() && meta.is_some() && !record.wants_to_run;

        let mut spec = self.spec(&record, meta.as_ref());
        spec.torrent = torrent.unwrap_or_default();
        spec.magnet = record.magnet.clone().unwrap_or_default();
        spec.resume = resume;
        spec.paused = !check_only;
        spec.hold_data = check_only;
        spec.stop_when_ready = check_only;
        let engine_id = self.session.pin_mut().add(&spec)?;

        let mut entry = Entry::new(record);
        entry.checking_only = check_only;
        entry.status.paused = spec.paused;
        // A v2 or hybrid torrent saved under another hash takes the engine's name for it.
        entry.record.id = engine_id;
        entry.meta = meta;
        self.entries.push(entry);
        Ok(())
    }

    fn spec(&self, record: &Record, meta: Option<&TorrentMeta>) -> AddSpec {
        AddSpec {
            save_path: record.save_dir.clone(),
            sequential: record.sequential,
            down_limit: (record.down_limit_kib * 1024).clamp(0, i64::from(i32::MAX)) as i32,
            up_limit: (record.up_limit_kib * 1024).clamp(0, i64::from(i32::MAX)) as i32,
            max_connections: self.settings.max_connections_per_torrent as i32,
            file_priorities: meta.map(|m| priorities_for(m, record)).unwrap_or_default(),
            want_nothing: meta.is_none() && !record.file_priorities.is_empty(),
            ..AddSpec::default()
        }
    }

    pub fn add(&mut self, request: AddRequest) -> Result<String, Error> {
        let torrent = request.torrent.filter(|t| !t.is_empty());
        let magnet = request.magnet.filter(|m| !m.is_empty());
        let parsed = match (&torrent, &magnet) {
            (Some(bytes), _) => bridge::parse_torrent(bytes)?,
            (None, Some(uri)) => bridge::parse_magnet(uri)?,
            (None, None) => return Err(Error::Other("Nothing to add.".into())),
        };
        let id = parsed.id.clone();
        if let Some(existing) = self.entry(&id) {
            return Err(Error::Duplicate { id, name: existing.name().to_string() });
        }
        // The same magnet may still be fetching its file list for the add dialog.
        self.cancel_metadata(&id);

        let meta = torrent.is_some().then_some(parsed.clone());
        let mut record = Record {
            id: id.clone(),
            name: parsed.name.clone(),
            magnet: magnet.clone(),
            save_dir: request.save_dir.clone(),
            wants_to_run: request.start,
            sequential: request.sequential,
            added_utc: Timestamp::now(),
            ..Record::default()
        };
        for skip in request.skip {
            record.file_priorities.insert(skip, Priority::DoNotDownload);
        }
        fs::create_dir_all(&request.save_dir)?;
        if let Some(bytes) = &torrent {
            let file = self.dir.torrents().join(format!("{id}.torrent"));
            fs::write(&file, bytes)?;
            record.torrent_file = Some(file.to_string_lossy().into_owned());
        }
        let _ = fs::remove_file(self.resume_file(&id));

        let mut spec = self.spec(&record, meta.as_ref());
        spec.torrent = torrent.unwrap_or_default();
        spec.magnet = magnet.unwrap_or_default();
        // The queue starts it on the next pass.
        spec.paused = true;
        self.session.pin_mut().add(&spec)?;

        let mut entry = Entry::new(record);
        entry.meta = meta;
        log::info(&format!("added {} to {}", entry.name(), request.save_dir));
        self.entries.push(entry);
        self.boost(&id);
        self.save_session();
        self.events.push(Event::Added(id.clone()));
        self.run_queue();
        self.session.post_updates();
        Ok(id)
    }

    /// Starts asking the swarm for a magnet's file list, so the add dialog can show it
    /// before anything downloads. Returns the id to poll with `poll_metadata`.
    pub fn fetch_metadata(&mut self, magnet: &str) -> Result<String, Error> {
        let parsed = bridge::parse_magnet(magnet)?;
        if let Some(existing) = self.entry(&parsed.id) {
            return Err(Error::Duplicate { id: parsed.id.clone(), name: existing.name().to_string() });
        }
        self.cancel_metadata(&parsed.id);
        let temp = self.dir.cache().join("fetch");
        fs::create_dir_all(&temp)?;
        let spec = AddSpec {
            magnet: magnet.to_string(),
            save_path: temp.to_string_lossy().into_owned(),
            hold_data: true,
            max_connections: self.settings.max_connections_per_torrent as i32,
            ..AddSpec::default()
        };
        let id = self.session.pin_mut().add(&spec)?;
        self.fetches.push(MetadataFetch { id: id.clone(), started: Instant::now() });
        Ok(id)
    }

    /// The .torrent once the file list has arrived. Ends the fetch when it returns one.
    pub fn poll_metadata(&mut self, id: &str) -> Option<Vec<u8>> {
        if !self.fetches.iter().any(|f| f.id == id) {
            return None;
        }
        let bytes = self.session.torrent_file(id).ok()?;
        self.cancel_metadata(id);
        Some(bytes)
    }

    pub fn metadata_waited(&self, id: &str) -> Option<Duration> {
        self.fetches.iter().find(|f| f.id == id).map(|f| f.started.elapsed())
    }

    pub fn cancel_metadata(&mut self, id: &str) {
        if let Some(i) = self.fetches.iter().position(|f| f.id == id) {
            self.fetches.remove(i);
            self.session.pin_mut().remove(id, true);
        }
    }

    fn boost(&mut self, id: &str) {
        if !self.settings.tracker_boost {
            return;
        }
        // A magnet's private flag is unknown until its metadata arrives, so it waits.
        let Some(entry) = self.entry(id) else { return };
        if !entry.has_metadata() || entry.is_private() {
            return;
        }
        let existing = self.session.trackers(id);
        let have: Vec<&str> = existing.iter().map(|t| t.url.as_str()).collect();
        let tier = existing.iter().map(|t| t.tier).max().map_or(0, |t| t + 1).clamp(0, 250) as u8;
        let list: Vec<&str> = self
            .tracker_list
            .iter()
            .map(String::as_str)
            .chain(trackers::BUILT_IN.iter().copied())
            .collect();
        for url in trackers::missing(&have, &list) {
            self.session.add_tracker(id, url, tier);
        }
    }

    /// Takes a freshly downloaded community list.
    pub fn set_tracker_list(&mut self, list: Vec<String>) {
        self.tracker_list = list;
    }

    pub fn pause(&mut self, id: &str) {
        let Some(entry) = self.entry_mut(id) else { return };
        entry.record.wants_to_run = false;
        entry.record.forced = false;
        entry.status.paused = true;
        self.session.pause(id);
        self.save_resume(id);
        self.save_session();
    }

    pub fn resume(&mut self, id: &str, force: bool) {
        let ratio_limit = self.settings.seed_ratio_limit;
        let Some(entry) = self.entry_mut(id) else { return };
        entry.error = None;
        entry.checking_only = false;
        entry.record.wants_to_run = true;
        // Resuming a finished torrent past its ratio is a clear request to keep seeding.
        entry.record.forced =
            force || (entry.is_complete() && ratio_limit > 0.0 && entry.ratio() >= ratio_limit);
        self.session.release_data(id);
        self.save_session();
        self.run_queue();
        self.session.post_updates();
    }

    pub fn pause_all(&mut self) {
        let ids: Vec<String> = self.entries.iter().map(|e| e.record.id.clone()).collect();
        for id in ids {
            self.pause(&id);
        }
    }

    pub fn resume_all(&mut self) {
        for entry in &mut self.entries {
            entry.error = None;
            entry.checking_only = false;
            entry.record.wants_to_run = true;
            self.session.release_data(&entry.record.id);
        }
        self.save_session();
        self.run_queue();
        self.session.post_updates();
    }

    pub fn remove(&mut self, id: &str, delete_files: bool) {
        let Some(i) = self.entries.iter().position(|e| e.record.id == id) else { return };
        let entry = self.entries.remove(i);
        self.session.pin_mut().remove(id, delete_files);
        self.pending_resume.remove(id);
        // Only ever our own copy, never a path read from the session file.
        let _ = fs::remove_file(self.dir.torrents().join(format!("{id}.torrent")));
        let _ = fs::remove_file(self.resume_file(id));
        self.save_session();
        log::info(&format!(
            "removed {}{}",
            entry.name(),
            if delete_files { " and its files" } else { "" }
        ));
    }

    pub fn recheck(&mut self, id: &str) {
        let Some(entry) = self.entry_mut(id) else { return };
        entry.error = None;
        let then_pause = !entry.record.wants_to_run;
        entry.checking_only = then_pause;
        // Until the engine reports back, treat it as being checked.
        entry.status.state = CHECKING_FILES;
        entry.status.paused = false;
        self.session.recheck(id, then_pause);
        self.session.post_updates();
    }

    /// Moves the downloaded files and keeps going from the new place.
    pub fn move_to(&mut self, id: &str, dir: &str) -> Result<(), Error> {
        fs::create_dir_all(dir)?;
        let Some(entry) = self.entry_mut(id) else { return Ok(()) };
        entry.moving = true;
        self.session.move_storage(id, dir);
        Ok(())
    }

    pub fn set_sequential(&mut self, id: &str, on: bool) {
        let Some(entry) = self.entry_mut(id) else { return };
        entry.record.sequential = on;
        self.session.set_sequential(id, on);
        self.save_session();
    }

    pub fn set_limits(&mut self, id: &str, down_kib: i64, up_kib: i64) {
        let connections = self.settings.max_connections_per_torrent as i32;
        let cap = i64::from(i32::MAX) / 1024;
        let Some(entry) = self.entry_mut(id) else { return };
        entry.record.down_limit_kib = down_kib.clamp(0, cap);
        entry.record.up_limit_kib = up_kib.clamp(0, cap);
        let (down, up) = (entry.record.down_limit_kib * 1024, entry.record.up_limit_kib * 1024);
        self.session.set_limits(id, down as i32, up as i32, connections);
        self.save_session();
    }

    pub fn set_file_priority(&mut self, id: &str, relative: &str, priority: Priority) {
        let Some(entry) = self.entry_mut(id) else { return };
        if priority == Priority::Normal {
            entry.record.file_priorities.remove(relative);
        } else {
            entry.record.file_priorities.insert(relative.to_string(), priority);
        }
        self.apply_priorities(id);
        self.save_session();
    }

    fn apply_priorities(&mut self, id: &str) {
        let Some(entry) = self.entry(id) else { return };
        let Some(meta) = &entry.meta else { return };
        let mut priorities = priorities_for(meta, &entry.record);
        if priorities.is_empty() {
            // Everything back to normal.
            priorities = vec![0; meta.file_slots.max(0) as usize];
            for file in &meta.files {
                if let Some(slot) = priorities.get_mut(file.index as usize) {
                    *slot = 4;
                }
            }
        }
        self.session.set_file_priorities(id, &priorities);
    }

    pub fn files(&self, id: &str) -> Vec<bridge::FileRow> {
        self.session.files(id)
    }
    pub fn peers(&self, id: &str) -> Vec<bridge::PeerRow> {
        self.session.peers(id)
    }
    pub fn trackers(&self, id: &str) -> Vec<bridge::TrackerRow> {
        self.session.trackers(id)
    }
    pub fn piece_map(&self, id: &str) -> Vec<u8> {
        self.session.piece_map(id)
    }
    pub fn add_peer(&self, id: &str, ip: &str, port: u16) {
        self.session.connect_peer(id, ip, port);
    }

    pub fn apply_settings(&mut self, next: Settings) -> Result<(), Error> {
        let boost_turned_on = next.tracker_boost && !self.settings.tracker_boost;
        self.settings = next.normalised();
        self.settings.save(&self.dir)?;
        self.applied = None;
        self.apply_limits()?;
        let connections = self.settings.max_connections_per_torrent as i32;
        for e in &self.entries {
            let down = (e.record.down_limit_kib * 1024) as i32;
            let up = (e.record.up_limit_kib * 1024) as i32;
            self.session.set_limits(&e.record.id, down, up, connections);
        }
        if boost_turned_on {
            let ids: Vec<String> = self.entries.iter().map(|e| e.record.id.clone()).collect();
            for id in ids {
                self.boost(&id);
            }
        }
        Ok(())
    }

    /// Holds torrent traffic to a trickle while the speed test runs, so the test
    /// measures the line and not the line minus the torrents.
    pub fn suspend_traffic(&mut self, suspend: bool) {
        self.suspended = suspend;
        self.applied = None;
        if let Err(e) = self.apply_limits() {
            log::warn(&format!("limits: {e}"));
        }
    }

    fn apply_limits(&mut self) -> Result<(), Error> {
        let minute = minute_of_day();
        self.slow_active = policy::slow_now(&self.settings, minute);
        let limits = if self.suspended {
            (1024, 1024)
        } else {
            policy::effective_limits(&self.settings, minute)
        };
        if self.applied != Some(limits) {
            let config = config(&self.settings, self.bind.as_deref(), limits);
            self.session.pin_mut().apply(&config)?;
            self.applied = Some(limits);
        }
        Ok(())
    }

    fn handle_alerts(&mut self) {
        let mut updates = Vec::new();
        let alerts = self.session.pin_mut().pop_alerts(&mut updates);
        self.refresh(updates);
        for alert in alerts {
            let id = alert.id.clone();
            match alert.kind {
                ALERT_RESUME => {
                    self.pending_resume.remove(&id);
                    // A torrent removed since the request must not leave a file behind.
                    if self.entry(&id).is_some() {
                        let target = self.resume_file(&id);
                        let temp = target.with_extension("resume.tmp");
                        if let Err(e) = fs::write(&temp, &alert.data).and_then(|()| fs::rename(&temp, &target)) {
                            log::warn(&format!("resume data: {e}"));
                        }
                    }
                }
                ALERT_RESUME_FAILED => {
                    self.pending_resume.remove(&id);
                }
                ALERT_METADATA => self.catch_metadata(&id),
                ALERT_ERROR => {
                    if let Some(entry) = self.entry_mut(&id) {
                        let message = alert.message.clone();
                        if entry.error.as_deref() != Some(&message) {
                            entry.error = Some(message.clone());
                            let name = entry.name().to_string();
                            log::error(&format!("{name}: {message}"));
                            self.events.push(Event::Problem(format!("\"{name}\" stopped: {message}")));
                        }
                        self.session.pause(&id);
                    }
                }
                ALERT_MOVED => {
                    if let Some(entry) = self.entry_mut(&id) {
                        entry.moving = false;
                        entry.record.save_dir = alert.message.clone();
                        log::info(&format!("moved {} to {}", entry.name(), alert.message));
                        self.save_session();
                        self.save_resume(&id);
                    }
                }
                ALERT_MOVE_FAILED => {
                    if let Some(entry) = self.entry_mut(&id) {
                        entry.moving = false;
                        let text = format!("Could not move \"{}\": {}", entry.name(), alert.message);
                        log::error(&text);
                        self.events.push(Event::Problem(text));
                    }
                }
                ALERT_LISTEN_FAILED => log::warn(&alert.message),
                ALERT_PORT_MAPPED => self.port_mapped = true,
                ALERT_DHT_NODES => self.dht_nodes = alert.number,
                _ => {}
            }
        }
    }

    /// When a magnet's metadata lands, keep a copy so the next start does not need the
    /// swarm for it, then apply what was waiting on the file list.
    fn catch_metadata(&mut self, id: &str) {
        if self.entry(id).is_none_or(Entry::has_metadata) {
            return;
        }
        let Ok(meta) = self.session.metadata(id) else { return };
        match self.session.torrent_file(id) {
            Ok(bytes) => {
                let file = self.dir.torrents().join(format!("{id}.torrent"));
                match fs::write(&file, bytes) {
                    Ok(()) => {
                        if let Some(e) = self.entry_mut(id) {
                            e.record.torrent_file = Some(file.to_string_lossy().into_owned());
                        }
                    }
                    Err(e) => log::warn(&format!("metadata copy: {e}")),
                }
            }
            Err(e) => log::warn(&format!("metadata copy: {}", e.what())),
        }
        if let Some(e) = self.entry_mut(id) {
            e.record.name = meta.name.clone();
            e.meta = Some(meta);
        }
        self.apply_priorities(id);
        self.boost(id);
        self.save_session();
        self.events.push(Event::Metadata(id.to_string()));
    }

    fn save_resume(&mut self, id: &str) {
        self.pending_resume.insert(id.to_string());
        self.session.request_resume_data(id);
    }

    /// Reads what changed into the entries.
    fn refresh(&mut self, updates: Vec<Status>) {
        if updates.is_empty() {
            return;
        }
        let mut statuses: HashMap<String, Status> =
            updates.into_iter().map(|s| (s.id.clone(), s)).collect();
        let mut missing_meta = Vec::new();
        for entry in &mut self.entries {
            let Some(status) = statuses.remove(&entry.record.id) else { continue };
            // Payload counters restart with the session, so the deltas are tracked here.
            if status.session_download < entry.last_download {
                entry.last_download = 0;
            }
            if status.session_upload < entry.last_upload {
                entry.last_upload = 0;
            }
            entry.record.downloaded += status.session_download - entry.last_download;
            entry.record.uploaded += status.session_upload - entry.last_upload;
            entry.last_download = status.session_download;
            entry.last_upload = status.session_upload;
            if entry.meta.is_none() && status.has_metadata {
                missing_meta.push(entry.record.id.clone());
            }
            entry.status = status;
            // A report queued before a pause must not make it look running again.
            if !entry.record.wants_to_run && !entry.checking_only {
                entry.status.paused = true;
            }
        }
        // The alert is the usual way, this covers a magnet whose metadata was already known.
        for id in missing_meta {
            self.catch_metadata(&id);
        }
    }

    /// Once a second: counters, completion, ratio, queue, and a save now and then.
    pub fn tick(&mut self) {
        if let Err(e) = self.apply_limits() {
            log::warn(&format!("limits: {e}"));
        }
        self.handle_alerts();
        self.history.add(self.down_rate(), self.up_rate());

        let ratio_limit = self.settings.seed_ratio_limit;
        let mut completed = Vec::new();
        let mut stop = Vec::new();
        for e in &mut self.entries {
            let (down, up) = (e.down_rate(), e.up_rate());
            e.history.add(down, up);
            if e.checking_only && e.status.paused && !e.checking() {
                e.checking_only = false;
                self.session.release_data(&e.record.id);
            }
            if e.is_complete() && !e.checking() && e.record.completed_utc.is_none() {
                e.record.completed_utc = Some(Timestamp::now());
                completed.push((e.record.id.clone(), e.name().to_string()));
            }
            if ratio_limit > 0.0
                && e.is_complete()
                && e.record.wants_to_run
                && !e.record.forced
                && e.ratio() >= ratio_limit
            {
                e.record.wants_to_run = false;
                stop.push(e.record.id.clone());
                log::info(&format!("{} reached ratio {:.2}, stopped seeding", e.name(), e.ratio()));
            }
        }
        for (id, name) in completed {
            log::info(&format!("completed {name}"));
            self.save_resume(&id);
            self.save_session();
            self.events.push(Event::Completed(id));
        }
        for id in stop {
            self.session.pause(&id);
            self.save_resume(&id);
            self.save_session();
        }

        self.run_queue();
        // The answer to this is read on the next tick.
        self.session.post_updates();
        if self.settings.dht && self.ticks.is_multiple_of(15) {
            self.session.request_dht_stats();
        }

        self.ticks += 1;
        if self.ticks.is_multiple_of(60) {
            let busy: Vec<String> = self
                .entries
                .iter()
                .filter(|e| e.is_running() && (e.down_rate() > 0 || e.up_rate() > 0))
                .map(|e| e.record.id.clone())
                .collect();
            for id in busy {
                self.save_resume(&id);
            }
            self.save_session();
        }
    }

    fn run_queue(&mut self) {
        let queue: Vec<QueueEntry> = self
            .entries
            .iter()
            .filter(|e| e.error.is_none() && !e.moving && !e.checking_only)
            .map(|e| QueueEntry {
                id: e.record.id.clone(),
                wants_to_run: e.record.wants_to_run,
                complete: e.is_complete(),
                running: !e.status.paused,
                added: e.record.added_utc,
                forced: e.record.forced,
            })
            .collect();
        let decision = policy::decide_queue(&queue, self.settings.max_active_downloads as usize);
        for id in decision.start {
            self.session.resume(&id);
            if let Some(e) = self.entry_mut(&id) {
                e.status.paused = false;
            }
        }
        for id in decision.hold {
            self.session.pause(&id);
            if let Some(e) = self.entry_mut(&id) {
                e.status.paused = true;
            }
        }
    }

    pub fn save_session(&self) {
        let records: Vec<Record> = self.entries.iter().map(|e| e.record.clone()).collect();
        if let Err(e) = session::save(&self.dir, &records) {
            log::error(&format!("session save: {e}"));
        }
    }

    /// Stops cleanly: resume data is what makes the next start instant.
    pub fn shutdown(&mut self) {
        let ids: Vec<String> = self.fetches.iter().map(|f| f.id.clone()).collect();
        for id in ids {
            self.cancel_metadata(&id);
        }
        // One last look at the byte counters.
        self.session.post_updates();
        self.session.pin_mut().wait_for_alert(300);
        self.handle_alerts();
        self.session.pin_mut().pause_session();
        let all: Vec<String> =
            self.entries.iter().filter(|e| e.has_metadata()).map(|e| e.record.id.clone()).collect();
        for id in all {
            self.save_resume(&id);
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        while !self.pending_resume.is_empty() && Instant::now() < deadline {
            self.session.pin_mut().wait_for_alert(200);
            self.handle_alerts();
        }
        self.save_session();
        let _ = fs::write(self.dir.cache().join("dht.state"), self.session.dht_state());
        log::info("engine stopped");
    }
}
