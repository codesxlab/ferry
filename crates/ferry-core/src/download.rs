//! One download, from the first request to the renamed, complete file.

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::HeaderMap;
use reqwest::{Client, Url};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::engine::{DownloadId, DownloadSpec, Event, ExistsPolicy, MirrorIssue, Proxy, Settings};
use crate::error::{Error, Result};
use crate::health::{HostLimits, SlowWatch};
use crate::http::{self, ProbeInfo, Probed};
use crate::limiter::RateLimiter;
use crate::naming;
use crate::rules;
use crate::segments::{SegmentMap, SegmentView};
use crate::source::Source;
use crate::state::{self, MirrorSpan, ResumeState};

const STATE_SAVE_EVERY: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Waits on HTTP 429 before the download fails (about two minutes with one-second waits).
const MAX_RATE_LIMIT_WAITS: u32 = 120;
/// Most mirrors one download uses besides its main link.
const MAX_MIRRORS: usize = 8;
/// Bytes compared between the main link and a mirror, from the middle of the file, before the mirror is used.
const SAMPLE_BYTES: u64 = 32 << 10;
/// Spots of mirror data compared with the main link when a download without a checksum is complete, and their size.
const SPOT_CHECKS: usize = 8;
const SPOT_BYTES: u64 = 4 << 10;
/// Failures in a row after which a mirror is dropped. An answer that it cannot serve the file drops it at once.
const MIRROR_FAILURES: u32 = 3;

pub(crate) struct JobContext {
    pub id: DownloadId,
    pub spec: DownloadSpec,
    pub settings: Settings,
    pub client: Client,
    pub global: Arc<RateLimiter>,
    pub local: Arc<RateLimiter>,
    /// Connections this download should have; the UI can change it while the download runs.
    pub target: Arc<AtomicUsize>,
    pub events: async_channel::Sender<Event>,
    pub notes: UnboundedSender<(DownloadId, JobNote)>,
    pub cancel: CancellationToken,
    /// The link was just replaced: continue the partial file or fail, never start it over.
    pub same_file: bool,
    /// The download's own headers (from the browser), before any rule.
    pub own_headers: Vec<(String, String)>,
    /// The proxy of the general settings, for hosts without a rule of their own.
    pub general_proxy: Proxy,
    pub host_limits: Arc<HostLimits>,
    /// Fetch in order from the front; the UI can switch it while the download runs.
    pub sequential: Arc<AtomicBool>,
    /// What the finished file must match; the UI can set it while the download runs.
    pub checksum: Arc<Mutex<Option<crate::checksum::Checksum>>>,
    /// End now and keep what arrived (only for a download of unknown size, such as a live stream).
    pub keep: Arc<AtomicBool>,
}

impl JobContext {
    fn in_order(&self) -> bool {
        self.sequential.load(Ordering::Relaxed)
    }

    /// The size of the chunks an in-order download is fetched in.
    fn chunk(&self) -> u64 {
        self.settings.min_split.max(1).saturating_mul(4)
    }
}

pub(crate) enum JobNote {
    Resolved(PathBuf),
    Finished(Outcome),
}

pub(crate) enum Outcome {
    /// `cut_short`: a live broadcast broke off and could not be reached again; the file is what was recorded.
    Completed {
        path: PathBuf,
        size: u64,
        verified: Option<crate::checksum::Checksum>,
        cut_short: bool,
    },
    Skipped {
        path: PathBuf,
    },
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
    /// Connections the server accepts: lowered when one retires on 429/503 or after failing, so the ticker does not
    /// start it again. Reset when the user asks for a different count.
    cap: AtomicUsize,
    /// Where the data comes from: the main link first, then the mirrors that passed the checks.
    sources: Vec<Slot>,
    /// Mirrors left out, as the user gave them, and why.
    dropped: Mutex<Vec<(String, MirrorIssue)>>,
    /// The source each busy segment is read from, by segment index.
    reading: Mutex<std::collections::HashMap<usize, usize>>,
    /// The bytes mirrors wrote, in this session and (from the resume file) in earlier ones.
    from_mirrors: Mutex<Vec<MirrorSpan>>,
    ranged: bool,
    /// A live broadcast: a broken connection is opened again and records on after what arrived.
    live: bool,
    /// The server the data comes from, for the shared connection limits.
    host: String,
    /// Bytes fetched by each running connection, by connection number.
    meters: Mutex<std::collections::HashMap<u64, u64>>,
    next_connection: std::sync::atomic::AtomicU64,
    /// Connections to open again (they fell far behind the others).
    reconnect: Mutex<std::collections::HashSet<u64>>,
}

/// One place the data comes from.
struct Slot {
    /// As the user gave it, for reporting a dropped mirror.
    link: String,
    source: Source,
    /// Connections reading from it now.
    active: AtomicUsize,
    /// Failures in a row (mirrors only).
    failures: std::sync::atomic::AtomicU32,
    /// No longer used (mirrors only; the main link is never dropped).
    dropped: AtomicBool,
}

impl Slot {
    fn new(link: String, source: Source) -> Self {
        Self {
            link,
            source,
            active: AtomicUsize::new(0),
            failures: std::sync::atomic::AtomicU32::new(0),
            dropped: AtomicBool::new(false),
        }
    }
}

/// Counts a connection on a source while it reads from it.
struct Reading<'a>(&'a Slot);

