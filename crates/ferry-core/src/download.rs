//! One download, from the first request to the renamed, complete file.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::{HeaderMap, RANGE};
use reqwest::{Client, StatusCode, Url};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::engine::{DownloadId, DownloadSpec, Event, Settings};
use crate::error::{Error, Result};
use crate::http::{self, ProbeInfo};
use crate::limiter::RateLimiter;
use crate::naming;
use crate::segments::SegmentMap;
use crate::state::{self, ResumeState};

const STATE_SAVE_EVERY: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Waits on HTTP 429 before the download fails (about two minutes with one-second waits).
const MAX_RATE_LIMIT_WAITS: u32 = 120;

pub(crate) struct JobContext {
    pub id: DownloadId,
    pub spec: DownloadSpec,
    pub settings: Settings,
    pub client: Client,
    pub global: Arc<RateLimiter>,
    pub local: Arc<RateLimiter>,
    pub events: async_channel::Sender<Event>,
    pub notes: UnboundedSender<(DownloadId, JobNote)>,
    pub cancel: CancellationToken,
}

pub(crate) enum JobNote {
    Resolved(PathBuf),
    Finished(Outcome),
}

pub(crate) enum Outcome {
    Completed { path: PathBuf, size: u64 },
    Stopped,
    Failed(Error),
}

/// State shared by the connections of one download.
struct Shared {
    map: Mutex<SegmentMap>,
    file: File,
    /// Connections currently fetching.
    active: AtomicUsize,
    /// Connections still running. The last one never retires.
    alive: AtomicUsize,
    url: Url,
    headers: HeaderMap,
    ranged: bool,
}

pub(crate) async fn run(ctx: JobContext) -> Outcome {
    let ctx = Arc::new(ctx);
    match run_inner(&ctx).await {
        Ok(outcome) => outcome,
        Err(Error::Stopped) => Outcome::Stopped,
        Err(e) => Outcome::Failed(e),
    }
}

async fn run_inner(ctx: &Arc<JobContext>) -> Result<Outcome> {
    let url = Url::parse(&ctx.spec.url).map_err(|e| Error::InvalidUrl(format!("{}: {e}", ctx.spec.url)))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::InvalidUrl(format!("unsupported scheme: {}", url.scheme())));
    }
    let headers = http::header_map(&ctx.spec.headers);
    let info = probe_with_retries(ctx, &url, &headers).await?;
    // Segments go straight to the redirect target: do not hand it cookies meant for another origin.
    let headers = http::headers_for(&url, &info.final_url, &headers);
    let resumable = info.ranges && info.size.is_some_and(|s| s > 0);
    let connections = ctx.spec.connections.unwrap_or(ctx.settings.connections).clamp(1, 32);

    // Where the file goes, and whether an earlier partial download can be continued.
    let (target, map, resumed) = prepare_target(ctx, &info, resumable, connections)?;
    let _ = ctx.notes.send((ctx.id, JobNote::Resolved(target.clone())));
    let _ = ctx.events.try_send(Event::Resolved { id: ctx.id, path: target.clone(), size: info.size, resumable });

    let part = state::part_path(&target);
    let file = OpenOptions::new().create(true).write(true).truncate(!resumed).open(&part)?;
    if !resumed && let Some(size) = info.size {
        file.set_len(size)?;
    }

    let shared = Arc::new(Shared {
        map: Mutex::new(map),
        file,
        active: AtomicUsize::new(0),
        alive: AtomicUsize::new(0),
        url: info.final_url.clone(),
        headers,
        ranged: info.ranges,
    });
    let save = |shared: &Shared| -> Result<()> {
        if !resumable {
            return Ok(());
        }
        let segments = shared.map.lock().unwrap().segments().to_vec();
        // Data before state: never record bytes that are not on disk yet.
        shared.file.sync_data()?;
        let st = ResumeState::new(
            ctx.spec.url.clone(),
            info.size.unwrap_or(0),
            info.etag.clone(),
            info.last_modified.clone(),
            segments,
        );
        state::save(&state::state_path(&target), &st)?;
        Ok(())
    };

    let stop = ctx.cancel.child_token();
    let workers = if resumable { connections } else { 1 };
    shared.alive.store(workers, Ordering::SeqCst);
    let mut set = JoinSet::new();
    for _ in 0..workers {
        set.spawn(worker(ctx.clone(), shared.clone(), stop.clone()));
    }

    let mut ticker = tokio::time::interval(ctx.settings.progress_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut meter = SpeedMeter::new(shared.map.lock().unwrap().downloaded());
    let mut last_save = Instant::now();
    let result: Result<()> = loop {
        tokio::select! {
            joined = set.join_next() => match joined {
                None => break Ok(()),
                Some(Ok(Ok(()))) => {}
                Some(Ok(Err(e))) => break Err(e),
                Some(Err(e)) => break Err(Error::Other(format!("connection task failed: {e}"))),
            },
            _ = ticker.tick() => {
                emit_progress(ctx, &shared, &info, &mut meter);
                if last_save.elapsed() >= STATE_SAVE_EVERY {
                    save(&shared)?;
                    last_save = Instant::now();
                }
            }
        }
    };

    // Stop the remaining connections (on error or user stop) and wait for them, so the state below is final.
    stop.cancel();
    while set.join_next().await.is_some() {}
    emit_progress(ctx, &shared, &info, &mut meter);

    if let Err(e) = result {
        save(&shared)?;
        return Err(if ctx.cancel.is_cancelled() { Error::Stopped } else { e });
    }
    let (complete, size) = {
        let map = shared.map.lock().unwrap();
        (map.is_complete(), map.downloaded())
    };
    if !complete {
        save(&shared)?;
        return Err(Error::Incomplete);
    }

    shared.file.sync_all()?;
    drop(shared);
    // The name may have been taken while we downloaded.
    let final_path = if target.exists() {
        naming::unique_path(target.parent().unwrap_or(&target), &file_name(&target))
    } else {
        target.clone()
    };
    std::fs::rename(&part, &final_path)?;
    let _ = std::fs::remove_file(state::state_path(&target));
    Ok(Outcome::Completed { path: final_path, size })
}

