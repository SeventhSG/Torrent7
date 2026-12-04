//! What a speed test result suggests, and the ring of samples behind the graphs.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug)]
pub struct SpeedTestResult {
    pub latency_ms: f64,
    pub jitter_ms: f64,
    pub down_bps: u64,
    pub up_bps: u64,
}

impl SpeedTestResult {
    /// The upload cap that keeps downloads fast. A saturated uplink queues the small
    /// acknowledgements every download depends on, so cap at about 80% of it.
    pub fn suggested_upload_limit_kib(&self) -> u32 {
        if self.up_bps == 0 {
            0
        } else {
            (self.up_bps as f64 * 0.8 / 8.0 / 1024.0).max(16.0) as u32
        }
    }

    /// Connections scaled to the line, because a slow line cannot feed hundreds of peers.
    pub fn suggested_max_connections(&self) -> u32 {
        match self.down_bps / 1_000_000 {
            0..10 => 150,
            10..50 => 250,
            50..200 => 400,
            200..600 => 600,
            _ => 900,
        }
    }

    pub fn suggested_half_open(&self) -> u32 {
        (self.suggested_max_connections() / 8).clamp(24, 120)
    }
}

/// A fixed ring of (down, up) samples, oldest first.
#[derive(Clone, Debug)]
pub struct SpeedHistory {
    capacity: usize,
    samples: VecDeque<(u64, u64)>,
}

impl SpeedHistory {
    pub fn new(capacity: usize) -> Self {
        Self { capacity, samples: VecDeque::with_capacity(capacity) }
    }

    pub fn add(&mut self, down: u64, up: u64) {
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back((down, up));
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
    pub fn samples(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.samples.iter().copied()
    }
    pub fn peak(&self) -> u64 {
        self.samples().map(|(d, u)| d.max(u)).max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(down_bps: u64, up_bps: u64) -> SpeedTestResult {
        SpeedTestResult { latency_ms: 20.0, jitter_ms: 2.0, down_bps, up_bps }
    }

    #[test]
    fn suggestions() {
        let fast = result(100_000_000, 20_000_000);
        assert_eq!(fast.suggested_upload_limit_kib(), (20_000_000.0 * 0.8 / 8.0 / 1024.0) as u32);
        assert_eq!(fast.suggested_max_connections(), 400);
        assert_eq!(result(5_000_000, 1_000_000).suggested_max_connections(), 150);
        assert_eq!(result(100_000_000, 0).suggested_upload_limit_kib(), 0);
    }

    #[test]
    fn history() {
        let mut h = SpeedHistory::new(3);
        for i in 1..=4 {
            h.add(i, 0);
        }
        assert_eq!(h.samples().map(|s| s.0).collect::<Vec<_>>(), [2, 3, 4]);
        assert_eq!(h.peak(), 4);
    }
}