impl<'a> Reading<'a> {
    fn start(slot: &'a Slot) -> Self {
        slot.active.fetch_add(1, Ordering::SeqCst);
        Self(slot)
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One connection's entry in `Shared::meters`, from its start until it leaves the download.
struct ConnectionMeter<'a> {
    shared: &'a Shared,
    id: u64,
}

impl<'a> ConnectionMeter<'a> {
    fn open(shared: &'a Shared) -> Self {
        let id = shared.next_connection.fetch_add(1, Ordering::Relaxed);
        shared.meters.lock().unwrap().insert(id, 0);
        Self { shared, id }
    }

    fn add(&self, bytes: u64) {
        if let Some(n) = self.shared.meters.lock().unwrap().get_mut(&self.id) {
            *n += bytes;
        }
    }

    /// Whether this connection was found far behind; asking clears it.
    fn should_reconnect(&self) -> bool {
        self.shared.reconnect.lock().unwrap().remove(&self.id)
    }
}

impl Drop for ConnectionMeter<'_> {
    fn drop(&mut self) {
        self.shared.meters.lock().unwrap().remove(&self.id);
        self.shared.reconnect.lock().unwrap().remove(&self.id);
    }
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
    let (info, main) = match url.scheme() {
        "http" | "https" => {
            let start = (ctx.client.clone(), ctx.settings.proxy.clone(), http::header_map(&ctx.spec.headers));
            let (info, client, url, headers) = find_file(ctx, url, start).await?;
            // Segments go straight to the redirect target: do not hand it cookies meant for another origin.
            let headers = http::headers_for(&url, &info.final_url, &headers);
            let main = Source::Http { client, url: info.final_url.clone(), headers };
            (info, main)
        }
        "ftp" | "ftps" => find_ftp_file(ctx, &url).await?,
        other => return Err(Error::InvalidUrl(format!("unsupported scheme: {other}"))),
    };
    let resumable = info.ranges && info.size.is_some_and(|s| s > 0);
    let host = info.final_url.host_str().unwrap_or_default().to_string();
    // A server that refused extra connections lately gets no more than it accepted, from the start.
    let learned = ctx.host_limits.get(&host);
    let connections = ctx.target.load(Ordering::SeqCst).clamp(1, 32).min(learned.unwrap_or(usize::MAX));

    // Where the file goes, and whether an earlier partial download can be continued.
    let (target, dest, map, resumed, earlier_spans) = match prepare_target(ctx, &info, resumable, connections)? {
        Prepared::Ready { target, dest, map, resumed, spans } => (target, dest, map, resumed, spans),
        Prepared::Exists(path) => {
            let _ = ctx.events.try_send(Event::Resolved {
                id: ctx.id,
                path: path.clone(),
                size: info.size,
                resumable,
                host,
            });
            return Ok(Outcome::Skipped { path });
        }
    };
    let _ = ctx.notes.send((ctx.id, JobNote::Resolved(target.clone())));
    let _ = ctx.events.try_send(Event::Resolved {
        id: ctx.id,
        path: target.clone(),
        size: info.size,
        resumable,
        host: host.clone(),
    });