/// The first request, retried like a segment: a network blip or a rate limit at the start should not fail it.
async fn probe_with_retries(ctx: &JobContext, url: &Url, headers: &HeaderMap) -> Result<ProbeInfo> {
    let mut attempt = 0u32;
    loop {
        let err = tokio::select! {
            _ = ctx.cancel.cancelled() => return Err(Error::Stopped),
            r = http::probe(&ctx.client, url.clone(), headers) => match r {
                Ok(info) => return Ok(info),
                Err(e) => e,
            },
        };
        if !err.is_retryable() || attempt >= ctx.settings.max_retries {
            return Err(err);
        }
        attempt += 1;
        let delay = match err {
            Error::RateLimited(after) => Duration::from_secs(after.unwrap_or(1).clamp(1, 60)),
            _ => ctx.settings.retry_base.saturating_mul(1 << (attempt - 1).min(16)).min(MAX_BACKOFF),
        };
        tokio::select! {
            _ = ctx.cancel.cancelled() => return Err(Error::Stopped),
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

/// Picks the target path and the segment map: a valid earlier state is continued, anything else starts fresh.
fn prepare_target(
    ctx: &JobContext,
    info: &ProbeInfo,
    resumable: bool,
    connections: usize,
) -> Result<(PathBuf, SegmentMap, bool)> {
    let fresh = || {
        if resumable {
            SegmentMap::split(info.size.unwrap_or(0), connections, ctx.settings.min_split)
        } else {
            SegmentMap::single(info.size)
        }
    };
    if let Some(target) = ctx.spec.resume_path.clone() {
        let saved = resumable
            .then(|| state::load(&state::state_path(&target)))
            .flatten()
            .filter(|s| s.matches(info.size, info.etag.as_deref(), info.last_modified.as_deref()))
            .filter(|_| state::part_path(&target).exists());
        if let Some(saved) = saved {
            return Ok((target, SegmentMap::from_segments(saved.segments), true));
        }
        // The remote file changed or nothing usable was kept: start over under the same name.
        let _ = std::fs::remove_file(state::state_path(&target));
        let _ = std::fs::remove_file(state::part_path(&target));
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        return Ok((target, fresh(), false));
    }
    let name = naming::sanitize(
        &ctx.spec
            .filename
            .clone()
            .or_else(|| info.filename.clone())
            .or_else(|| naming::from_url(&info.final_url))
            .unwrap_or_else(|| naming::FALLBACK_NAME.to_string()),
    );
    let dir = ctx.spec.dirs.dir_for(&name);
    std::fs::create_dir_all(&dir)?;
    Ok((naming::unique_path(&dir, &name), fresh(), false))
}

/// One connection: works on a free segment, then keeps stealing halves of the largest remaining one.
async fn worker(ctx: Arc<JobContext>, shared: Arc<Shared>, stop: CancellationToken) -> Result<()> {
    loop {
        let index = {
            let mut map = shared.map.lock().unwrap();
            let next =
                map.claim_idle().or_else(|| if shared.ranged { map.steal(ctx.settings.min_split) } else { None });
            match next {
                Some(i) => i,
                None => return Ok(()),
            }
        };
        shared.active.fetch_add(1, Ordering::Relaxed);
        let result = fetch_segment(&ctx, &shared, index, &stop).await;
        shared.active.fetch_sub(1, Ordering::Relaxed);
        shared.map.lock().unwrap().release(index);
        match result? {
            Fetch::Done => {}
            // The segment stays unfinished and idle; the remaining connections pick it up.
            Fetch::Retired => return Ok(()),
        }
    }
}

enum Fetch {
    Done,
    /// This connection gave up so the others can finish (the server limits connections, or it kept failing).
    Retired,
}

/// Leaves the download if another connection is still running. Returns false for the last one.
fn try_retire(shared: &Shared) -> bool {
    shared.alive.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n > 1).then(|| n - 1)).is_ok()
}

/// Fetches one segment, retrying with exponential backoff. Progress resets the retry count.
///
/// Servers that limit connections per client answer the extra ones with 429 or 503: such a connection retires at
/// once instead of waiting, and when retries run out a connection retires too, as long as another one is running.
async fn fetch_segment(ctx: &JobContext, shared: &Shared, index: usize, stop: &CancellationToken) -> Result<Fetch> {
    let mut attempt = 0u32;
    let mut rate_limit_waits = 0u32;
    loop {
        let before = shared.map.lock().unwrap().get(index).pos;
        let err = match fetch_once(ctx, shared, index, stop).await {
            Ok(()) => return Ok(Fetch::Done),
            Err(e) => e,
        };
        if matches!(err, Error::Stopped) {
            return Err(err);
        }
        if matches!(err, Error::RateLimited(_) | Error::Status(503)) && try_retire(shared) {
            return Ok(Fetch::Retired);
        }
        if let Error::RateLimited(after) = err {
            // Rate limits clear quickly: wait what the server asks (or a second) instead of backing off.
            rate_limit_waits += 1;
            if rate_limit_waits > MAX_RATE_LIMIT_WAITS {
                return Err(err);
            }
            let delay = Duration::from_secs(after.unwrap_or(1).clamp(1, 60));
            tokio::select! {
                _ = stop.cancelled() => return Err(Error::Stopped),
                _ = tokio::time::sleep(delay) => {}
            }
            continue;
        }
        if !err.is_retryable() {
            return Err(err);
        }
        if shared.map.lock().unwrap().get(index).pos > before {
            attempt = 0;
        }
        if attempt >= ctx.settings.max_retries {
            return if try_retire(shared) { Ok(Fetch::Retired) } else { Err(err) };
        }
        attempt += 1;
        let delay = ctx.settings.retry_base.saturating_mul(1 << (attempt - 1).min(16)).min(MAX_BACKOFF);
        tokio::select! {
            _ = stop.cancelled() => return Err(Error::Stopped),
            _ = tokio::time::sleep(delay) => {}
        }
        if !shared.ranged {
            // Without ranges the server can only start over.
            shared.map.lock().unwrap().rewind(index);
        }
    }
}

async fn fetch_once(ctx: &JobContext, shared: &Shared, index: usize, stop: &CancellationToken) -> Result<()> {
    let seg = shared.map.lock().unwrap().get(index);
    if seg.is_done() {
        return Ok(());
    }
    let mut req = ctx.client.get(shared.url.clone()).headers(shared.headers.clone());
    if shared.ranged {
        // Open-ended on purpose: when this segment is done, the connection can read on into an idle neighbour.
        req = req.header(RANGE, format!("bytes={}-", seg.pos));
    }
    let resp = tokio::select! {
        _ = stop.cancelled() => return Err(Error::Stopped),
        r = req.send() => r?,
    };
    let status = resp.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::RateLimited(http::retry_after(resp.headers())));
    }
    if !status.is_success() {
        return Err(Error::Status(status.as_u16()));
    }
    if shared.ranged
        && (status != StatusCode::PARTIAL_CONTENT || http::content_range_start(resp.headers()) != Some(seg.pos))
    {
        return Err(Error::RangeIgnored);
    }

    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            biased;
            _ = stop.cancelled() => return Err(Error::Stopped),
            n = stream.next() => n,
        };
        let Some(chunk) = next else { break };
        let chunk = chunk?;
        let len = chunk.len() as u64;
        tokio::select! {
            biased;
            _ = stop.cancelled() => return Err(Error::Stopped),
            _ = async { ctx.local.acquire(len).await; ctx.global.acquire(len).await; } => {}
        }
        // Write under the lock: a concurrent steal may have moved this segment's end.
        let done = {
            let mut map = shared.map.lock().unwrap();
            let mut data: &[u8] = &chunk;
            loop {
                let s = map.get(index);
                let allowed = (data.len() as u64).min(s.remaining()) as usize;
                if allowed > 0 {
                    shared.file.write_all_at(&data[..allowed], s.pos)?;
                    map.advance(index, allowed as u64);
                    data = &data[allowed..];
                }
                if !map.get(index).is_done() {
                    break false;
                }
                // The rest of the stream is the next segment's data: keep it if nobody works on that one.
                if !map.extend_into_next(index) {
                    break true;
                }
                if data.is_empty() {
                    break false;
                }
            }
        };
        if done {
            return Ok(());
        }
    }
    let mut map = shared.map.lock().unwrap();
    let s = map.get(index);
    if s.end == u64::MAX {
        map.close_open_end(index);
        return Ok(());
    }
    if s.is_done() { Ok(()) } else { Err(Error::Incomplete) }
}

