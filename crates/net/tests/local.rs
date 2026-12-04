//! The speed test and the .torrent fetch against a small server on 127.0.0.1.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::Duration,
};

use t7_net::{fetch, speedtest};

static UPLOADED: AtomicU64 = AtomicU64::new(0);

fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || answer(stream));
        }
    });
    base
}

fn answer(mut stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    loop {
        let mut request = String::new();
        if reader.read_line(&mut request).unwrap_or(0) == 0 {
            return;
        }
        let mut length = 0u64;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            if line.trim().is_empty() {
                break;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
        }
        let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
        if length > 0 {
            let n = std::io::copy(&mut (&mut reader).take(length), &mut std::io::sink()).unwrap_or(0);
            UPLOADED.fetch_add(n, Ordering::Relaxed);
        }
        let size: u64 = match path.as_str() {
            "/big.torrent" => fetch::MAX_TORRENT + 1,
            "/missing" => {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                continue;
            }
            p => p.split("bytes=").nth(1).and_then(|n| n.parse().ok()).unwrap_or(0),
        };
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n");
        if stream.write_all(head.as_bytes()).is_err()
            || std::io::copy(&mut std::io::repeat(b'x').take(size), &mut stream).is_err()
        {
            return;
        }
    }
}

#[test]
fn speed_test_measures_both_ways() {
    let options = speedtest::Options {
        base: serve(),
        phase: Duration::from_millis(900),
        warmup: Duration::from_millis(100),
    };
    let mut phases = Vec::new();
    let result = speedtest::run(&options, &AtomicBool::new(false), &mut |p| {
        if phases.last() != Some(&p.phase) {
            phases.push(p.phase);
        }
    })
    .unwrap();
    assert!(result.down_bps > 1_000_000 && result.up_bps > 1_000_000, "{result:?}");
    assert!(UPLOADED.load(Ordering::Relaxed) > 1_000_000, "the server received the upload");
    assert_eq!(phases.len(), 3);
}

#[test]
fn cancelling_stops_it() {
    let options = speedtest::Options { base: serve(), ..Default::default() };
    let error = speedtest::run(&options, &AtomicBool::new(true), &mut |_| {}).unwrap_err();
    assert_eq!(error, "Cancelled.");
}

#[test]
fn torrent_fetch_is_bounded() {
    let base = serve();
    assert_eq!(fetch::torrent(&format!("{base}/x?bytes=10")).unwrap().len(), 10);
    assert!(fetch::torrent(&format!("{base}/big.torrent")).unwrap_err().contains("too large"));
    assert_eq!(fetch::torrent(&format!("{base}/missing")).unwrap_err(), "The site answered 404.");
}
