//! Measures what the engine costs while nothing moves: `idle <torrents>`. Bound to
//! 127.0.0.1, ticking once a second like the app.

use std::{fs, thread, time::Duration};

use t7_core::{paths::DataDir, settings::Settings};
use t7_engine::{
    create_torrent_file,
    service::{AddRequest, Service},
};

fn main() {
    let count: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0);
    let root = std::env::temp_dir().join(format!("t7-idle-{}", std::process::id()));
    let settings = Settings {
        download_dir: root.join("dl").to_string_lossy().into_owned(),
        dht: false,
        local_peer_discovery: false,
        port_forwarding: false,
        tracker_boost: false,
        max_active_downloads: 100,
        ..Settings::default()
    }
    .normalised();
    let mut service =
        Service::start(settings, DataDir::at(root.join("data")), Some("127.0.0.1".into())).unwrap();
    for i in 0..count {
        let dir = root.join(format!("dl/t{i}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("file.bin"), vec![i as u8; 128 * 1024 + i]).unwrap();
        let torrent = create_torrent_file(dir.to_str().unwrap(), 32 * 1024, 1, false, &Vec::new()).unwrap();
        service
            .add(AddRequest {
                torrent: Some(torrent),
                save_dir: root.join("dl").to_string_lossy().into_owned(),
                start: true,
                ..AddRequest::default()
            })
            .unwrap();
    }
    println!("ready");
    for _ in 0..45 {
        service.tick();
        thread::sleep(Duration::from_secs(1));
    }
    service.shutdown();
    drop(service);
    let _ = fs::remove_dir_all(root);
}
