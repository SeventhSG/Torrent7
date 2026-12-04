//! The whole boundary with libtorrent. Everything crossing it is a plain value.

#[cxx::bridge(namespace = "t7")]
pub mod bridge {
    #[derive(Clone, Debug, Default)]
    struct Config {
        listen_interfaces: String,
        user_agent: String,
        dht: bool,
        lsd: bool,
        upnp: bool,
        natpmp: bool,
        utp: bool,
        /// 0 prefer encryption, 1 require it, 2 allow either.
        encryption: u8,
        connections: i32,
        connection_speed: i32,
        /// Bytes per second, 0 for no limit.
        down_limit: i32,
        up_limit: i32,
        disk_queue_bytes: i32,
    }

    #[derive(Default)]
    struct AddSpec {
        torrent: Vec<u8>,
        magnet: String,
        resume: Vec<u8>,
        save_path: String,
        paused: bool,
        /// Fetch metadata and connect to peers, but download nothing.
        hold_data: bool,
        sequential: bool,
        /// Check the files, then pause.
        stop_when_ready: bool,
        down_limit: i32,
        up_limit: i32,
        max_connections: i32,
        /// One per file, 0 (skip) to 7. Empty leaves every file at normal.
        file_priorities: Vec<u8>,
        /// A magnet with unticked files: want nothing until priorities are set from the
        /// file list. Setting them after it arrives would race the download.
        want_nothing: bool,
        trackers: Vec<String>,
    }

    #[derive(Clone, Debug, Default)]
    struct FileMeta {
        index: i32,
        path: String,
        size: i64,
    }

    #[derive(Clone, Debug, Default)]
    struct TorrentMeta {
        id: String,
        name: String,
        total_size: i64,
        files: Vec<FileMeta>,
        file_slots: i32,
        multi_file: bool,
        private_torrent: bool,
        piece_length: i32,
        pieces: i32,
        comment: String,
        trackers: Vec<String>,
        web_seeds: Vec<String>,
        has_v1: bool,
        has_v2: bool,
    }

    #[derive(Clone, Debug, Default)]
    struct Status {
        id: String,
        name: String,
        save_path: String,
        /// libtorrent's state_t.
        state: u8,
        paused: bool,
        has_metadata: bool,
        finished: bool,
        seeding: bool,
        moving: bool,
        progress: f32,
        total_wanted: i64,
        total_wanted_done: i64,
        /// Payload bytes since this torrent was added to this session.
        session_download: i64,
        session_upload: i64,
        down_rate: i32,
        up_rate: i32,
        seeds: i32,
        peers: i32,
        connections: i32,
        candidates: i32,
        error: String,
    }

    #[derive(Clone, Debug, Default)]
    struct PeerRow {
        address: String,
        client: String,
        progress: f32,
        down_rate: i32,
        up_rate: i32,
        incoming: bool,
        encrypted: bool,
        utp: bool,
        web_seed: bool,
    }

    #[derive(Clone, Debug, Default)]
    struct TrackerRow {
        url: String,
        tier: i32,
        working: bool,
        updating: bool,
        message: String,
    }

    #[derive(Clone, Debug, Default)]
    struct FileRow {
        index: i32,
        path: String,
        size: i64,
        done: i64,
        priority: u8,
    }

    #[derive(Clone, Debug, Default)]
    struct Alert {
        /// 1 resume data, 2 resume failed, 3 metadata, 4 torrent error, 5 moved,
        /// 6 move failed, 7 listen failed, 8 port mapped, 9 DHT nodes, 10 listening.
        kind: u8,
        id: String,
        message: String,
        data: Vec<u8>,
        number: i64,
    }

    unsafe extern "C++" {
        include!("shim.h");

        type Session;

        fn new_session(config: &Config, dht_state: &[u8]) -> Result<UniquePtr<Session>>;
        fn apply(self: Pin<&mut Session>, config: &Config) -> Result<()>;
        fn add(self: Pin<&mut Session>, spec: &AddSpec) -> Result<String>;
        fn contains(self: &Session, id: &str) -> bool;
        fn remove(self: Pin<&mut Session>, id: &str, delete_files: bool);
        fn pause(self: &Session, id: &str);
        fn resume(self: &Session, id: &str);
        fn recheck(self: &Session, id: &str, then_pause: bool);
        fn move_storage(self: &Session, id: &str, dir: &str);
        fn set_limits(self: &Session, id: &str, down: i32, up: i32, connections: i32);
        fn set_sequential(self: &Session, id: &str, on: bool);
        fn set_file_priorities(self: &Session, id: &str, priorities: &[u8]);
        fn release_data(self: &Session, id: &str);
        fn add_tracker(self: &Session, id: &str, url: &str, tier: u8);
        fn connect_peer(self: &Session, id: &str, ip: &str, port: u16);
        fn request_resume_data(self: &Session, id: &str);
        fn request_dht_stats(self: &Session);
        /// Asks for the torrents that changed since the last time. The answer arrives
        /// with a later `pop_alerts`, into its `updates`.
        fn post_updates(self: &Session);
        fn metadata(self: &Session, id: &str) -> Result<TorrentMeta>;
        fn torrent_file(self: &Session, id: &str) -> Result<Vec<u8>>;
        fn files(self: &Session, id: &str) -> Vec<FileRow>;
        fn peers(self: &Session, id: &str) -> Vec<PeerRow>;
        fn trackers(self: &Session, id: &str) -> Vec<TrackerRow>;
        /// One byte per piece, 1 when it is on disk.
        fn piece_map(self: &Session, id: &str) -> Vec<u8>;
        fn pop_alerts(self: Pin<&mut Session>, updates: &mut Vec<Status>) -> Vec<Alert>;
        fn wait_for_alert(self: Pin<&mut Session>, millis: i32) -> bool;
        fn listen_port(self: &Session) -> u16;
        fn dht_state(self: &Session) -> Vec<u8>;
        /// Stops disk and network activity ahead of the destructor.
        fn pause_session(self: Pin<&mut Session>);

        fn parse_torrent(data: &[u8]) -> Result<TorrentMeta>;
        fn parse_magnet(uri: &str) -> Result<TorrentMeta>;
        /// `version`: 0 hybrid, 1 v1 only, 2 v2 only.
        fn create_torrent_file(path: &str, piece_length: i32, version: u8, private_torrent: bool,
            trackers: &Vec<String>) -> Result<Vec<u8>>;
        fn engine_version() -> String;
    }
}
