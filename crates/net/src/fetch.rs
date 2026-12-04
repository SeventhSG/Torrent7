//! Small, bounded downloads. Every reply is untrusted: sizes are capped and nothing is
//! used before it is checked.

use std::{fs, io::Read, time::Duration};

use t7_core::{log, paths::DataDir, trackers, write_atomic};
use ureq::Agent;

use crate::USER_AGENT;

/// Real .torrent files are far smaller than this, even for huge collections.
pub const MAX_TORRENT: u64 = 32 * 1024 * 1024;
const MAX_TEXT: u64 = 256 * 1024;

pub const RELEASES_PAGE: &str = "https://github.com/SeventhSG/Torrent7/releases/latest";
const LATEST_API: &str = "https://api.github.com/repos/SeventhSG/Torrent7/releases/latest";

pub fn agent(https_only: bool) -> Agent {
    Agent::config_builder()
        .https_only(https_only)
        .max_redirects(5)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

fn read_capped(agent: &Agent, url: &str, cap: u64) -> Result<Vec<u8>, String> {
    let mut response = agent.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(code) => format!("The site answered {code}."),
        other => other.to_string(),
    })?;
    let mut out = Vec::new();
    // One byte over the cap is enough to know it is too big.
    response
        .body_mut()
        .as_reader()
        .take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() as u64 > cap {
        return Err("That file is too large to be a .torrent.".into());
    }
    Ok(out)
}

/// A .torrent from the web. The user chose the address, so a home server is allowed;
/// anything but http and https is not.
pub fn torrent(url: &str) -> Result<Vec<u8>, String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Only web links are supported.".into());
    }
    read_capped(&agent(false), url, MAX_TORRENT)
}

/// The community tracker list, if the copy on disk is more than a day old. None keeps
/// whatever is there.
pub fn tracker_list(dir: &DataDir) -> Option<Vec<String>> {
    let file = dir.tracker_list();
    let fresh = fs::metadata(&file)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < Duration::from_secs(86_400)));
    if fresh {
        return None;
    }
    let bytes = match read_capped(&agent(true), trackers::REMOTE_LIST, MAX_TEXT) {
        Ok(bytes) => bytes,
        Err(e) => {
            log::warn(&format!("tracker list refresh failed: {e}"));
            return None;
        }
    };
    let list = trackers::parse(&String::from_utf8_lossy(&bytes));
    if list.len() < 5 {
        return None; // a truncated or captive portal reply
    }
    if let Err(e) = fs::create_dir_all(&dir.root).and_then(|()| write_atomic(&file, &list.join("\n"))) {
        log::warn(&format!("tracker list: {e}"));
    }
    Some(list)
}

pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().trim_start_matches(['v', 'V']).split('.');
    let mut next = || parts.next().map_or(Some(0), |p| p.parse().ok());
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// The newer release's version, if there is one. A failed check is silent.
pub fn newer_release(current: &str) -> Option<String> {
    let bytes = read_capped(&agent(true), LATEST_API, MAX_TEXT)
        .map_err(|e| log::warn(&format!("update check: {e}")))
        .ok()?;
    newer_in(&bytes, current)
}

fn newer_in(reply: &[u8], current: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_slice(reply).ok()?;
    let tag = json.get("tag_name")?.as_str()?;
    let latest = parse_version(tag)?;
    (latest > parse_version(current)?).then(|| format!("{}.{}.{}", latest.0, latest.1, latest.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        let reply = br#"{"tag_name":"v1.0.0"}"#;
        assert_eq!(newer_in(reply, "0.2.0"), Some("1.0.0".into()));
        assert_eq!(newer_in(reply, "1.0.0"), None);
        assert_eq!(newer_in(br#"{"tag_name":"nightly"}"#, "0.2.0"), None);
        assert_eq!(newer_in(b"<html>", "0.2.0"), None);
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn only_web_links() {
        for url in ["file:///etc/passwd", "ftp://x/a.torrent", "C:\\a.torrent"] {
            assert!(torrent(url).is_err(), "{url}");
        }
    }
}
