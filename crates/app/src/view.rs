//! Turns engine state into the text and shapes the interface shows. Pure functions.

use t7_core::{format, session::ScanVerdict, speed::SpeedHistory};
use t7_engine::service::{Entry, EntryStatus};

use crate::Row;

pub const FILTERS: [&str; 6] = ["All transfers", "Downloading", "Seeding", "Completed", "Paused", "Errors"];

pub fn threat(entry: &Entry) -> bool {
    entry.record.scan_verdict == Some(ScanVerdict::Threat)
}

pub fn matches(entry: &Entry, filter: usize) -> bool {
    use EntryStatus as S;
    let kind = entry.kind();
    match filter {
        1 => matches!(kind, S::Downloading | S::Metadata | S::Queued | S::Checking | S::Moving),
        2 => kind == S::Seeding,
        3 => matches!(kind, S::Done | S::Seeding),
        4 => kind == S::Paused,
        5 => kind == S::Error || threat(entry),
        _ => true,
    }
}

pub fn status_text(entry: &Entry) -> &'static str {
    if entry.scanning {
        return "Scanning for viruses";
    }
    if threat(entry) {
        return "Threat found";
    }
    match entry.kind() {
        EntryStatus::Queued => "Queued",
        EntryStatus::Metadata => "Getting file list",
        EntryStatus::Downloading if entry.record.forced => "Downloading (forced)",
        EntryStatus::Downloading if entry.record.sequential => "Downloading in order",
        EntryStatus::Downloading => "Downloading",
        EntryStatus::Seeding => "Seeding",
        EntryStatus::Done => "Completed",
        EntryStatus::Paused => "Paused",
        EntryStatus::Checking => "Checking",
        EntryStatus::Moving => "Moving",
        EntryStatus::Error => "Error",
    }
}

/// 0 coming in, 1 seeding, 2 resting, 3 working, 4 failed.
fn tone(entry: &Entry) -> i32 {
    if threat(entry) {
        return 4;
    }
    match entry.kind() {
        EntryStatus::Downloading | EntryStatus::Metadata => 0,
        EntryStatus::Seeding => 1,
        EntryStatus::Done | EntryStatus::Paused | EntryStatus::Queued => 2,
        EntryStatus::Checking | EntryStatus::Moving => 3,
        EntryStatus::Error => 4,
    }
}

pub fn added_text(entry: &Entry) -> String {
    entry.record.added_utc.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()
}

pub fn row(entry: &Entry, selected: bool) -> Row {
    let running = entry.is_running();
    let down = if running { entry.down_rate() } else { 0 };
    let up = if running { entry.up_rate() } else { 0 };
    let downloading = entry.kind() == EntryStatus::Downloading;
    // A blank is quieter than a column of "0 B/s".
    let speed = |v: u64| if v > 0 { format::speed(v) } else { String::new() };
    let eta = match entry.eta() {
        _ if !downloading => String::new(),
        Some(t) => format::eta(Some(t)),
        None => "unknown".into(),
    };
    Row {
        id: entry.id().into(),
        name: entry.name().into(),
        size: if entry.has_metadata() { format::size(entry.wanted()).into() } else { "".into() },
        progress: (entry.progress() / 100.0) as f32,
        percent: if entry.has_metadata() { format::percent(entry.progress()).into() } else { "".into() },
        status: status_text(entry).into(),
        down: speed(down).into(),
        up: speed(up).into(),
        eta: eta.into(),
        peers: if running {
            format!("{} / {}", entry.status.seeds, (entry.status.peers - entry.status.seeds).max(0)).into()
        } else {
            "".into()
        },
        ratio: format::ratio(entry.ratio()).into(),
        added: added_text(entry).into(),
        tone: tone(entry),
        selected,
        error: entry.error.clone().or_else(|| entry.record.scan_message.clone()).unwrap_or_default().into(),
    }
}

/// Order for a column; the table sorts on the real values, never on the text.
pub fn compare(a: &Entry, b: &Entry, column: i32) -> std::cmp::Ordering {
    let eta = |e: &Entry| e.eta().filter(|_| e.kind() == EntryStatus::Downloading).map_or(u64::MAX, |d| d.as_secs());
    match column {
        0 => a.name().to_lowercase().cmp(&b.name().to_lowercase()),
        1 => a.wanted().cmp(&b.wanted()),
        2 => a.progress().total_cmp(&b.progress()),
        3 => status_text(a).cmp(status_text(b)),
        4 => a.down_rate().cmp(&b.down_rate()),
        5 => a.up_rate().cmp(&b.up_rate()),
        6 => eta(a).cmp(&eta(b)),
        7 => a.status.peers.cmp(&b.status.peers),
        8 => a.ratio().total_cmp(&b.ratio()),
        _ => a.record.added_utc.cmp(&b.record.added_utc),
    }
}

/// Path commands for one line of a speed graph on a 100 by 100 grid, newest on the right.
/// `peak` is shared by both lines so they stay comparable.
pub fn graph(values: impl ExactSizeIterator<Item = u64>, capacity: usize, peak: u64) -> String {
    let count = values.len();
    if count < 2 || capacity < 2 {
        return String::new();
    }
    let peak = peak.max(1) as f64;
    let step = 100.0 / (capacity - 1) as f64;
    let start = 100.0 - step * (count - 1) as f64;
    let mut path = String::with_capacity(count * 12);
    for (i, value) in values.enumerate() {
        let x = start + step * i as f64;
        let y = 98.0 - 94.0 * (value as f64 / peak).min(1.0);
        path.push_str(&format!("{} {x:.1} {y:.1} ", if i == 0 { "M" } else { "L" }));
    }
    // An invisible corner to corner pair keeps the path's own box equal to the grid.
    path.push_str("M 0 0 M 100 100");
    path
}

pub fn graphs(history: &SpeedHistory) -> (String, String) {
    // A quiet line should look quiet rather than fill the graph with its noise.
    let peak = history.peak().max(64 * 1024);
    let samples: Vec<(u64, u64)> = history.samples().collect();
    (
        graph(samples.iter().map(|s| s.0), history.capacity(), peak),
        graph(samples.iter().map(|s| s.1), history.capacity(), peak),
    )
}

/// Shares of each of at most `buckets` stretches that are on disk.
pub fn piece_buckets(pieces: &[u8], buckets: usize) -> Vec<f32> {
    if pieces.is_empty() {
        return Vec::new();
    }
    let n = pieces.len().min(buckets);
    (0..n)
        .map(|i| {
            let part = &pieces[i * pieces.len() / n..(i + 1) * pieces.len() / n];
            part.iter().filter(|p| **p != 0).count() as f32 / part.len() as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_shape() {
        assert_eq!(graph([1u64].into_iter(), 10, 1), "");
        let path = graph([0u64, 100].into_iter(), 2, 100);
        assert!(path.starts_with("M 0.0 98.0 L 100.0 4.0 "), "{path}");
    }

    #[test]
    fn buckets() {
        assert_eq!(piece_buckets(&[1, 1, 0, 0], 2), [1.0, 0.0]);
        assert_eq!(piece_buckets(&[1, 0, 1], 200), [1.0, 0.0, 1.0]);
        assert!(piece_buckets(&[], 200).is_empty());
    }
}
