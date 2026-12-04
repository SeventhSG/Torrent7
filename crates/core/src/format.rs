//! Sizes and speeds in binary units, labelled as such. Speed tests read in megabits,
//! because that is what an internet plan is sold in.

use std::time::Duration;

const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];

pub fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    // Three significant figures at most: 1.23 GiB, 12.3 GiB, 123 GiB.
    let digits = if value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    format!("{value:.digits$} {}", UNITS[unit])
}

pub fn speed(bytes_per_second: u64) -> String {
    if bytes_per_second == 0 { "0 B/s".into() } else { format!("{}/s", size(bytes_per_second)) }
}

pub fn megabits(bits_per_second: u64) -> String {
    let mbps = bits_per_second as f64 / 1_000_000.0;
    let digits = if mbps >= 100.0 { 0 } else { 1 };
    format!("{mbps:.digits$} Mbps")
}

pub fn limit(kib: u32) -> String {
    if kib == 0 { "Unlimited".into() } else { speed(u64::from(kib) * 1024) }
}

/// Two most significant units only. Nobody plans around the seconds of a three hour wait.
pub fn eta(eta: Option<Duration>) -> String {
    let Some(t) = eta else { return String::new() };
    let s = t.as_secs();
    let (d, h, m, sec) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d >= 100 {
        "over 100 d".into()
    } else if d >= 1 {
        format!("{d} d {h} h")
    } else if h >= 1 {
        format!("{h} h {m} min")
    } else if m >= 1 {
        format!("{m} min {sec} s")
    } else {
        format!("{} s", sec.max(1))
    }
}

/// Time left at the current rate, or None when nothing is moving.
pub fn eta_for(remaining: u64, bytes_per_second: u64) -> Option<Duration> {
    if remaining == 0 {
        Some(Duration::ZERO)
    } else if bytes_per_second == 0 {
        None
    } else {
        Some(Duration::from_secs_f64(remaining as f64 / bytes_per_second as f64))
    }
}

pub fn percent(progress: f64) -> String {
    if progress >= 100.0 { "100%".into() } else { format!("{progress:.1}%") }
}

pub fn ratio(ratio: f64) -> String {
    if ratio.is_finite() { format!("{ratio:.2}") } else { "inf".into() }
}

pub fn clock_minute(minute_of_day: u32) -> String {
    format!("{:02}:{:02}", minute_of_day / 60, minute_of_day % 60)
}

pub fn parse_clock(text: &str) -> Option<u32> {
    let (h, m) = text.trim().split_once(':')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !digits(m) {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h <= 23 && m <= 59).then_some(h * 60 + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        for (bytes, want) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.00 KiB"),
            (1536, "1.50 KiB"),
            (10 << 20, "10.0 MiB"),
            (150 << 30, "150 GiB"),
        ] {
            assert_eq!(size(bytes), want);
        }
        assert_eq!(speed(0), "0 B/s");
        assert_eq!(limit(0), "Unlimited");
        assert_eq!(limit(512), "512 KiB/s");
    }

    #[test]
    fn etas() {
        let s = |n| Some(Duration::from_secs(n));
        assert_eq!(eta(None), "");
        assert_eq!(eta(s(30)), "30 s");
        assert_eq!(eta(s(90)), "1 min 30 s");
        assert_eq!(eta(s(2 * 3600 + 300)), "2 h 5 min");
        assert_eq!(eta(s(26 * 3600)), "1 d 2 h");
        assert_eq!(eta(s(200 * 86400)), "over 100 d");
        assert_eq!(eta_for(0, 0), s(0));
        assert_eq!(eta_for(100, 0), None);
        assert_eq!(eta_for(1000, 100), s(10));
    }

    #[test]
    fn clock() {
        assert_eq!(parse_clock("07:30"), Some(450));
        assert_eq!(parse_clock("24:00"), None);
        assert_eq!(parse_clock("7"), None);
        assert_eq!(parse_clock("+1:00"), None);
        assert_eq!(clock_minute(450), "07:30");
    }
}
