//! One Torrent7 per user. Clicking a magnet link starts a second copy, which hands its
//! arguments to the first over a local pipe and leaves. The protocol is 0.2.0's: one
//! argument per line, an empty line meaning "come to the front".

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    thread,
};

#[cfg(not(windows))]
use interprocess::local_socket::GenericFilePath;
#[cfg(windows)]
use interprocess::local_socket::GenericNamespaced;
use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};
use t7_core::log;

/// A magnet link with many trackers is a few KiB; anything past this is not ours.
const MAX_MESSAGE: u64 = 256 * 1024;

/// A pipe's default access list lets only its owner write to it.
#[cfg(windows)]
fn address() -> io::Result<Name<'static>> {
    let user = std::env::var("USERNAME").unwrap_or_default();
    format!("torrent7-{}", user.to_lowercase()).to_ns_name::<GenericNamespaced>()
}

/// A socket file in a folder only this user can enter. An abstract socket, the other choice
/// on Linux, would let any account on the machine hand us torrents.
#[cfg(not(windows))]
fn socket_path() -> std::path::PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    match var("XDG_RUNTIME_DIR") {
        Some(runtime) => runtime.join("torrent7.sock"),
        None => var("HOME").unwrap_or_default().join(".torrent7.sock"),
    }
}

#[cfg(not(windows))]
fn address() -> io::Result<Name<'static>> {
    socket_path().to_fs_name::<GenericFilePath>()
}

/// True when another instance took the arguments.
pub fn hand_over(args: &[String]) -> bool {
    let Ok(mut stream) = address().and_then(Stream::connect) else { return false };
    let mut message = String::new();
    if args.is_empty() {
        message.push('\n');
    }
    for arg in args {
        message.push_str(&arg.replace(['\r', '\n'], " "));
        message.push('\n');
    }
    stream.write_all(message.as_bytes()).and_then(|()| stream.flush()).is_ok()
}

/// Listens for later launches. `received` gets each line, possibly empty.
pub fn listen(received: impl Fn(String) + Send + 'static) -> bool {
    // A crash leaves the socket file behind. Nobody answering on it means it is safe to remove.
    #[cfg(not(windows))]
    if address().and_then(Stream::connect).is_err() {
        let _ = std::fs::remove_file(socket_path());
    }
    let listener = address().and_then(|a| ListenerOptions::new().name(a).create_sync());
    let listener = match listener {
        Ok(l) => l,
        Err(e) => {
            log::warn(&format!("instance pipe: {e}"));
            return false;
        }
    };
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let reader = BufReader::new(stream.take(MAX_MESSAGE));
            for line in reader.lines().map_while(Result::ok).take(64) {
                received(line.trim().to_string());
            }
        }
    });
    true
}
