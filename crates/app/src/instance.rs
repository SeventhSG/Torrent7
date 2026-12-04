//! One Torrent7 per user. Clicking a magnet link starts a second copy, which hands its
//! arguments to the first over a local pipe and leaves. The protocol is 0.2.0's: one
//! argument per line, an empty line meaning "come to the front".

use std::{
    io::{BufRead, BufReader, Read, Write},
    thread,
};

use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream, prelude::*};
use t7_core::log;

/// A magnet link with many trackers is a few KiB; anything past this is not ours.
const MAX_MESSAGE: u64 = 256 * 1024;

fn name() -> String {
    let user = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default();
    format!("torrent7-{}", user.to_lowercase())
}

/// True when another instance took the arguments.
pub fn hand_over(args: &[String]) -> bool {
    let name = name();
    let Ok(name) = name.as_str().to_ns_name::<GenericNamespaced>() else { return false };
    let Ok(mut stream) = Stream::connect(name) else { return false };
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
    let name = name();
    let listener = name
        .as_str()
        .to_ns_name::<GenericNamespaced>()
        .and_then(|n| ListenerOptions::new().name(n).create_sync());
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
