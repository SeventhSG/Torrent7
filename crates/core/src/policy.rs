//! The two pure decisions: which limits apply right now, and which downloads run.

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use crate::settings::Settings;

/// True when the clock sits inside the slow window. A window that ends earlier than it
/// starts wraps past midnight, so 22:00 to 07:00 covers the night.
pub fn in_window(from: i64, to: i64, now: i64) -> bool {
    if from == to {
        false
    } else if from < to {
        now >= from && now < to
    } else {
        now >= from || now < to
    }
}

pub fn slow_now(s: &Settings, minute_of_day: i64) -> bool {
    s.slow_mode
        || (s.schedule_enabled && in_window(s.schedule_from_minute, s.schedule_to_minute, minute_of_day))
}

/// The engine wide limits (down, up) in bytes per second, 0 meaning unlimited.
pub fn effective_limits(s: &Settings, minute_of_day: i64) -> (i64, i64) {
    if slow_now(s, minute_of_day) {
        (s.slow_download_limit_kib * 1024, s.slow_upload_limit_kib * 1024)
    } else {
        (s.download_limit_kib * 1024, s.upload_limit_kib * 1024)
    }
}

/// One torrent as the queue sees it.
#[derive(Clone, Debug)]
pub struct QueueEntry {
    pub id: String,
    pub wants_to_run: bool,
    pub complete: bool,
    pub running: bool,
    pub added: DateTime<Utc>,
    pub forced: bool,
}

#[derive(Debug, Default)]
pub struct QueueDecision {
    pub start: Vec<String>,
    pub hold: Vec<String>,
}

/// Keeps at most `max_active` downloads moving at once. Too many parallel downloads split
/// the line so thinly that none of them finishes. Seeding and forced torrents do not count.
pub fn decide_queue(entries: &[QueueEntry], max_active: usize) -> QueueDecision {
    let mut out = QueueDecision::default();
    for e in entries {
        if e.wants_to_run && (e.complete || e.forced) && !e.running {
            out.start.push(e.id.clone());
        }
    }

    let mut downloads: Vec<_> =
        entries.iter().filter(|e| e.wants_to_run && !e.complete && !e.forced).collect();
    downloads.sort_by_key(|e| e.added);

    // Running ones keep their slot first, so the queue never flips a torrent that is
    // already moving in favour of one that is only waiting.
    let slots = max_active.max(1);
    let mut keep: HashSet<&str> =
        downloads.iter().filter(|e| e.running).take(slots).map(|e| e.id.as_str()).collect();
    for e in downloads.iter().filter(|e| !e.running) {
        if keep.len() >= slots {
            break;
        }
        keep.insert(&e.id);
        out.start.push(e.id.clone());
    }
    for e in downloads.iter().filter(|e| e.running && !keep.contains(e.id.as_str())) {
        out.hold.push(e.id.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows() {
        assert!(in_window(540, 1380, 600));
        assert!(!in_window(540, 1380, 1380));
        assert!(in_window(1320, 420, 60));
        assert!(!in_window(1320, 420, 600));
        assert!(!in_window(600, 600, 600));
    }

    #[test]
    fn limits() {
        let mut s = Settings {
            download_limit_kib: 100,
            upload_limit_kib: 50,
            slow_download_limit_kib: 10,
            slow_upload_limit_kib: 5,
            ..Settings::default()
        };
        assert_eq!(effective_limits(&s, 720), (102400, 51200));
        s.slow_mode = true;
        assert_eq!(effective_limits(&s, 720), (10240, 5120));
        s.slow_mode = false;
        (s.schedule_enabled, s.schedule_from_minute, s.schedule_to_minute) = (true, 540, 1020);
        assert_eq!(effective_limits(&s, 720), (10240, 5120));
        assert_eq!(effective_limits(&s, 1080), (102400, 51200));
    }

    fn q(id: &str, minute: i64) -> QueueEntry {
        QueueEntry {
            id: id.into(),
            wants_to_run: true,
            complete: false,
            running: false,
            added: DateTime::from_timestamp(minute * 60, 0).unwrap(),
            forced: false,
        }
    }
    fn running(id: &str, minute: i64) -> QueueEntry {
        QueueEntry { running: true, ..q(id, minute) }
    }

    #[test]
    fn queue() {
        let d = decide_queue(&[q("c", 3), q("a", 1), q("b", 2)], 2);
        assert_eq!(d.start, ["a", "b"]);
        assert!(d.hold.is_empty());

        let d = decide_queue(&[running("a", 1), running("b", 2), q("c", 3)], 2);
        assert!(d.start.is_empty() && d.hold.is_empty());

        let d = decide_queue(&[running("a", 1), running("b", 2), running("c", 3)], 2);
        assert!(d.start.is_empty());
        assert_eq!(d.hold, ["c"]);

        let seeding = QueueEntry { complete: true, ..q("s", 1) };
        assert!(
            decide_queue(&[seeding, running("a", 2), running("b", 3)], 1).start.contains(&"s".into())
        );

        let forced = QueueEntry { forced: true, ..q("f", 1) };
        assert!(decide_queue(&[forced, running("a", 2), running("b", 3)], 2).start.contains(&"f".into()));

        let idle = [
            QueueEntry { wants_to_run: false, ..q("w", 1) },
            QueueEntry { wants_to_run: false, complete: true, ..q("c", 2) },
            QueueEntry { wants_to_run: false, forced: true, ..q("f", 3) },
        ];
        let d = decide_queue(&idle, 5);
        assert!(d.start.is_empty() && d.hold.is_empty());
    }
}
