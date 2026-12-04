//! The parts of the service the interface leans on, each against the real engine on
//! 127.0.0.1.

mod common;

use std::{collections::HashSet, fs};

use common::*;
use t7_core::{session::Priority, settings::EncryptionMode};
use t7_engine::{
    create_torrent_file, parse_torrent,
    service::{AddRequest, EntryStatus},
};

#[test]
fn magnet_fetches_metadata_and_keeps_the_skip() {
    let fx = Fixture::new("magnet", V1);
    let (mut seeder, _) = seeding(&fx, EncryptionMode::Prefer);
    let mut leecher = fx.service("leech", EncryptionMode::Prefer);
    let id = parse_torrent(&fx.torrent).unwrap().id;

    let mut request = fx.request("leech");
    request.torrent = None;
    request.magnet = Some(format!("magnet:?xt=urn:btih:{id}&dn=Loopback"));
    request.skip = HashSet::from(["skip-me.bin".to_string()]);
    assert_eq!(leecher.add(request).unwrap(), id);
    assert!(!leecher.entry(&id).unwrap().has_metadata());

    let port = seeder.listen_port();
    let mut ticks = 0;
    wait("the magnet", &mut [&mut leecher, &mut seeder], |s| {
        if ticks % 10 == 0 && s[0].connections() == 0 {
            s[0].add_peer(&id, "127.0.0.1", port);
        }
        ticks += 1;
        s[0].entry(&id).unwrap().is_complete()
    });
    let skipped = leecher.files(&id).into_iter().find(|f| f.path.ends_with("skip-me.bin")).unwrap();
    assert_eq!(skipped.priority, 0);
    assert!(fx.root.join(format!("leech-data/torrents/{id}.torrent")).is_file(), "metadata saved");
    leecher.shutdown();
    assert!(fs::read(fx.root.join("leech/Loopback/big.bin")).unwrap() == fx.big);
}

#[test]
fn the_add_dialog_can_ask_for_a_file_list() {
    let fx = Fixture::new("filelist", V1);
    let (mut seeder, _) = seeding(&fx, EncryptionMode::Prefer);
    let mut leecher = fx.service("leech", EncryptionMode::Prefer);
    let id = parse_torrent(&fx.torrent).unwrap().id;

    assert_eq!(leecher.fetch_metadata(&format!("magnet:?xt=urn:btih:{id}")).unwrap(), id);
    let port = seeder.listen_port();
    let mut got = None;
    let mut ticks = 0;
    wait("the file list", &mut [&mut leecher, &mut seeder], |s| {
        if ticks % 10 == 0 {
            s[0].add_peer(&id, "127.0.0.1", port);
        }
        ticks += 1;
        got = s[0].poll_metadata(&id);
        got.is_some()
    });
    assert_eq!(parse_torrent(&got.unwrap()).unwrap().files.len(), 2);
    assert!(leecher.entries().is_empty(), "asking must not add it to the list");
}

#[test]
fn moving_keeps_it_seeding_from_the_new_place() {
    let fx = Fixture::new("move", V1);
    let (mut seeder, id) = seeding(&fx, EncryptionMode::Prefer);
    let target = fx.root.join("moved");
    seeder.move_to(&id, target.to_str().unwrap()).unwrap();
    wait("the move", &mut [&mut seeder], |s| !s[0].entry(&id).unwrap().moving);
    assert!(target.join("Loopback/big.bin").is_file());
    assert!(!fx.root.join("seed/Loopback/big.bin").exists());
    let record = &seeder.entry(&id).unwrap().record;
    assert!(record.save_dir.ends_with("moved"), "{}", record.save_dir);
    wait("seeding again", &mut [&mut seeder], |s| s[0].entry(&id).unwrap().kind() == EntryStatus::Seeding);
}

