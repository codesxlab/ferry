//! Keeping connections healthy: connections far slower than the others are replaced, and the connection limit a
//! server showed (by refusing extra connections) is remembered for every download from it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a learned connection limit is trusted; servers change their mind, so it is tried again later.
const LIMIT_TTL: Duration = Duration::from_secs(30 * 60);
/// A connection slower than this is never called slow: on a slow line all of them are.
const MIN_MEDIAN: u64 = 64 * 1024;
/// "Far slower": less than a fifth of the middle speed of the others.
const SLOW_FACTOR: u64 = 5;

/// Connection limits learned per host, shared by all downloads of the engine.
#[derive(Default)]
pub(crate) struct HostLimits {
    limits: Mutex<HashMap<String, (usize, Instant)>>,
}

impl HostLimits {
    /// The connections `host` accepts, if it refused more not long ago.
    pub fn get(&self, host: &str) -> Option<usize> {
        let mut limits = self.limits.lock().unwrap();
        match limits.get(host) {
            Some(&(n, at)) if at.elapsed() < LIMIT_TTL => Some(n),
            Some(_) => {
                limits.remove(host);
                None
            }
            None => None,
        }
    }

    /// `host` refused connections beyond `n`.
    pub fn learn(&self, host: &str, n: usize) {
        let n = n.max(1);
        let mut limits = self.limits.lock().unwrap();
        let entry = limits.entry(host.to_string()).or_insert((n, Instant::now()));
        if entry.1.elapsed() >= LIMIT_TTL || n < entry.0 {
            *entry = (n, Instant::now());
        }
    }

    /// The user asked for another count: give the server a new chance.
    pub fn forget(&self, host: &str) {
        self.limits.lock().unwrap().remove(host);
    }
}

/// Watches the speed of each running connection over fixed windows and names one that is far slower than the
/// others, or, when it runs alone (the end of a download), far slower than the connections were before.
pub(crate) struct SlowWatch {
    window: Duration,
    started: Instant,
    /// Bytes of each connection that was fetching when the window started.
    bytes: HashMap<u64, u64>,
    /// The middle speed of the last window that measured at least three connections.
    typical: Option<u64>,
    replaced: HashMap<u64, Instant>,
}

impl SlowWatch {
    pub fn new(window: Duration) -> Self {
        Self { window, started: Instant::now(), bytes: HashMap::new(), typical: None, replaced: HashMap::new() }
    }

    /// `running` is (connection, bytes it has fetched) for each connection fetching now. At the end of each window:
    /// the connection to replace, if any. A connection is replaced at most once every six windows.
    pub fn check(&mut self, running: &[(u64, u64)]) -> Option<u64> {
        let elapsed = self.started.elapsed();
        if elapsed < self.window {
            return None;
        }
        // Only connections fetching for the whole window count: one that just opened has not had its chance.
        let speeds: Vec<(u64, u64)> = running
            .iter()
            .filter_map(|&(id, bytes)| {
                let before = *self.bytes.get(&id)?;
                Some((id, (bytes.saturating_sub(before) as f64 / elapsed.as_secs_f64()) as u64))
            })
            .collect();
        self.started = Instant::now();
        self.bytes = running.iter().copied().collect();
        if speeds.len() >= 3 {
            let mut all: Vec<u64> = speeds.iter().map(|(_, s)| *s).collect();
            all.sort_unstable();
            self.typical = Some(all[all.len() / 2]);
        }
        let pause = self.window * 6;
        let slow = pick_slow(&speeds)
            .or_else(|| behind_typical(&speeds, self.typical?))
            .filter(|id| self.replaced.get(id).is_none_or(|at| at.elapsed() >= pause))?;
        self.replaced.insert(slow, Instant::now());
        Some(slow)
    }
}

/// Of (connection, bytes per second), the one far slower than the middle speed of the others (at least three
/// running).
pub(crate) fn pick_slow(speeds: &[(u64, u64)]) -> Option<u64> {
    if speeds.len() < 3 {
        return None;
    }
    let &(slowest, slow_speed) = speeds.iter().min_by_key(|(_, s)| *s)?;
    let mut others: Vec<u64> = speeds.iter().filter(|(i, _)| *i != slowest).map(|(_, s)| *s).collect();
    others.sort_unstable();
    let median = others[others.len() / 2];
    (median >= MIN_MEDIAN && slow_speed.saturating_mul(SLOW_FACTOR) < median).then_some(slowest)
}

/// With fewer than three connections left: the slowest, if it is far behind what connections typically did.
fn behind_typical(speeds: &[(u64, u64)], typical: u64) -> Option<u64> {
    if speeds.is_empty() || speeds.len() >= 3 {
        return None;
    }
    let &(slowest, speed) = speeds.iter().min_by_key(|(_, s)| *s)?;
    (typical >= MIN_MEDIAN && speed.saturating_mul(SLOW_FACTOR) < typical).then_some(slowest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_only_a_connection_far_behind_the_others() {
        let k = 1024;
        assert_eq!(pick_slow(&[(0, 900 * k), (1, 40 * k), (2, 1000 * k), (3, 800 * k)]), Some(1));
        // Within a fifth of the others: normal spread.
        assert_eq!(pick_slow(&[(0, 900 * k), (1, 300 * k), (2, 1000 * k)]), None);
        // A slow line makes every connection slow.
        assert_eq!(pick_slow(&[(0, 50 * k), (1, k), (2, 40 * k)]), None);
        // Two connections are too few to call one of them odd.
        assert_eq!(pick_slow(&[(0, 900 * k), (1, k)]), None);
        // Alone at the end, but far behind what the connections did before.
        assert_eq!(behind_typical(&[(7, 10 * k)], 900 * k), Some(7));
        assert_eq!(behind_typical(&[(7, 500 * k)], 900 * k), None);
    }

    #[test]
    fn a_connection_is_replaced_again_only_after_a_pause() {
        let mut watch = SlowWatch::new(Duration::from_millis(20));
        let mut bytes = [0u64; 4];
        let mut replaced_at = Vec::new();
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(400) {
            std::thread::sleep(Duration::from_millis(25));
            for b in &mut bytes[..3] {
                *b += 100_000;
            }
            bytes[3] += 100;
            let running: Vec<(u64, u64)> = bytes.iter().enumerate().map(|(i, b)| (i as u64, *b)).collect();
            if let Some(id) = watch.check(&running) {
                assert_eq!(id, 3);
                replaced_at.push(Instant::now());
            }
        }
        assert!(!replaced_at.is_empty());
        // Six windows (120 ms) at least between two replacements of the same connection.
        for pair in replaced_at.windows(2) {
            assert!(pair[1] - pair[0] >= Duration::from_millis(120), "{:?}", pair[1] - pair[0]);
        }
    }

    #[test]
    fn learned_limits_keep_the_lowest_and_can_be_forgotten() {
        let limits = HostLimits::default();
        assert_eq!(limits.get("a.example"), None);
        limits.learn("a.example", 4);
        limits.learn("a.example", 6);
        assert_eq!(limits.get("a.example"), Some(4));
        limits.learn("a.example", 2);
        assert_eq!(limits.get("a.example"), Some(2));
        assert_eq!(limits.get("b.example"), None);
        limits.forget("a.example");
        assert_eq!(limits.get("a.example"), None);
    }
}
