//! libtorrent behind a Rust face.

mod ffi;
pub mod service;

pub use ffi::bridge::*;

#[cfg(test)]
mod tests {
    #[test]
    fn links_and_parses() {
        assert!(super::engine_version().starts_with("2.1"));
        let m = super::parse_magnet("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x").unwrap();
        assert_eq!((m.id.as_str(), m.name.as_str(), m.has_v1), ("0123456789abcdef0123456789abcdef01234567", "x", true));
        assert!(super::parse_torrent(b"not a torrent").is_err());
    }
}