    let mut sources = vec![Slot::new(ctx.spec.url.clone(), main.clone())];
    let mut dropped = Vec::new();
    if !ctx.spec.mirrors.is_empty() {
        if resumable {
            let (good, bad) = find_mirrors(ctx, &main, &info).await?;
            sources.extend(good);
            dropped = bad;
        } else {
            let issue = if info.ranges { MirrorIssue::OtherSize } else { MirrorIssue::NoRanges };
            dropped = ctx.spec.mirrors.iter().take(MAX_MIRRORS).map(|m| (m.clone(), issue.clone())).collect();
        }
        let hosts = sources.iter().map(|s| s.source.host()).collect();
        let _ = ctx.events.try_send(Event::Mirrors {
            id: ctx.id,
            hosts,
            used: sources.len() - 1,
            dropped: dropped.clone(),
        });
    }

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
        cap: AtomicUsize::new(learned.unwrap_or(usize::MAX)),
        sources,
        dropped: Mutex::new(dropped),
        reading: Mutex::new(std::collections::HashMap::new()),
        from_mirrors: Mutex::new(earlier_spans),
        ranged: info.ranges,
        live: info.live,
        host: host.clone(),
        meters: Mutex::new(std::collections::HashMap::new()),
        next_connection: std::sync::atomic::AtomicU64::new(0),
        reconnect: Mutex::new(std::collections::HashSet::new()),
    });
    let save = |shared: &Shared| -> Result<()> {
        if !resumable {
            return Ok(());
        }
        let segments = shared.map.lock().unwrap().compacted();
        // Data before state: never record bytes that are not on disk yet.
        shared.file.sync_data()?;
        let mut st = ResumeState::new(
            ctx.spec.url.clone(),
            info.size.unwrap_or(0),
            info.etag.clone(),
            info.last_modified.clone(),
            segments,
        );
        st.mirror_spans = shared.from_mirrors.lock().unwrap().clone();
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
    let mut meter = SpeedMeter::new(&shared.map.lock().unwrap());
    let mut slow_watch = SlowWatch::new(ctx.settings.slow_window);
    let mut was_in_order = ctx.in_order();
    let mut last_save = Instant::now();
    let mut last_target = ctx.target.load(Ordering::SeqCst);
    let mut kept = false;
    let result: Result<()> = loop {
        tokio::select! {
            joined = set.join_next() => match joined {
                None => break Ok(()),
                Some(Ok(Ok(()))) => {}
                Some(Ok(Err(e))) => break Err(e),
                Some(Err(e)) => break Err(Error::Other(format!("connection task failed: {e}"))),
            },
            _ = ticker.tick() => {
                // "Stop and keep": a stream without a size ends here, with what arrived as the file. Anything else
                // (a size became known, nothing arrived yet) forgets the request.
                if ctx.keep.swap(false, Ordering::SeqCst)
                    && info.size.is_none()
                    && shared.map.lock().unwrap().downloaded() > 0
                {
                    kept = true;
                    break Ok(());
                }
                // The user changed the count: the server gets another chance at the new number.
                let wanted = ctx.target.load(Ordering::SeqCst).clamp(1, 32);
                if wanted != last_target {
                    last_target = wanted;
                    shared.cap.store(usize::MAX, Ordering::SeqCst);
                    ctx.host_limits.forget(&shared.host);
                }
                // Switched to in order: connections far ahead finish their chunk and come back to the front.
                let in_order = ctx.in_order();
                if in_order && !was_in_order && resumable {
                    shared.map.lock().unwrap().make_sequential(ctx.chunk());
                }
                was_in_order = in_order;
                // A connection far behind the others is replaced (not while a speed limit evens them out).
                let running: Vec<(u64, u64)> = shared.meters.lock().unwrap().iter().map(|(&i, &b)| (i, b)).collect();
                let slow = slow_watch.check(&running);
                if let Some(stream) = slow.filter(|_| resumable && ctx.local.rate() == 0 && ctx.global.rate() == 0) {
                    shared.reconnect.lock().unwrap().insert(stream);
                }
                // More connections were asked for: start them while there is work to share.
                while resumable
                    && shared.alive.load(Ordering::SeqCst) < wanted.min(shared.cap.load(Ordering::SeqCst))
                    && shared.map.lock().unwrap().has_work(ctx.settings.min_split)
                {
                    shared.alive.fetch_add(1, Ordering::SeqCst);
                    set.spawn(worker(ctx.clone(), shared.clone(), stop.clone()));
                }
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

    // A broadcast that broke off for good keeps what was recorded, like "Stop and keep". Never one with a checksum:
    // the file it promises is a whole one, so a cut one must fail, not pass unchecked.
    let mut cut_short = false;
    let result = match result {
        Err(e)
            if is_live(ctx, &shared)
                && !ctx.cancel.is_cancelled()
                && (e.is_retryable() || matches!(e, Error::Status(_)))
                && shared.map.lock().unwrap().downloaded() > 0 =>
        {
            kept = true;
            cut_short = true;
            Ok(())
        }
        other => other,
    };
    if let Err(e) = result {
        save(&shared)?;
        return Err(if ctx.cancel.is_cancelled() { Error::Stopped } else { e });
    }
    let (complete, size) = {
        let mut map = shared.map.lock().unwrap();
        if kept {
            map.close_open_end(0);
        }
        (map.is_complete(), map.downloaded())
    };
    if !complete {
        save(&shared)?;
        return Err(Error::Incomplete);
    }

    if info.size.is_none() {
        // Without a size the file grew as data came; an earlier attempt that got further left bytes past the end.
        shared.file.set_len(size)?;
    }
    shared.file.sync_all()?;
    // A kept stream ends wherever the user stopped it: no checksum can be about it.
    let expected = if kept { None } else { ctx.checksum.lock().unwrap().clone() };
    // Without a checksum, spots of what mirrors sent (in any session) are compared with the main link. On a
    // difference, all their parts are marked to be fetched again, so resuming gets them from the main link. When the
    // check cannot finish, the state keeps the spans and the check runs again on the next attempt.
    if expected.is_none() && !kept {
        let spans = shared.from_mirrors.lock().unwrap().clone();
        if let Err(e) = spot_check(ctx, &shared, &part, &spans).await {
            if matches!(e, Error::MirrorMismatch(_)) {
                let size = info.size.unwrap_or(0);
                *shared.map.lock().unwrap() = SegmentMap::from_segments(refetch(size, &spans));
                shared.from_mirrors.lock().unwrap().clear();
            }
            save(&shared)?;
            return Err(e);
        }
    }
    drop(shared);
    if let Some(expected) = &expected {
        let _ = ctx.events.try_send(Event::Status { id: ctx.id, status: crate::engine::Status::Verifying });
        crate::checksum::verify(&part, expected, &ctx.cancel).await?;
    }
    // Overwrite: the existing file is replaced only now. Otherwise the name may have been taken while we downloaded.
    let final_path = if ctx.settings.on_exists == ExistsPolicy::Overwrite {
        dest
    } else if target.exists() {
        naming::unique_path(target.parent().unwrap_or(&target), &file_name(&target))
    } else {
        target.clone()
    };
    std::fs::rename(&part, &final_path)?;
    let _ = std::fs::remove_file(state::state_path(&target));
    Ok(Outcome::Completed { path: final_path, size, verified: expected, cut_short })
}

/// Compares up to [`SPOT_CHECKS`] spots of [`SPOT_BYTES`], at random among the bytes mirrors wrote, with the main
/// link. A mirror that passed the checks at the start could still send other bytes elsewhere.
async fn spot_check(ctx: &JobContext, shared: &Shared, part: &std::path::Path, spans: &[MirrorSpan]) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let total: u64 = spans.iter().map(|m| m.end - m.start).sum();
    if total == 0 {
        return Ok(());
    }
    let mut file = File::open(part)?;
    for _ in 0..SPOT_CHECKS {
        let mut at = random() % total;
        let Some(span) = spans.iter().find(|m| {
            let len = m.end - m.start;
            if at < len {
                true
            } else {
                at -= len;
                false
            }
        }) else {
            break;
        };
        let pos = span.start + at;
        let len = SPOT_BYTES.min(span.end - pos);
        let mut theirs = vec![0u8; len as usize];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut theirs)?;
        let ours = read_sample(ctx, &shared.sources[0].source, pos, len, true).await?;
        if ours != theirs {
            return Err(Error::MirrorMismatch(span.mirror.clone()));
        }
    }
    Ok(())
}

/// The segments of a complete file of `size` bytes with the mirrors' spans to be fetched again.
fn refetch(size: u64, spans: &[MirrorSpan]) -> Vec<crate::segments::Segment> {
    let mut bad: Vec<(u64, u64)> = spans.iter().map(|m| (m.start, m.end)).collect();
    bad.sort_unstable();
    let mut out: Vec<crate::segments::Segment> = Vec::new();
    let mut at = 0;
    for (a, b) in bad {
        let a = a.max(at);
        if b <= a {
            continue;
        }
        if a > at {
            out.push(crate::segments::Segment { start: at, end: a, pos: a });
        }
        match out.last_mut() {
            // Joins an overlapping or touching span that is to be fetched again too.
            Some(last) if last.pos == last.start && last.end == a => last.end = b,
            _ => out.push(crate::segments::Segment::new(a, b)),
        }
        at = b;
    }
    if size > at {
        out.push(crate::segments::Segment { start: at, end: size, pos: size });
    }
    out
}

/// A number no server can guess (the standard library's random hash keys), for picking what to compare.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.finish()
}

