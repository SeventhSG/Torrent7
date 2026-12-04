//! Real downloads between two services on this machine, over 127.0.0.1. Nothing leaves
//! the machine: no trackers, DHT, local discovery or port forwarding, and the files are
//! random bytes made for the test.

mod common;

use std::{
    collections::HashSet,
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use common::*;
use t7_core::settings::EncryptionMode;
use t7_engine::{
    parse_torrent,
    service::{EntryStatus, Event},
};

fn transfer(name: &str, version: u8, encryption: EncryptionMode) {
    let fx = Fixture::new(name, version);
    let (mut seeder, _) = seeding(&fx, encryption);
    let mut leecher = fx.service("leech", encryption);

    let mut request = fx.request("leech");
    request.skip = HashSet::from(["skip-me.bin".to_string()]);
    let id = leecher.add(request).unwrap();
    assert_eq!(leecher.entries().len(), 1);
    let wanted = leecher.entry(&id).unwrap().meta.as_ref().unwrap().files.len();
    assert_eq!(wanted, 2, "padding files must not be listed");

    let skipped = leecher.files(&id).into_iter().find(|f| f.path.ends_with("skip-me.bin")).unwrap();
    assert_eq!(skipped.priority, 0, "an unticked file is set to skip");

    // Download in order must switch both ways without disturbing anything.
    leecher.set_sequential(&id, true);
    leecher.set_sequential(&id, false);

    // Slow enough that the peers can be looked at while data is moving.
    leecher.set_limits(&id, 1536, 0);
    let port = seeder.listen_port();
    let mut completed = false;
    let mut encrypted_seen = false;
    let mut ticks = 0;
    wait("the download", &mut [&mut leecher, &mut seeder], |s| {
        if ticks % 10 == 0 && s[0].connections() == 0 {
            s[0].add_peer(&id, "127.0.0.1", port);
        }
        ticks += 1;
        let peers = s[0].peers(&id);
        encrypted_seen |= !peers.is_empty();
        if encryption == EncryptionMode::Require {
            assert!(peers.iter().all(|p| p.encrypted), "a peer connected without encryption");
        }
        completed |= s[0].take_events().iter().any(|e| matches!(e, Event::Completed(_)));
        completed
    });
    assert!(encrypted_seen, "no peer was ever listed");

    let entry = leecher.entry(&id).unwrap();
    assert!(entry.record.completed_utc.is_some());
    assert!(entry.record.downloaded as usize >= fx.big.len(), "counted {}", entry.record.downloaded);

    leecher.pause(&id);
    leecher.tick();
    let entry = leecher.entry(&id).unwrap();
    assert!(!entry.is_running(), "pause stops it");
    assert_eq!(entry.kind(), EntryStatus::Done);

    leecher.shutdown();
    let got = fx.root.join("leech/Loopback/big.bin");
    assert!(fs::read(&got).unwrap() == fx.big, "the file is not byte for byte the original");
    let session = fs::read_to_string(fx.root.join("leech-data/session.json")).unwrap();
    assert!(session.contains(&id));
    assert!(fx.root.join(format!("leech-data/cache/{id}.resume")).is_file(), "resume data written");
    drop(leecher);

    // Starting again must remember it without anyone telling it anything.
    let mut again = fx.service("leech", encryption);
    wait("the restart", &mut [&mut again], |s| s[0].entries().first().is_some_and(|e| e.is_complete()));
    assert_eq!(again.entries()[0].kind(), EntryStatus::Done);

    again.remove(&id, false);
    assert!(again.entries().is_empty());
    thread::sleep(Duration::from_millis(300));
    assert!(got.is_file(), "remove keeps the files when asked to");
    seeder.shutdown();
}

#[test]
fn v1_download() {
    transfer("v1", V1, EncryptionMode::Prefer);
}

#[test]
fn hybrid_download() {
    transfer("hybrid", HYBRID, EncryptionMode::Allow);
}

#[test]
fn v2_only_download() {
    let fx = Fixture::new("v2check", V2);
    let meta = parse_torrent(&fx.torrent).unwrap();
    assert!(meta.has_v2 && !meta.has_v1);
    assert_eq!(meta.id.len(), 64);
    drop(fx);
    transfer("v2", V2, EncryptionMode::Prefer);
}

#[test]
fn encryption_required() {
    transfer("mse", V1, EncryptionMode::Require);
}

/// An upgrade from 0.2.0 has a session and a .torrent but no resume data we can read:
/// the files are checked once, and a paused torrent stays paused.
#[test]
fn restores_a_paused_record_without_resume_data() {
    let fx = Fixture::new("upgrade", V1);
    let id = parse_torrent(&fx.torrent).unwrap().id;
    let data = fx.root.join("seed-data");
    fs::create_dir_all(data.join("torrents")).unwrap();
    fs::write(data.join("torrents").join(format!("{id}.torrent")), &fx.torrent).unwrap();
    let record = format!(
        r#"[{{"Id":"{id}","Name":"Loopback","TorrentFile":null,"Magnet":null,"SaveDir":{:?},
            "WantsToRun":false,"AddedUtc":"2026-10-22T18:20:47.1234567Z","FilePriorities":{{}}}}]"#,
        fx.root.join("seed").to_string_lossy()
    );
    fs::write(data.join("session.json"), record).unwrap();

    let mut service = fx.service("seed", EncryptionMode::Prefer);
    assert_eq!(service.entries().len(), 1);
    wait("the check", &mut [&mut service], |s| {
        let e = &s[0].entries()[0];
        e.is_complete() && e.status.paused
    });
    assert_eq!(service.entries()[0].kind(), EntryStatus::Done);
}

/// The smallest HTTP server that serves byte ranges, standing in for a web seed.
fn serve(root: PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let root = root.clone();
            thread::spawn(move || answer(stream, &root));
        }
    });
    port
}

fn answer(mut stream: TcpStream, root: &Path) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    loop {
        let mut request = String::new();
        if reader.read_line(&mut request).unwrap_or(0) == 0 {
            return;
        }
        let mut range = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            if line.trim().is_empty() {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                && let Some((a, b)) = v.trim().split_once('-')
            {
                range = Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
            }
        }
        let path = request.split_whitespace().nth(1).unwrap_or("/").trim_start_matches('/');
        let Ok(body) = fs::read(root.join(path)) else {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            continue;
        };
        let (a, b) = range.unwrap_or((0, body.len() - 1));
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {a}-{b}/{}\r\n\r\n",
            b - a + 1,
            body.len()
        );
        if stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body[a..=b])).is_err() {
            return;
        }
    }
}

/// A magnet with no peers at all, finished from a web server alone.
#[test]
fn web_seed_download() {
    let fx = Fixture::new("webseed", V1);
    let port = serve(fx.root.join("seed"));
    // url-list sits outside the info dictionary, so adding it keeps the info hash.
    let mut torrent = fx.torrent.clone();
    assert_eq!(torrent.pop(), Some(b'e'));
    let url = format!("http://127.0.0.1:{port}/");
    torrent.extend_from_slice(format!("8:url-list{}:{url}e", url.len()).as_bytes());
    assert_eq!(parse_torrent(&torrent).unwrap().web_seeds, [url]);

    let mut leecher = fx.service("leech", EncryptionMode::Prefer);
    let mut request = fx.request("leech");
    request.torrent = Some(torrent);
    let id = leecher.add(request).unwrap();
    wait("the web seed", &mut [&mut leecher], |s| s[0].entry(&id).unwrap().is_complete());
    leecher.shutdown();
    assert!(fs::read(fx.root.join("leech/Loopback/big.bin")).unwrap() == fx.big);
}
