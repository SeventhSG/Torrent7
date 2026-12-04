//! Everything Torrent7 asks the internet or another program: .torrent links, the tracker
//! list, the update check, the speed test and the virus scan. All of it blocks, so the app
//! calls it from a worker thread.

pub mod fetch;
pub mod scan;
pub mod speedtest;

pub const USER_AGENT: &str = concat!("Torrent7/", env!("CARGO_PKG_VERSION"));