/// Whether the download is a live broadcast now: the server said so, and the user gave no checksum (which would mean
/// a file of fixed content, to be fetched again from its start and checked).
fn is_live(ctx: &JobContext, shared: &Shared) -> bool {
    shared.live && ctx.checksum.lock().unwrap().is_none()
}

/// Whether `target` has a continuable partial download with some data in it.
fn has_progress(target: &std::path::Path) -> bool {
    state::part_path(target).exists()
        && state::load(&state::state_path(target)).is_some_and(|s| s.segments.iter().any(|g| g.pos > g.start))
}

/// Probes the link, following redirects into hosts under another site rule by hand: each such step gets that rule's
/// proxy and headers (or the general ones), and the download's own credentials only on their own origin. Returns
/// what was found, the client for it, the link of the last step and its headers.
async fn find_file(
    ctx: &JobContext,
    mut url: Url,
    (mut client, mut proxy, mut headers): (Client, Proxy, HeaderMap),
) -> Result<(ProbeInfo, reqwest::Client, Url, HeaderMap)> {
    let first = url.clone();
    for _ in 0..=10 {
        let next = match probe_with_retries(ctx, &client, &url, &headers).await? {
            Probed::File(info) => return Ok((info, client, url, headers)),
            Probed::Moved(next) => next,
        };
        if next.scheme() == "http" && url.scheme() == "https" {
            return Err(Error::Network("refusing a redirect from https to http".into()));
        }
        if !matches!(next.scheme(), "http" | "https") {
            return Err(Error::InvalidUrl(format!("redirected to an unsupported scheme: {}", next.scheme())));
        }
        (client, proxy, headers) = setup_for(ctx, &first, &next, &client, &proxy)?;
        url = next;
    }
    Err(Error::Network("too many redirects".into()))
}

/// The client and headers for a request to `next`, a link the download's own link `first` led to or a mirror of it:
/// the site rule of its host (or the general proxy), and the download's own credentials only on their own origin.
fn setup_for(
    ctx: &JobContext,
    first: &Url,
    next: &Url,
    client: &Client,
    proxy: &Proxy,
) -> Result<(Client, Proxy, HeaderMap)> {
    let rule = next.host_str().and_then(|h| rules::find(&ctx.settings.site_rules, h));
    let mut own = ctx.own_headers.clone();
    http::keep_credentials_for(first.as_str(), next.as_str(), &mut own);
    let pairs = match rule {
        Some(rule) => rules::merge_headers(rule, &own),
        None => own,
    };
    let wanted = rule.and_then(|r| r.proxy.clone()).unwrap_or_else(|| ctx.general_proxy.clone());
    let client = if &wanted == proxy {
        client.clone()
    } else {
        http::client(&Settings { proxy: wanted.clone(), ..ctx.settings.clone() })?
    };
    Ok((client, wanted, http::header_map(&pairs)))
}

