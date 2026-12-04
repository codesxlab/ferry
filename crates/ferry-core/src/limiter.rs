//! Token-bucket rate limiter shared by all connections of a download (or of all downloads).

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Limits throughput to `rate` bytes per second; a rate of 0 means unlimited. The rate can change while running.
#[derive(Debug)]
pub struct RateLimiter {
    inner: Mutex<Bucket>,
}

#[derive(Debug)]
struct Bucket {
    rate: u64,
    tokens: f64,
    last: Instant,
}

impl RateLimiter {
    pub fn new(rate: u64) -> Self {
        Self { inner: Mutex::new(Bucket { rate, tokens: 0.0, last: Instant::now() }) }
    }

    pub fn rate(&self) -> u64 {
        self.inner.lock().unwrap().rate
    }

    pub fn set_rate(&self, rate: u64) {
        let mut b = self.inner.lock().unwrap();
        b.rate = rate;
        b.tokens = 0.0;
        b.last = Instant::now();
    }

    /// Waits until `bytes` may pass. Callers go into debt and sleep it off, so the long-run rate holds even with
    /// many concurrent callers; the burst is capped at a quarter of a second of traffic.
    pub async fn acquire(&self, bytes: u64) {
        let wait = {
            let mut b = self.inner.lock().unwrap();
            if b.rate == 0 {
                return;
            }
            let now = Instant::now();
            let rate = b.rate as f64;
            let burst = rate / 4.0;
            b.tokens = (b.tokens + now.duration_since(b.last).as_secs_f64() * rate).min(burst);
            b.last = now;
            b.tokens -= bytes as f64;
            if b.tokens >= 0.0 { Duration::ZERO } else { Duration::from_secs_f64(-b.tokens / rate) }
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_never_waits() {
        let l = RateLimiter::new(0);
        let t = Instant::now();
        for _ in 0..1000 {
            l.acquire(1 << 20).await;
        }
        assert!(t.elapsed() < Duration::from_millis(50));
    }

    #[tokio::test]
    async fn holds_the_rate() {
        let l = RateLimiter::new(400_000);
        let t = Instant::now();
        for _ in 0..40 {
            l.acquire(10_000).await; // 400 kB at 400 kB/s
        }
        let s = t.elapsed().as_secs_f64();
        assert!((0.85..1.25).contains(&s), "took {s}s");
    }
}