#[test]
fn rechecking_a_paused_torrent_leaves_it_paused() {
    let fx = Fixture::new("recheck", V1);
    let (mut seeder, id) = seeding(&fx, EncryptionMode::Prefer);
    seeder.pause(&id);
    wait("the pause", &mut [&mut seeder], |s| s[0].entry(&id).unwrap().status.paused);

    // Damage one piece, so the check has something to find.
    let file = fx.root.join("seed/Loopback/big.bin");
    let mut bytes = fs::read(&file).unwrap();
    bytes[1000] ^= 0xff;
    fs::write(&file, bytes).unwrap();

    seeder.recheck(&id);
    wait("the check", &mut [&mut seeder], |s| {
        let e = s[0].entry(&id).unwrap();
        e.status.paused && !e.is_complete() && e.progress() > 50.0
    });
    for _ in 0..10 {
        seeder.tick();
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let e = seeder.entry(&id).unwrap();
    assert!(e.status.paused && !e.record.wants_to_run);
    assert_eq!(e.kind(), EntryStatus::Paused);
}

/// A second torrent with its own content, so two can wait in line.
fn second_torrent(fx: &Fixture) -> Vec<u8> {
    let content = fx.root.join("seed2/Other");
    fs::create_dir_all(&content).unwrap();
    fs::write(content.join("other.bin"), noise(1024 * 1024, 5)).unwrap();
    create_torrent_file(content.to_str().unwrap(), 256 * 1024, V1, false, &Vec::new()).unwrap()
}

#[test]
fn the_queue_runs_one_download_at_a_time() {
    let fx = Fixture::new("queue", V1);
    let mut service = fx.service_with("leech", |s| s.max_active_downloads = 1);
    let first = service.add(fx.request("leech")).unwrap();
    let mut request = fx.request("leech");
    request.torrent = Some(second_torrent(&fx));
    let second = service.add(request).unwrap();

    wait("the first to start", &mut [&mut service], |s| {
        s[0].entry(&first).unwrap().kind() == EntryStatus::Downloading
    });
    assert_eq!(service.entry(&second).unwrap().kind(), EntryStatus::Queued);
    service.pause(&first);
    wait("the second to take its place", &mut [&mut service], |s| {
        s[0].entry(&second).unwrap().kind() == EntryStatus::Downloading
    });
}

#[test]
fn seeding_stops_at_the_ratio() {
    let fx = Fixture::new("ratio", V1);
    let mut seeder = fx.service_with("seed", |s| s.seed_ratio_limit = 0.01);
    let id = seeder.add(fx.request("seed")).unwrap();
    wait("the check", &mut [&mut seeder], |s| s[0].entry(&id).unwrap().is_complete());
    let mut leecher = fx.service("leech", EncryptionMode::Prefer);
    leecher.add(fx.request("leech")).unwrap();
    let port = seeder.listen_port();
    let mut ticks = 0;
    wait("the ratio stop", &mut [&mut leecher, &mut seeder], |s| {
        if ticks % 10 == 0 && s[0].connections() == 0 {
            s[0].add_peer(&id, "127.0.0.1", port);
        }
        ticks += 1;
        !s[1].entry(&id).unwrap().record.wants_to_run
    });
    assert!(seeder.entry(&id).unwrap().ratio() >= 0.01);
}

/// 0.2.0 stored skipped files by their path with the platform's separator. A mismatch
/// would quietly download files the user had unticked.
#[test]
fn skipped_files_in_subfolders_stay_skipped() {
    let fx = Fixture::new("subfolder", V1);
    let content = fx.root.join("seed3/Tree");
    fs::create_dir_all(content.join("extras")).unwrap();
    fs::write(content.join("main.bin"), noise(300 * 1024, 3)).unwrap();
    fs::write(content.join("extras").join("bonus.bin"), noise(300 * 1024, 4)).unwrap();
    let torrent = create_torrent_file(content.to_str().unwrap(), 256 * 1024, V1, false, &Vec::new()).unwrap();

    let key = format!("extras{}bonus.bin", std::path::MAIN_SEPARATOR);
    let mut service = fx.service("leech", EncryptionMode::Prefer);
    let id = service
        .add(AddRequest {
            torrent: Some(torrent),
            save_dir: fx.root.join("leech").to_string_lossy().into_owned(),
            start: true,
            skip: HashSet::from([key.clone()]),
            ..AddRequest::default()
        })
        .unwrap();
    let files = service.files(&id);
    let bonus = files.iter().find(|f| f.path.ends_with("bonus.bin")).unwrap();
    let main = files.iter().find(|f| f.path.ends_with("main.bin")).unwrap();
    assert_eq!((bonus.priority, main.priority), (0, 4));
    assert_eq!(service.entry(&id).unwrap().record.file_priorities[&key], Priority::DoNotDownload);

    service.set_file_priority(&id, &key, Priority::Normal);
    wait("the change", &mut [&mut service], |s| s[0].files(&id).iter().all(|f| f.priority == 4));
}

#[test]
fn private_torrents_never_get_extra_trackers() {
    let fx = Fixture::new("private", V1);
    let content = fx.root.join("seed/Loopback");
    let path = content.to_str().unwrap();
    let private = create_torrent_file(path, 256 * 1024, V1, true, &Vec::new()).unwrap();
    // No tracker is reachable on loopback, so adding the list costs nothing.
    let mut service = fx.service_with("leech", |s| {
        s.tracker_boost = true;
        s.max_active_downloads = 1;
    });
    let public_id = service.add(fx.request("leech")).unwrap();
    service.pause(&public_id);
    assert!(!service.trackers(&public_id).is_empty(), "a public torrent is boosted");

    let mut request = fx.request("leech2");
    request.torrent = Some(private);
    request.start = false;
    let private_id = service.add(request).unwrap();
    assert!(service.entry(&private_id).unwrap().is_private());
    assert!(service.trackers(&private_id).is_empty());
}
