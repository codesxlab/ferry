//! A tiny HTTP/1.1 file server for the engine tests: byte ranges on or off, per-connection throttling, dropped
//! connections, a changeable ETag, an endless stream, and counters for what the client did.

#![allow(dead_code)]

pub mod ftp;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Default)]
pub struct Options {
    pub ranges: bool,
    /// Bytes per second per connection; None = as fast as possible.
    pub throttle: Option<u64>,
    /// The first connection (by arrival) is not throttled; useful to force a fast finisher that steals work.
    pub first_unthrottled: bool,
    /// This many body responses are cut off after `drop_after` bytes.
    pub drop_count: usize,
    pub drop_after: u64,
    pub content_disposition: Option<String>,
    pub send_length: bool,
    /// Answer 429 when this many bodies are already being sent (a per-client connection limit).
    pub max_connections: Option<usize>,
    /// This many body responses send `stall_after` bytes, then hang without closing the connection.
    pub stall_count: usize,
    pub stall_after: u64,
    /// The first body response is sent at this many bytes per second (a connection stuck on a slow path).
    pub slow_first: Option<u64>,
    /// "/endless/" answers 503 after this many streams (the station went off the air).
    pub endless_streams: Option<usize>,
}

pub struct Server {
    pub addr: SocketAddr,
    pub state: Arc<State>,
}

pub struct State {
    pub data: Mutex<Arc<Vec<u8>>>,
    pub etag: Mutex<String>,
    pub opts: Options,
    pub requests: AtomicUsize,
    pub body_requests: AtomicUsize,
    pub bytes_served: AtomicU64,
    pub active: AtomicUsize,
    pub max_active: AtomicUsize,
    /// Requests in absolute form (`GET http://host/path`), as a client sends them to an HTTP proxy.
    pub proxied: AtomicUsize,
    /// While set, paths under `/signed/` answer 403, like a signed link past its expiry.
    pub expired: AtomicBool,
    /// The head of every request, as received.
    pub heads: Mutex<Vec<String>>,
    /// Requests answered 429 because of `max_connections`.
    pub refused: AtomicUsize,
    /// HTML pages by path (folder listings).
    pub pages: Mutex<std::collections::HashMap<String, String>>,
    /// Paths that answer with a redirect to another link.
    pub redirects: Mutex<std::collections::HashMap<String, String>>,
    stalls_left: AtomicUsize,
    slow_left: AtomicUsize,
    drops_left: AtomicUsize,
    connections: AtomicUsize,
    endless_streams: AtomicUsize,
}

impl Server {
    pub async fn start(data: Vec<u8>, opts: Options) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(State {
            data: Mutex::new(Arc::new(data)),
            etag: Mutex::new("\"v1\"".into()),
            drops_left: AtomicUsize::new(opts.drop_count),
            stalls_left: AtomicUsize::new(opts.stall_count),
            slow_left: AtomicUsize::new(usize::from(opts.slow_first.is_some())),
            opts,
            requests: AtomicUsize::new(0),
            body_requests: AtomicUsize::new(0),
            bytes_served: AtomicU64::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            proxied: AtomicUsize::new(0),
            expired: AtomicBool::new(false),
            heads: Mutex::new(Vec::new()),
            refused: AtomicUsize::new(0),
            pages: Mutex::new(std::collections::HashMap::new()),
            redirects: Mutex::new(std::collections::HashMap::new()),
            connections: AtomicUsize::new(0),
            endless_streams: AtomicUsize::new(0),
        });
        let s = state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                let s = s.clone();
                tokio::spawn(async move {
                    let _ = handle(stream, s).await;
                });
            }
        });
        Self { addr, state }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    /// Serves `html` at `path` as a web page.
    pub fn page(&self, path: &str, html: &str) {
        self.state.pages.lock().unwrap().insert(path.to_string(), html.to_string());
    }

    /// Answers requests for `path` with a redirect to `target`.
    pub fn redirect(&self, path: &str, target: &str) {
        self.state.redirects.lock().unwrap().insert(path.to_string(), target.to_string());
    }

    /// Replaces the file and its ETag (the remote file "changed").
    pub fn replace(&self, data: Vec<u8>, etag: &str) {
        *self.state.data.lock().unwrap() = Arc::new(data);
        *self.state.etag.lock().unwrap() = etag.into();
    }
}

