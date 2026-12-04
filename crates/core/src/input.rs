//! Recognises anything a person might paste or drop: a magnet link, a bare info hash, a
//! link to a .torrent file, or a .torrent on disk. Pure, so the clipboard watcher and
//! the paste box agree on what counts.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    None,
    Magnet,
    InfoHash,
    Url,
    File,
}

fn find_magnet(text: &str) -> Option<&str> {
    // ASCII lowercasing keeps byte offsets, so the index is valid in the original.
    let start = text.to_ascii_lowercase().find("magnet:?")?;
    let rest = &text[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

fn is_info_hash(t: &str) -> bool {
    match t.len() {
        40 | 64 => t.bytes().all(|b| b.is_ascii_hexdigit()),
        32 => t.bytes().all(|b| b.is_ascii_alphabetic() || (b'2'..=b'7').contains(&b)),
        _ => false,
    }
}

fn has_prefix(t: &str, prefix: &str) -> bool {
    t.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

fn is_torrent_name(t: &str) -> bool {
    t.to_ascii_lowercase().ends_with(".torrent")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the text is, and the value to hand on (a magnet URI, a web address or a path).
pub fn classify(text: &str) -> (InputKind, String) {
    let none = (InputKind::None, String::new());
    let t = text.trim();
    if t.is_empty() {
        return none;
    }

    if let Some(m) = find_magnet(t)
        && m.to_ascii_lowercase().contains("xt=urn:bt")
    {
        return (InputKind::Magnet, m.to_string());
    }

    if is_info_hash(t) {
        // 64 hex is a v2 (SHA-256) hash, which magnets carry as a multihash with the 1220 prefix.
        let uri = if t.len() == 64 {
            format!("magnet:?xt=urn:btmh:1220{}", t.to_ascii_lowercase())
        } else {
            format!("magnet:?xt=urn:btih:{t}")
        };
        return (InputKind::InfoHash, uri);
    }

    if (has_prefix(t, "http://") || has_prefix(t, "https://")) && !t.contains(char::is_whitespace) {
        return (InputKind::Url, t.to_string());
    }

    if has_prefix(t, "file://") && is_torrent_name(t) {
        let mut path = percent_decode(&t[7..]);
        // file:///C:/x has one slash too many for Windows.
        if cfg!(windows) && path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') {
            path.remove(0);
        }
        return (InputKind::File, path);
    }

    let unquoted = t.trim_matches('"');
    if is_torrent_name(unquoted) && !unquoted.contains(['\0', '\n', '|', '<', '>']) {
        return (InputKind::File, unquoted.to_string());
    }

    none
}

/// The clipboard watcher only offers what is unambiguous: a magnet or a bare hash. A
/// copied web address is far more often an ordinary page than a .torrent.
pub fn is_worth_offering(text: &str) -> bool {
    matches!(classify(text).0, InputKind::Magnet | InputKind::InfoHash)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAGNET: &str = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x";
    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn recognises() {
        assert_eq!(classify(MAGNET).0, InputKind::Magnet);
        assert_eq!(classify(&format!("see {MAGNET} here")), (InputKind::Magnet, MAGNET.to_string()));
        let (kind, value) = classify(HASH);
        assert_eq!(kind, InputKind::InfoHash);
        assert!(value.starts_with("magnet:?xt=urn:btih:"));
        let (kind, value) = classify(&format!("{HASH}{}", &HASH[..24]));
        assert_eq!(kind, InputKind::InfoHash);
        assert!(value.starts_with("magnet:?xt=urn:btmh:1220"));
        assert_eq!(classify("https://example.org/a.torrent").0, InputKind::Url);
        assert_eq!(classify("C:\\x\\a.torrent").0, InputKind::File);
        assert_eq!(classify("hello world").0, InputKind::None);
        assert_eq!(classify("").0, InputKind::None);
        assert_ne!(classify("magnet:?dn=noHash").0, InputKind::Magnet);
        assert_eq!(classify("é magnet:? é").0, InputKind::None);
    }

    #[test]
    fn offers_only_the_unambiguous() {
        assert!(is_worth_offering(MAGNET));
        assert!(is_worth_offering(HASH));
        assert!(!is_worth_offering("https://example.org/page"));
    }
}
