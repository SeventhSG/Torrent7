//! Well run public trackers added to public torrents. Private torrents are never touched:
//! announcing one anywhere else breaks its tracker's rules and can get an account banned.

use std::collections::HashSet;

pub const REMOTE_LIST: &str =
    "https://cdn.jsdelivr.net/gh/ngosang/trackerslist@master/trackers_best.txt";

/// Long lived trackers, the fallback when the community list cannot be reached.
pub const BUILT_IN: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://explodie.org:6969/announce",
    "udp://tracker.dler.org:6969/announce",
    "udp://opentracker.io:6969/announce",
    "udp://tracker.tiny-vps.com:6969/announce",
    "udp://tracker.openbittorrent.com:6969/announce",
    "http://tracker.opentrackr.org:1337/announce",
];

/// The list comes from the network, so it is bounded.
const MAX_TRACKERS: usize = 64;

fn is_tracker_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["udp://", "http://", "https://"]
        .iter()
        .any(|s| lower.strip_prefix(s).is_some_and(|rest| !rest.is_empty()))
        && url.len() <= 256
        && url.bytes().all(|b| b.is_ascii_graphic())
}

/// One announce URL per line, comments and anything that is not a tracker dropped.
pub fn parse(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && is_tracker_url(l))
        .filter(|l| seen.insert(l.to_ascii_lowercase()))
        .take(MAX_TRACKERS)
        .map(String::from)
        .collect()
}

/// The trackers worth adding: ones the torrent does not already announce to.
pub fn missing<'a>(existing: &[&str], boost: &[&'a str]) -> Vec<&'a str> {
    let key = |u: &str| u.trim().trim_end_matches('/').to_ascii_lowercase();
    let mut have: HashSet<String> = existing.iter().map(|u| key(u)).collect();
    boost.iter().copied().filter(|u| have.insert(key(u))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_dedupes() {
        let text = "udp://a.example:1337/announce\n\n# comment\nhttp://b.example/announce\nnot a url\nudp://a.example:1337/announce";
        assert_eq!(parse(text).len(), 2);
        let add = missing(
            &["udp://a.example:1337/announce/"],
            &["udp://a.example:1337/announce", "udp://c.example:80/announce"],
        );
        assert_eq!(add, ["udp://c.example:80/announce"]);
    }
}