async fn handle(mut stream: TcpStream, state: Arc<State>) -> std::io::Result<()> {
    let connection = state.connections.fetch_add(1, Ordering::SeqCst);
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    state.requests.fetch_add(1, Ordering::SeqCst);
    let head = String::from_utf8_lossy(&buf).to_string();
    state.heads.lock().unwrap().push(head.clone());
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let mut path = parts.next().unwrap_or_default().to_string();
    // Acting as an HTTP proxy for plain http: serve the request as if it came directly.
    if let Some(rest) = path.strip_prefix("http://") {
        state.proxied.fetch_add(1, Ordering::SeqCst);
        path = rest.find('/').map(|i| rest[i..].to_string()).unwrap_or_else(|| "/".into());
    }
    let range = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("range"))
        .map(|(_, v)| v.trim().to_string());

    let redirect = state.redirects.lock().unwrap().get(&path).cloned();
    if let Some(target) = redirect {
        let msg = format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        stream.write_all(msg.as_bytes()).await?;
        return Ok(());
    }
    let page = state.pages.lock().unwrap().get(&path).cloned();
    if let Some(html) = page {
        let msg = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        stream.write_all(msg.as_bytes()).await?;
        return Ok(());
    }

    if path.starts_with("/missing") {
        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
        return Ok(());
    }

    // "/go?to=<link>" answers with a redirect to that link.
    if let Some(target) = path.strip_prefix("/go?to=") {
        let msg = format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        stream.write_all(msg.as_bytes()).await?;
        return Ok(());
    }

    // "/endless/" never ends, like internet radio: the file's bytes over and over, with no length and no ranges.
    // Each new stream starts at the file's first byte. `stall_count` streams hang after `stall_after` bytes.
    if path.starts_with("/endless/") {
        let probe = range.as_deref() == Some("bytes=0-0") || method == "HEAD";
        if !probe {
            let streams = state.endless_streams.fetch_add(1, Ordering::SeqCst);
            if state.opts.endless_streams.is_some_and(|max| streams >= max) {
                stream
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await?;
                return Ok(());
            }
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nConnection: close\r\n\r\n").await?;
        if method == "HEAD" {
            return Ok(());
        }
        let data = state.data.lock().unwrap().clone();
        let rate = state.opts.throttle.unwrap_or(1024 * 1024);
        let stall =
            !probe && state.stalls_left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
        if stall {
            let keep = (state.opts.stall_after as usize).min(data.len());
            stream.write_all(&data[..keep]).await?;
            state.bytes_served.fetch_add(keep as u64, Ordering::SeqCst);
            let mut sink = [0u8; 64];
            let _ = tokio::time::timeout(Duration::from_secs(60), stream.read(&mut sink)).await;
            return Ok(());
        }
        for chunk in data.chunks(16 * 1024).cycle() {
            stream.write_all(chunk).await?;
            state.bytes_served.fetch_add(chunk.len() as u64, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs_f64(chunk.len() as f64 / rate as f64)).await;
        }
        return Ok(());
    }

    if path.starts_with("/signed/") && state.expired.load(Ordering::SeqCst) {
        stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
        return Ok(());
    }

    // A connection that just sent its last byte may not have been counted out yet: look again after a moment.
    let over = |state: &State, max| state.active.load(Ordering::SeqCst) >= max;
    if let Some(max) = state.opts.max_connections
        && range.as_deref() != Some("bytes=0-0")
        && over(&state, max)
        && {
            tokio::time::sleep(Duration::from_millis(50)).await;
            over(&state, max)
        }
    {
        state.refused.fetch_add(1, Ordering::SeqCst);
        stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
        return Ok(());
    }

    let data = state.data.lock().unwrap().clone();
    let etag = state.etag.lock().unwrap().clone();
    let len = data.len() as u64;
    let (status, start, end) = match range.as_deref().and_then(parse_range).filter(|_| state.opts.ranges) {
        Some((a, b)) if a < len => ("206 Partial Content", a, b.unwrap_or(len - 1).min(len - 1) + 1),
        Some(_) => {
            let msg = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(msg.as_bytes()).await?;
            return Ok(());
        }
        None => ("200 OK", 0, len),
    };

    let mut header = format!("HTTP/1.1 {status}\r\nETag: {etag}\r\nConnection: close\r\n");
    if state.opts.send_length || status.starts_with("206") {
        header.push_str(&format!("Content-Length: {}\r\n", end - start));
    }
    if status.starts_with("206") {
        header.push_str(&format!("Content-Range: bytes {}-{}/{len}\r\n", start, end - 1));
    }
    if state.opts.ranges {
        header.push_str("Accept-Ranges: bytes\r\n");
    }
    if let Some(cd) = &state.opts.content_disposition {
        header.push_str(&format!("Content-Disposition: {cd}\r\n"));
    }
    header.push_str("\r\n");
    stream.write_all(header.as_bytes()).await?;
    if method == "HEAD" {
        return Ok(());
    }

    // The probe asks for one byte; count only real body requests.
    if end - start > 1 {
        state.body_requests.fetch_add(1, Ordering::SeqCst);
    }
    let now = state.active.fetch_add(1, Ordering::SeqCst) + 1;
    state.max_active.fetch_max(now, Ordering::SeqCst);
    let drop = end - start > 1
        && state.drops_left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
    let mut throttle = state.opts.throttle.filter(|_| !(state.opts.first_unthrottled && connection == 1));
    let take = |left: &AtomicUsize| {
        end - start > 1 && left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
    };
    if take(&state.slow_left) {
        throttle = state.opts.slow_first;
    }
    if take(&state.stalls_left) {
        let keep = (state.opts.stall_after as usize).min((end - start) as usize);
        let _ = stream.write_all(&data[start as usize..start as usize + keep]).await;
        state.bytes_served.fetch_add(keep as u64, Ordering::SeqCst);
        // Hang: no more data, no close, until the client gives up on this connection.
        let mut sink = [0u8; 64];
        let _ = tokio::time::timeout(Duration::from_secs(60), stream.read(&mut sink)).await;
        state.active.fetch_sub(1, Ordering::SeqCst);
        return Ok(());
    }
    let result = send_body(
        &mut stream,
        &data[start as usize..end as usize],
        throttle,
        drop.then_some(state.opts.drop_after),
        &state,
    )
    .await;
    state.active.fetch_sub(1, Ordering::SeqCst);
    result
}

