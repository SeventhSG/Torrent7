//! Measures the line against Cloudflare's public speed test endpoints: latency first,
//! then several streams each way for a fixed time. A single TCP stream rarely fills a
//! fast line on its own.

use std::{
    io::{self, Read},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use t7_core::speed::SpeedTestResult;
use ureq::{Agent, SendBody};

use crate::fetch::agent;

pub const CLOUDFLARE: &str = "https://speed.cloudflare.com";
const STREAMS: usize = 6;
const UPLOAD_CHUNK: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Latency,
    Download,
    Upload,
}

#[derive(Clone, Copy, Debug)]
pub struct Progress {
    pub phase: Phase,
    /// 0 to 1 within the phase.
    pub fraction: f64,
    pub bps: u64,
    pub latency_ms: f64,
}

pub struct Options {
    pub base: String,
    pub phase: Duration,
    /// Left out of the figure: TCP slow start is not the line.
    pub warmup: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self { base: CLOUDFLARE.into(), phase: Duration::from_secs(8), warmup: Duration::from_secs(1) }
    }
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    match sorted.len() {
        0 => 0.0,
        n if n % 2 == 1 => sorted[n / 2],
        n => (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0,
    }
}

/// Counts bytes as they leave, so the upload figure moves while a request is in flight.
struct Counted {
    left: usize,
    total: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    state: u64,
}

impl Read for Counted {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::Error::other("stopped"));
        }
        let n = buffer.len().min(self.left);
        // Incompressible, so nothing on the path can shrink it.
        for byte in &mut buffer[..n] {
            self.state ^= self.state << 13;
            self.state ^= self.state >> 7;
            self.state ^= self.state << 17;
            *byte = (self.state >> 24) as u8;
        }
        self.left -= n;
        self.total.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

fn download_loop(agent: &Agent, base: &str, total: &AtomicU64, stop: &AtomicBool) {
    let mut buffer = vec![0u8; 64 * 1024];
    while !stop.load(Ordering::Relaxed) {
        let Ok(mut response) = agent.get(format!("{base}/__down?bytes=50000000")).call() else { return };
        let mut reader = response.body_mut().as_reader();
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    total.fetch_add(n as u64, Ordering::Relaxed);
                }
                Err(_) => return,
            }
            if stop.load(Ordering::Relaxed) {
                return;
            }
        }
    }
}

fn upload_loop(agent: &Agent, base: &str, total: &Arc<AtomicU64>, stop: &Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        let mut body = Counted {
            left: UPLOAD_CHUNK,
            total: total.clone(),
            stop: stop.clone(),
            state: 0x9e37_79b9_7f4a_7c15,
        };
        let sent = agent
            .post(format!("{base}/__up"))
            .header("content-length", UPLOAD_CHUNK.to_string())
            .send(SendBody::from_reader(&mut body));
        if sent.is_err() {
            return;
        }
    }
}

fn measure(
    options: &Options,
    phase: Phase,
    latency_ms: f64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<u64, String> {
    let total = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    // Its own agent, with room for the length of the phase and no longer.
    let agent: Agent = Agent::config_builder()
        .user_agent(crate::USER_AGENT)
        .max_idle_connections_per_host(STREAMS)
        .timeout_global(Some(options.phase + Duration::from_secs(10)))
        .build()
        .into();
    let workers: Vec<_> = (0..STREAMS)
        .map(|_| {
            let (agent, base) = (agent.clone(), options.base.clone());
            let (total, stop) = (total.clone(), stop.clone());
            thread::spawn(move || match phase {
                Phase::Upload => upload_loop(&agent, &base, &total, &stop),
                _ => download_loop(&agent, &base, &total, &stop),
            })
        })
        .collect();

    let clock = Instant::now();
    let (mut at_warmup, mut warmed) = (0u64, false);
    let (mut last_bytes, mut last_time) = (0u64, Duration::ZERO);
    let mut smoothed = 0.0f64;
    let step = (options.phase / 40).min(Duration::from_millis(200));
    while clock.elapsed() < options.phase && !cancel.load(Ordering::Relaxed) {
        thread::sleep(step);
        let now = clock.elapsed();
        let bytes = total.load(Ordering::Relaxed);
        if !warmed && now >= options.warmup {
            (at_warmup, warmed) = (bytes, true);
        }
        let instant = (bytes - last_bytes) as f64 * 8.0 / (now - last_time).as_secs_f64().max(0.001);
        smoothed = if smoothed == 0.0 { instant } else { smoothed * 0.7 + instant * 0.3 };
        (last_bytes, last_time) = (bytes, now);
        progress(Progress {
            phase,
            fraction: (now.as_secs_f64() / options.phase.as_secs_f64()).min(1.0),
            bps: smoothed as u64,
            latency_ms,
        });
    }
    let measured = clock.elapsed().saturating_sub(options.warmup).as_secs_f64().max(0.05);
    let bits = (total.load(Ordering::Relaxed) - at_warmup) * 8;
    stop.store(true, Ordering::Relaxed);
    // A stream stuck on a stalled read ends with its timeout; do not make the user wait.
    drop(workers);
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled.".into());
    }
    if bits == 0 {
        return Err("The speed test server could not be reached.".into());
    }
    Ok((bits as f64 / measured) as u64)
}

pub fn run(
    options: &Options,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<SpeedTestResult, String> {
    let ping = agent(false);
    let mut samples = Vec::new();
    const COUNT: usize = 10;
    for i in 0..COUNT {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled.".into());
        }
        let clock = Instant::now();
        ping.get(format!("{}/__down?bytes=0", options.base))
            .call()
            .map_err(|e| format!("The speed test server could not be reached: {e}"))?
            .body_mut()
            .read_to_vec()
            .map_err(|e| e.to_string())?;
        // The first request pays for DNS and the TLS handshake, which is not latency.
        if i > 0 {
            samples.push(clock.elapsed().as_secs_f64() * 1000.0);
        }
        progress(Progress {
            phase: Phase::Latency,
            fraction: (i + 1) as f64 / COUNT as f64,
            bps: 0,
            latency_ms: median(&samples),
        });
    }
    let latency_ms = median(&samples);
    let jitter_ms = samples.windows(2).map(|w| (w[0] - w[1]).abs()).sum::<f64>()
        / (samples.len().saturating_sub(1).max(1)) as f64;
    let down_bps = measure(options, Phase::Download, latency_ms, cancel, progress)?;
    let up_bps = measure(options, Phase::Upload, latency_ms, cancel, progress)?;
    Ok(SpeedTestResult { latency_ms, jitter_ms, down_bps, up_bps })
}