fn emit_progress(ctx: &JobContext, shared: &Shared, info: &ProbeInfo, meter: &mut SpeedMeter) {
    let (downloaded, complete) = {
        let map = shared.map.lock().unwrap();
        (map.downloaded(), map.is_complete())
    };
    let size = info.size.or(complete.then_some(downloaded));
    let _ = ctx.events.try_send(Event::Progress {
        id: ctx.id,
        downloaded,
        size,
        speed: meter.update(downloaded),
        connections: shared.active.load(Ordering::Relaxed),
    });
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| naming::FALLBACK_NAME.into())
}

/// Smoothed bytes per second.
struct SpeedMeter {
    last_bytes: u64,
    last_time: Instant,
    speed: f64,
    primed: bool,
}

impl SpeedMeter {
    fn new(bytes: u64) -> Self {
        Self { last_bytes: bytes, last_time: Instant::now(), speed: 0.0, primed: false }
    }

    fn update(&mut self, bytes: u64) -> u64 {
        let now = Instant::now();
        let dt = now.duration_since(self.last_time).as_secs_f64();
        if dt > 0.05 {
            let instant = bytes.saturating_sub(self.last_bytes) as f64 / dt;
            self.speed = if self.primed { 0.3 * instant + 0.7 * self.speed } else { instant };
            self.primed = true;
            self.last_bytes = bytes;
            self.last_time = now;
        }
        self.speed as u64
    }
}