async fn send_body(
    stream: &mut TcpStream,
    body: &[u8],
    throttle: Option<u64>,
    drop_after: Option<u64>,
    state: &State,
) -> std::io::Result<()> {
    const CHUNK: usize = 16 * 1024;
    let mut sent = 0u64;
    for chunk in body.chunks(CHUNK) {
        let chunk = match drop_after {
            Some(limit) if sent + chunk.len() as u64 > limit => {
                let keep = (limit - sent) as usize;
                stream.write_all(&chunk[..keep]).await?;
                state.bytes_served.fetch_add(keep as u64, Ordering::SeqCst);
                return stream.shutdown().await;
            }
            _ => chunk,
        };
        stream.write_all(chunk).await?;
        sent += chunk.len() as u64;
        state.bytes_served.fetch_add(chunk.len() as u64, Ordering::SeqCst);
        if let Some(bps) = throttle {
            tokio::time::sleep(Duration::from_secs_f64(chunk.len() as f64 / bps as f64)).await;
        }
    }
    stream.flush().await
}

fn parse_range(v: &str) -> Option<(u64, Option<u64>)> {
    let r = v.strip_prefix("bytes=")?;
    let (a, b) = r.split_once('-')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()))
}

/// Deterministic pseudo-random bytes (xorshift), so tests need no RNG crate.
pub fn data(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

pub fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ferry-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