/// Checks the mirrors (at most [`MAX_MIRRORS`], all at once) against the main link: each must follow to a file of
/// the same size that allows byte ranges, and send the same bytes from the middle of the file. Returns the ones that
/// pass and why the others were left out.
async fn find_mirrors(
    ctx: &JobContext,
    main: &Source,
    info: &ProbeInfo,
) -> Result<(Vec<Slot>, Vec<(String, MirrorIssue)>)> {
    // Two places no mirror can know in advance, read the way segments are read.
    let size = info.size.unwrap_or(0);
    let len = SAMPLE_BYTES.min(size);
    let offsets = [random() % (size - len + 1), random() % (size - len + 1)];
    let mut expected = Vec::new();
    let mut failed = None;
    for &offset in &offsets {
        match read_sample(ctx, main, offset, len, false).await {
            Ok(bytes) => expected.push((offset, bytes)),
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    let expected = match failed {
        None => expected,
        Some(Error::Stopped) => return Err(Error::Stopped),
        // Nothing to compare with: no mirror can be trusted for this download.
        Some(e) => {
            let issue = MirrorIssue::Unreachable(e.to_string());
            return Ok((
                Vec::new(),
                ctx.spec.mirrors.iter().take(MAX_MIRRORS).map(|m| (m.clone(), issue.clone())).collect(),
            ));
        }
    };
    let first = Url::parse(&ctx.spec.url).map_err(|e| Error::InvalidUrl(e.to_string()))?;
    let mut seen = std::collections::HashSet::from([info.final_url.to_string()]);
    let links: Vec<String> = ctx
        .spec
        .mirrors
        .iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && seen.insert(m.clone()))
        .take(MAX_MIRRORS)
        .collect();
    let checks = links.iter().map(|link| check_mirror(ctx, &first, link, info, &expected));
    let results = futures_util::future::join_all(checks).await;
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for (link, result) in links.into_iter().zip(results) {
        match result {
            Ok(source) => good.push(Slot::new(link, source)),
            Err(Some(issue)) => bad.push((link, issue)),
            Err(None) => return Err(Error::Stopped),
        }
    }
    Ok((good, bad))
}

/// One mirror's checks. `Err(None)`: the download was stopped meanwhile.
async fn check_mirror(
    ctx: &JobContext,
    first: &Url,
    link: &str,
    info: &ProbeInfo,
    expected: &[(u64, Vec<u8>)],
) -> std::result::Result<Source, Option<MirrorIssue>> {
    let unreachable =
        |e: Error| if matches!(e, Error::Stopped) { None } else { Some(MirrorIssue::Unreachable(e.to_string())) };
    let url = Url::parse(link)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https" | "ftp" | "ftps"))
        .ok_or(Some(MirrorIssue::BadLink))?;
    let (found, source) = if url.scheme().starts_with("ftp") {
        find_ftp_file(ctx, &url).await.map_err(unreachable)?
    } else {
        let start = setup_for(ctx, first, &url, &ctx.client, &ctx.settings.proxy).map_err(unreachable)?;
        let (found, client, url, headers) = find_file(ctx, url, start).await.map_err(unreachable)?;
        let headers = http::headers_for(&url, &found.final_url, &headers);
        let source = Source::Http { client, url: found.final_url.clone(), headers };
        (found, source)
    };
    if !found.ranges {
        return Err(Some(MirrorIssue::NoRanges));
    }
    if found.size != info.size {
        return Err(Some(MirrorIssue::OtherSize));
    }
    for (offset, bytes) in expected {
        let sample = read_sample(ctx, &source, *offset, bytes.len() as u64, false).await.map_err(unreachable)?;
        if sample != *bytes {
            return Err(Some(MirrorIssue::OtherContent));
        }
    }
    Ok(source)
}

/// `len` bytes of the file from `offset`, read from an open-ended byte range like a segment's (a mirror cannot tell
/// the check from a real read).
///
/// `closed`: ask for exactly those bytes instead (the main link, which is trusted, sends no more than needed).
async fn read_sample(ctx: &JobContext, source: &Source, offset: u64, len: u64, closed: bool) -> Result<Vec<u8>> {
    let read = async {
        let mut stream = if closed { source.open_span(offset, len).await? } else { source.open(offset, true).await? };
        let mut bytes = Vec::with_capacity(len as usize);
        while (bytes.len() as u64) < len {
            let chunk = tokio::time::timeout(ctx.settings.read_timeout, stream.next())
                .await
                .map_err(|_| Error::Network(format!("no data for {} s", ctx.settings.read_timeout.as_secs())))?
                .ok_or(Error::Incomplete)??;
            let want = (len - bytes.len() as u64).min(chunk.len() as u64) as usize;
            bytes.extend_from_slice(&chunk[..want]);
        }
        Ok(bytes)
    };
    tokio::select! {
        _ = ctx.cancel.cancelled() => Err(Error::Stopped),
        r = read => r,
    }
}

/// The first request, retried like a segment: a network blip or a rate limit at the start should not fail it.
async fn probe_with_retries(
    ctx: &JobContext,
    client: &reqwest::Client,
    url: &Url,
    headers: &HeaderMap,
) -> Result<Probed> {
    with_retries(ctx, || http::probe(client, url.clone(), headers)).await
}

/// An FTP link's file, asked with retries. FTP connects directly: a proxy set in Ferry for its host (or for all) is
/// never bypassed in silence, the download fails instead.
async fn find_ftp_file(ctx: &JobContext, url: &Url) -> Result<(ProbeInfo, Source)> {
    let rule = url.host_str().and_then(|h| rules::find(&ctx.settings.site_rules, h));
    let proxy = rule.and_then(|r| r.proxy.clone()).unwrap_or_else(|| ctx.general_proxy.clone());
    let host = url.host_str().unwrap_or_default();
    let from_environment =
        proxy == Proxy::System && crate::ftp::environment_proxy_applies(host, |k| std::env::var(k).ok());
    if matches!(proxy, Proxy::Manual { .. }) || from_environment {
        return Err(Error::ProxyUnsupported);
    }
    let target = Arc::new(crate::ftp::FtpTarget::new(url, ctx.settings.connect_timeout)?);
    let info = with_retries(ctx, || target.probe()).await?;
    Ok((info, Source::Ftp(target)))
}

/// Runs `attempt` until it succeeds, retrying what is worth it with backoff (a rate limit waits what it asks).
async fn with_retries<T, F, Fut>(ctx: &JobContext, mut run: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut attempt = 0u32;
    loop {
        let err = tokio::select! {
            _ = ctx.cancel.cancelled() => return Err(Error::Stopped),
            r = run() => match r {
                Ok(found) => return Ok(found),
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

enum Prepared {
    /// `target` is where the data is written (`target.part`), `dest` where the finished file goes: the same path,
    /// except when an existing file is to be overwritten.
    /// `spans`: what mirrors wrote in earlier sessions, from the resume file.
    Ready { target: PathBuf, dest: PathBuf, map: SegmentMap, resumed: bool, spans: Vec<MirrorSpan> },
    /// The file exists and the policy says skip.
    Exists(PathBuf),
}

/// Picks the target path and the segment map: a valid earlier state is continued, anything else starts fresh.
fn prepare_target(ctx: &JobContext, info: &ProbeInfo, resumable: bool, connections: usize) -> Result<Prepared> {
    let fresh = || {
        if resumable && ctx.in_order() {
            // One range from the front; connections cut their chunks off it.
            SegmentMap::split(info.size.unwrap_or(0), 1, 1)
        } else if resumable {
            SegmentMap::split(info.size.unwrap_or(0), connections, ctx.settings.min_split)
        } else {
            SegmentMap::single(info.size)
        }
    };
    let name = naming::sanitize(
        &ctx.spec
            .filename
            .clone()
            .or_else(|| info.filename.clone())
            .or_else(|| naming::from_url(&info.final_url))
            .unwrap_or_else(|| naming::FALLBACK_NAME.to_string()),
    );
    let overwrite = ctx.settings.on_exists == ExistsPolicy::Overwrite;
    if let Some(target) = ctx.spec.resume_path.clone() {
        let dir = target.parent().map(PathBuf::from).unwrap_or_default();
        let dest = if overwrite { dir.join(&name) } else { target.clone() };
        let saved = resumable
            .then(|| state::load(&state::state_path(&target)))
            .flatten()
            .filter(|s| s.matches(info.size, info.etag.as_deref(), info.last_modified.as_deref()))
            .filter(|_| state::part_path(&target).exists());
        if let Some(saved) = saved {
            let mut map = SegmentMap::from_segments(saved.segments);
            if ctx.in_order() {
                map.make_sequential(ctx.chunk());
            }
            return Ok(Prepared::Ready { target, dest, map, resumed: true, spans: saved.mirror_spans });
        }
        // A replacement link must not cost the user what was already downloaded.
        if ctx.same_file && has_progress(&target) {
            return Err(if resumable {
                Error::LinkMismatch("leads to a different file")
            } else {
                Error::LinkMismatch("does not allow continuing the download")
            });
        }
        // The remote file changed or nothing usable was kept: start over under the same name.
        let _ = std::fs::remove_file(state::state_path(&target));
        let _ = std::fs::remove_file(state::part_path(&target));
        std::fs::create_dir_all(&dir)?;
        return Ok(Prepared::Ready { target, dest, map: fresh(), resumed: false, spans: Vec::new() });
    }
    let dir = ctx.spec.dirs.dir_for(&name);
    std::fs::create_dir_all(&dir)?;
    let taken = dir.join(&name);
    if ctx.settings.on_exists == ExistsPolicy::Skip && taken.exists() {
        return Ok(Prepared::Exists(taken));
    }
    // Always written under a free name of its own, so two downloads of the same file never share a `.part`.
    let target = reserve(&dir, &name)?;
    let dest = if overwrite { taken } else { target.clone() };
    Ok(Prepared::Ready { target, dest, map: fresh(), resumed: false, spans: Vec::new() })
}

/// Picks a free name and creates its `.part` file, so a download starting at the same moment picks another one.
fn reserve(dir: &std::path::Path, name: &str) -> Result<PathBuf> {
    loop {
        let candidate = naming::unique_path(dir, name);
        match OpenOptions::new().write(true).create_new(true).open(state::part_path(&candidate)) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

/// One connection: works on a free segment, then keeps stealing halves of the largest remaining one.
async fn worker(ctx: Arc<JobContext>, shared: Arc<Shared>, stop: CancellationToken) -> Result<()> {
    let meter = ConnectionMeter::open(&shared);
    loop {
        let index = {
            let mut map = shared.map.lock().unwrap();
            let first = if ctx.in_order() { map.claim_front(ctx.chunk()) } else { map.claim_idle() };
            let next = first.or_else(|| if shared.ranged { map.steal(ctx.settings.min_split) } else { None });
            match next {
                Some(i) => i,
                None => {
                    shared.alive.fetch_sub(1, Ordering::SeqCst);
                    return Ok(());
                }
            }
        };
        shared.active.fetch_add(1, Ordering::Relaxed);
        let result = fetch_segment(&ctx, &shared, index, &stop, &meter).await;
        shared.active.fetch_sub(1, Ordering::Relaxed);
        shared.map.lock().unwrap().release(index);
        match result? {
            Fetch::Done if try_leave(&ctx, &shared) => return Ok(()),
            Fetch::Done => {}
            // The segment stays unfinished and idle; the remaining connections pick it up.
            Fetch::Retired => return Ok(()),
        }
    }
}

/// Remembers that the server does not want more connections than are running now, for this download and for the
/// next ones from the same server.
fn limit_to_alive(ctx: &JobContext, shared: &Shared) {
    let alive = shared.alive.load(Ordering::SeqCst).max(1);
    shared.cap.fetch_min(alive, Ordering::SeqCst);
    ctx.host_limits.learn(&shared.host, alive);
}

/// Leaves the download when it has more connections than asked for (the count was lowered while it ran).
fn try_leave(ctx: &JobContext, shared: &Shared) -> bool {
    let target = ctx.target.load(Ordering::SeqCst).max(1);
    shared.alive.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n > target).then(|| n - 1)).is_ok()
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
async fn fetch_segment(
    ctx: &JobContext,
    shared: &Shared,
    index: usize,
    stop: &CancellationToken,
    meter: &ConnectionMeter<'_>,
) -> Result<Fetch> {
    let mut attempt = 0u32;
    let mut rate_limit_waits = 0u32;
    loop {
        let before = shared.map.lock().unwrap().get(index).pos;
        let err = match fetch_once(ctx, shared, index, stop, meter).await {
            Ok(Read::Done) => return Ok(Fetch::Done),
            // A fresh connection, at once: it may reach a faster server or path.
            Ok(Read::Reconnect) => continue,
            // Already counted out by `try_leave`.
            Ok(Read::Left) => return Ok(Fetch::Retired),
            Err(e) => e,
        };
        if matches!(err, Error::Stopped) {
            return Err(err);
        }
        if err.is_busy() && try_retire(shared) {
            limit_to_alive(ctx, shared);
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
            return if try_retire(shared) {
                limit_to_alive(ctx, shared);
                Ok(Fetch::Retired)
            } else {
                Err(err)
            };
        }
        attempt += 1;
        let delay = ctx.settings.retry_base.saturating_mul(1 << (attempt - 1).min(16)).min(MAX_BACKOFF);
        tokio::select! {
            _ = stop.cancelled() => return Err(Error::Stopped),
            _ = tokio::time::sleep(delay) => {}
        }
        if !shared.ranged && !is_live(ctx, shared) {
            // Without ranges the server can only start over. A broadcast goes on instead: the new connection's data
            // is what is on air now, recorded after what arrived before.
            shared.map.lock().unwrap().rewind(index);
        }
    }
}

enum Read {
    Done,
    /// Stopped early because the download has more connections than asked for.
    Left,
    /// Stopped to open a new connection: this one fell far behind the others.
    Reconnect,
}

/// Reads the segment from the source with the fewest connections. A mirror that fails is counted, and dropped after
/// [`MIRROR_FAILURES`] in a row or at once when it answers that it cannot serve the file; the connection then goes on
/// from another source at once. Errors of the main link are the caller's to handle.
async fn fetch_once(
    ctx: &JobContext,
    shared: &Shared,
    index: usize,
    stop: &CancellationToken,
    meter: &ConnectionMeter<'_>,
) -> Result<Read> {
    let picked = pick_source(shared);
    let slot = &shared.sources[picked];
    shared.reading.lock().unwrap().insert(index, picked);
    let result = {
        let _reading = Reading::start(slot);
        read_from(ctx, shared, index, stop, meter, picked).await
    };
    shared.reading.lock().unwrap().remove(&index);
    if picked == 0 {
        return result;
    }
    match result {
        Ok(read) => {
            slot.failures.store(0, Ordering::SeqCst);
            Ok(read)
        }
        // The disk, not the mirror: the download's own error.
        Err(e @ (Error::Stopped | Error::Io(_))) => Err(e),
        Err(e) => {
            // A short break (network, rate limit, busy server) is counted; any other answer means it cannot serve the
            // file.
            let fatal = !(matches!(e, Error::Network(_) | Error::Incomplete) || e.is_busy() || e.is_retryable());
            let failures = slot.failures.fetch_add(1, Ordering::SeqCst) + 1;
            if (fatal || failures >= MIRROR_FAILURES) && !slot.dropped.swap(true, Ordering::SeqCst) {
                let used = shared.sources.iter().skip(1).filter(|s| !s.dropped.load(Ordering::SeqCst)).count();
                let dropped = {
                    let mut list = shared.dropped.lock().unwrap();
                    list.push((slot.link.clone(), MirrorIssue::Failed(e.to_string())));
                    list.clone()
                };
                let hosts = shared.sources.iter().map(|s| s.source.host()).collect();
                let _ = ctx.events.try_send(Event::Mirrors { id: ctx.id, hosts, used, dropped });
            }
            Ok(Read::Reconnect)
        }
    }
}

/// Remembers that `mirror` wrote `start..end`, joined to its last span when it goes on from there.
fn note_mirror_bytes(shared: &Shared, start: u64, end: u64, mirror: &str) {
    let mut spans = shared.from_mirrors.lock().unwrap();
    if let Some(last) = spans.iter_mut().rev().find(|m| m.end == start && m.mirror == mirror) {
        last.end = end;
    } else {
        spans.push(MirrorSpan { start, end, mirror: mirror.to_string() });
    }
}

/// The source with the fewest connections reading from it, the main link when tied; dropped mirrors never.
fn pick_source(shared: &Shared) -> usize {
    shared
        .sources
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.dropped.load(Ordering::SeqCst))
        .min_by_key(|(i, s)| (s.active.load(Ordering::SeqCst), *i))
        .map_or(0, |(i, _)| i)
}

async fn read_from(
    ctx: &JobContext,
    shared: &Shared,
    index: usize,
    stop: &CancellationToken,
    meter: &ConnectionMeter<'_>,
    slot: usize,
) -> Result<Read> {
    let source = &shared.sources[slot].source;
    let seg = shared.map.lock().unwrap().get(index);
    if seg.is_done() {
        return Ok(Read::Done);
    }
    let mut stream = tokio::select! {
        _ = stop.cancelled() => return Err(Error::Stopped),
        r = source.open(seg.pos, shared.ranged) => r?,
    };
    // A mark set while this connection waited for its answer is about the old one.
    meter.should_reconnect();
    // Only a resumable download can pick up where a quiet connection stopped; others keep waiting for it.
    let stall = if shared.ranged { ctx.settings.stall_timeout } else { ctx.settings.read_timeout };
    loop {
        let next = tokio::select! {
            biased;
            _ = stop.cancelled() => return Err(Error::Stopped),
            n = tokio::time::timeout(stall, stream.next()) => match n {
                Ok(n) => n,
                Err(_) => return Err(Error::Network(format!("no data for {} s", stall.as_secs()))),
            },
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
                    crate::fsx::write_all_at(&shared.file, &data[..allowed], s.pos)?;
                    if slot > 0 {
                        note_mirror_bytes(shared, s.pos, s.pos + allowed as u64, &shared.sources[slot].link);
                    }
                    map.advance(index, allowed as u64);
                    meter.add(allowed as u64);
                    data = &data[allowed..];
                }
                if !map.get(index).is_done() {
                    break false;
                }
                // The rest of the stream is the next segment's data: keep it if nobody works on that one.
                let extended = if ctx.in_order() {
                    map.extend_into_next_chunk(index, ctx.chunk())
                } else {
                    map.extend_into_next(index)
                };
                if !extended {
                    break true;
                }
                if data.is_empty() {
                    break false;
                }
            }
        };
        if done {
            return Ok(Read::Done);
        }
        if try_leave(ctx, shared) {
            return Ok(Read::Left);
        }
        if meter.should_reconnect() {
            return Ok(Read::Reconnect);
        }
    }
    let mut map = shared.map.lock().unwrap();
    let s = map.get(index);
    if s.end == u64::MAX {
        map.close_open_end(index);
        return Ok(Read::Done);
    }
    if s.is_done() { Ok(Read::Done) } else { Err(Error::Incomplete) }
}

fn emit_progress(ctx: &JobContext, shared: &Shared, info: &ProbeInfo, meter: &mut SpeedMeter) {
    let (downloaded, complete, segments) = {
        let map = shared.map.lock().unwrap();
        (map.downloaded(), map.is_complete(), meter.segments(&map, &shared.reading.lock().unwrap()))
    };
    let size = info.size.or(complete.then_some(downloaded));
    let _ = ctx.events.try_send(Event::Progress {
        id: ctx.id,
        downloaded,
        size,
        speed: meter.update(downloaded),
        connections: shared.active.load(Ordering::Relaxed),
        segments,
    });
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| naming::FALLBACK_NAME.into())
}

/// Smoothed bytes per second for the download, and plain bytes per second for each segment.
struct SpeedMeter {
    last_bytes: u64,
    last_time: Instant,
    speed: f64,
    primed: bool,
    segment_pos: Vec<u64>,
    segment_time: Instant,
}

impl SpeedMeter {
    fn new(map: &SegmentMap) -> Self {
        let now = Instant::now();
        Self {
            last_bytes: map.downloaded(),
            last_time: now,
            speed: 0.0,
            primed: false,
            segment_pos: map.segments().iter().map(|s| s.pos).collect(),
            segment_time: now,
        }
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

    /// The segments with their speed since the previous call (stealing appends segments, so indexes stay put).
    fn segments(&mut self, map: &SegmentMap, reading: &std::collections::HashMap<usize, usize>) -> Vec<SegmentView> {
        let now = Instant::now();
        let dt = now.duration_since(self.segment_time).as_secs_f64().max(0.001);
        self.segment_time = now;
        let views = map
            .segments()
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let before = self.segment_pos.get(i).copied().unwrap_or(s.start);
                SegmentView {
                    start: s.start,
                    end: s.end,
                    pos: s.pos,
                    busy: map.is_busy(i),
                    speed: (s.pos.saturating_sub(before) as f64 / dt) as u64,
                    source: reading.get(&i).map_or(0, |&n| n as u16),
                }
            })
            .collect();
        self.segment_pos = map.segments().iter().map(|s| s.pos).collect();
        views
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segments::Segment;

    #[test]
    fn mirror_spans_are_fetched_again() {
        let done = |a, b| Segment { start: a, end: b, pos: b };
        let span = |start, end| MirrorSpan { start, end, mirror: "m".into() };
        assert_eq!(refetch(100, &[]), [done(0, 100)]);
        assert_eq!(
            refetch(100, &[span(60, 80), span(10, 20), span(20, 30), span(25, 40)]),
            [done(0, 10), Segment::new(10, 40), done(40, 60), Segment::new(60, 80), done(80, 100)]
        );
        assert_eq!(refetch(50, &[span(0, 50)]), [Segment::new(0, 50)]);
    }
}
