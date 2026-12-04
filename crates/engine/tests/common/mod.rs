//! Fixtures shared by the engine tests.
#![allow(dead_code)]

use std::{
    fs,
    net::TcpListener,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use t7_core::{
    paths::DataDir,
    settings::{EncryptionMode, Settings},
};
use t7_engine::{
    create_torrent_file,
    service::{AddRequest, Service},
};

pub const HYBRID: u8 = 0;
pub const V1: u8 = 1;
pub const V2: u8 = 2;

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub fn noise(len: usize, mut state: u64) -> Vec<u8> {
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

pub struct Fixture {
    pub root: PathBuf,
    pub big: Vec<u8>,
    pub torrent: Vec<u8>,
}

impl Fixture {
    pub fn new(name: &str, version: u8) -> Self {
        let root = std::env::temp_dir().join(format!("t7-loop-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let content = root.join("seed").join("Loopback");
        fs::create_dir_all(&content).unwrap();
        let big = noise(6 * 1024 * 1024 + 12345, 1 + u64::from(version));
        fs::write(content.join("big.bin"), &big).unwrap();
        fs::write(content.join("skip-me.bin"), noise(300 * 1024, 99)).unwrap();
        let torrent = create_torrent_file(content.to_str().unwrap(), 256 * 1024, version, false, &Vec::new()).unwrap();
        Self { root, big, torrent }
    }

    pub fn service(&self, who: &str, encryption: EncryptionMode) -> Service {
        self.service_with(who, |s| s.encryption = encryption)
    }

    pub fn service_with(&self, who: &str, change: impl FnOnce(&mut Settings)) -> Service {
        let mut settings = Settings {
            download_dir: self.root.join(who).to_string_lossy().into_owned(),
            listen_port: u32::from(free_port()),
            dht: false,
            local_peer_discovery: false,
            port_forwarding: false,
            tracker_boost: false,
            ..Settings::default()
        };
        change(&mut settings);
        let settings = settings.normalised();
        let data = DataDir::at(self.root.join(format!("{who}-data")));
        Service::start(settings, data, Some("127.0.0.1".into())).unwrap()
    }

    pub fn request(&self, who: &str) -> AddRequest {
        AddRequest {
            torrent: Some(self.torrent.clone()),
            save_dir: self.root.join(who).to_string_lossy().into_owned(),
            start: true,
            ..AddRequest::default()
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub fn wait(what: &str, services: &mut [&mut Service], mut done: impl FnMut(&mut [&mut Service]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(45);
    while !done(services) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {}", describe(services));
        for s in services.iter_mut() {
            s.tick();
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn describe(services: &[&mut Service]) -> String {
    services
        .iter()
        .flat_map(|s| s.entries())
        .map(|e| format!("{:?} {:.1}% conns {} err {:?}", e.kind(), e.progress(), e.status.connections, e.error))
        .collect::<Vec<_>>()
        .join(" | ")
}

pub fn seeding(fx: &Fixture, encryption: EncryptionMode) -> (Service, String) {
    let mut seeder = fx.service("seed", encryption);
    let id = seeder.add(fx.request("seed")).unwrap();
    wait("the seeder to check its files", &mut [&mut seeder], |s| s[0].entries()[0].is_complete());
    (seeder, id)
}
