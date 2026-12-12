//! The engine: a queue of downloads run on its own thread, driven by commands, reporting through events.
//!
//! The UI never touches the network: it sends [`Command`]s and reads [`Event`]s from two channels, which works from
//! any thread or main loop (GTK, a CLI, tests).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use reqwest::Client;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::category::DestDirs;
use crate::checksum::Checksum;
use crate::download::{self, JobContext, JobNote, Outcome};
use crate::error::{Error, ErrorKind, Result};
use crate::health::HostLimits;
use crate::http;
use crate::limiter::RateLimiter;
use crate::rules::{self, SiteRule};
use crate::segments::SegmentView;
use crate::state;
use crate::video::VideoRequest;

pub type DownloadId = u64;

/// A queue of downloads. The main queue always exists and always runs; others start and stop on the user's word or
/// on their schedule ([`crate::schedule`]).
pub type QueueId = u32;
pub const MAIN_QUEUE: QueueId = 0;

/// How many downloads of one queue may run at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueConfig {
    pub id: QueueId,
    /// 0: only the overall limit ([`Settings::max_active`]) applies.
    pub max_active: usize,
}

/// How the engine reaches the internet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Proxy {
    /// Direct connections, even when the environment names a proxy.
    None,
    /// The proxy from the environment (`http_proxy`, `https_proxy`, `all_proxy`, `no_proxy`), if any.
    #[default]
    System,
    Manual {
        kind: ProxyKind,
        host: String,
        port: u16,
        username: Option<String>,
        password: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProxyKind {
    #[default]
    Http,
    Socks5,
}

/// What a new download does when its file name is already taken in the target folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExistsPolicy {
    /// Saves as `name (1).ext`.
    #[default]
    Rename,
    /// Replaces the existing file once the download is complete.
    Overwrite,
    /// Does not download; the download ends as [`Status::Skipped`].
    Skip,
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// Connections per download (servers that support ranges).
    pub connections: usize,
    /// Downloads running at the same time; the rest wait in the queue.
    pub max_active: usize,
    /// Bytes per second for all downloads together, 0 = unlimited.
    pub global_rate: u64,
    /// A segment is only split when at least twice this many bytes are left.
    pub min_split: u64,
    /// Retries per segment without progress before the download fails.
    pub max_retries: u32,
    /// First retry delay; doubles each time, capped at 30 s.
    pub retry_base: Duration,
    pub user_agent: String,
    pub progress_interval: Duration,
    pub proxy: Proxy,
    pub connect_timeout: Duration,
    /// Longest wait for the next bytes of a response before the connection counts as broken.
    pub read_timeout: Duration,
    /// A connection of a resumable download that sends nothing for this long is opened again where it stopped,
    /// without waiting for `read_timeout`.
    pub stall_timeout: Duration,
    /// How often the speeds of a download's connections are compared; one far slower than the others is replaced.
    pub slow_window: Duration,
    pub on_exists: ExistsPolicy,
    /// yt-dlp for videos; `None` looks for `yt-dlp` on the PATH.
    pub ytdlp: Option<PathBuf>,
    /// ffmpeg, which yt-dlp needs to join video and sound and to convert to MP3. Without it, videos come as the
    /// best single file the site offers.
    pub ffmpeg: Option<PathBuf>,
    /// Deno, the JavaScript runtime yt-dlp needs for all of YouTube's formats. Without it, YouTube may offer fewer
    /// formats (often not the highest quality).
    pub deno: Option<PathBuf>,
    /// Per-site browser identity, headers, connections and proxy ([`crate::rules`]).
    pub site_rules: Vec<SiteRule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            connections: 8,
            max_active: 3,
            global_rate: 0,
            min_split: 1 << 20,
            max_retries: 10,
            retry_base: Duration::from_secs(1),
            user_agent: format!("Ferry/{} (+https://github.com/codesxlab/ferry)", env!("CARGO_PKG_VERSION")),
            progress_interval: Duration::from_millis(500),
            proxy: Proxy::System,
            connect_timeout: Duration::from_secs(20),
            read_timeout: Duration::from_secs(30),
            stall_timeout: Duration::from_secs(8),
            slow_window: Duration::from_secs(5),
            on_exists: ExistsPolicy::Rename,
            ytdlp: None,
            ffmpeg: None,
            deno: None,
            site_rules: Vec::new(),
        }
    }
}

/// What to download and where.
#[derive(Clone, Debug, Default)]
pub struct DownloadSpec {
    pub url: String,
    /// Overrides the name from the server or the URL.
    pub filename: Option<String>,
    pub dirs: DestDirs,
    /// Overrides [`Settings::connections`].
    pub connections: Option<usize>,
    /// Bytes per second for this download, 0 = unlimited.
    pub rate: u64,
    /// Extra request headers (cookies, referer) passed on from the browser.
    pub headers: Vec<(String, String)>,
    /// The target path chosen in an earlier session; continues from its `.part`/`.ferry` files when they still match.
    pub resume_path: Option<PathBuf>,
    /// The finished file must match this, or the download fails as [`ErrorKind::Corrupt`].
    pub checksum: Option<Checksum>,
    /// The queue it waits in; unknown queues count as the main one.
    pub queue: QueueId,
    /// A video page to fetch with yt-dlp instead of a file to download directly.
    pub video: Option<VideoRequest>,
    /// Fetch the file from the front in order, so it can be watched or listened to while it downloads.
    pub sequential: bool,
    /// Other links to the same file. A mirror gets segments only once it reports the same size, allows byte ranges and
    /// sends the same bytes as the main link where they are compared; one that fails later is dropped and the others
    /// go on. Only for files of a known size that can be continued.
    pub mirrors: Vec<String>,
}

/// Why a mirror is not used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MirrorIssue {
    /// Not an http, https, ftp or ftps link.
    BadLink,
    /// It could not be reached; the message says why.
    Unreachable(String),
    /// Its server does not send parts of a file.
    NoRanges,
    /// It reports another size than the main link.
    OtherSize,
    /// Its bytes differ from the main link's.
    OtherContent,
    /// It worked at first and then kept failing; the message says why.
    Failed(String),
}

#[derive(Debug)]
// Commands are rare (user actions), so the size of `Add` does not matter; boxing would only add noise.
#[allow(clippy::large_enum_variant)]
pub enum Command {
    Add {
        id: DownloadId,
        spec: DownloadSpec,
        paused: bool,
    },
    Pause(DownloadId),
    Resume(DownloadId),
    /// Stops the download and deletes its partial files. A finished file is never deleted.
    Cancel(DownloadId),
    /// Ends a running download whose size the server does not tell (a live stream such as internet radio) and keeps
    /// what arrived as the finished file. Ignored for downloads of a known size, videos and while nothing has arrived.
    Keep(DownloadId),
    SetRate {
        id: DownloadId,
        rate: u64,
    },
    SetGlobalRate(u64),
    SetMaxActive(usize),
    SetConnections(usize),
    /// Changes the connections of one download, also while it runs: extra connections start at once, surplus ones
    /// leave after their current chunk and hand their unfinished part to the others.
    SetDownloadConnections {
        id: DownloadId,
        connections: usize,
    },
    /// Gives a download a new link to the same file, for one whose link expired. A stopped or failed download is
    /// queued again; a running one restarts its connections on the new link. The next run continues the partial
    /// file only if the new link serves the same file (same size, and the same ETag or Last-Modified when the server
    /// sends them); otherwise it fails as [`ErrorKind::LinkMismatch`] and keeps what was downloaded (resuming keeps
    /// failing that way; only [`Command::Restart`] starts the new file over). Ignored for
    /// finished downloads, video pages and links that are not http(s).
    SetUrl {
        id: DownloadId,
        url: String,
    },
    /// Sets or clears the checksum an unfinished download is checked against when it finishes. A running download
    /// uses it too, as long as it has not reached the check yet.
    SetChecksum {
        id: DownloadId,
        checksum: Option<Checksum>,
    },
    /// Fetches a download in order from the front (or back to the fastest order), also while it runs.
    SetSequential {
        id: DownloadId,
        on: bool,
    },
    /// Starts a download over from the first byte. A completed file is kept; the new copy gets a free name.
    Restart(DownloadId),
    /// Replaces the queues other than the main one (the main queue's limit may be set too). Downloads in a queue that
    /// is gone move to the main queue.
    SetQueues(Vec<QueueConfig>),
    /// Starts or stops a queue. A stopped queue's running downloads go back to waiting, keeping their progress.
    SetQueueRunning {
        queue: QueueId,
        running: bool,
    },
    MoveToQueue {
        id: DownloadId,
        queue: QueueId,
    },
    /// Moves a download in the waiting order: before `before`, or to the end.
    Reorder {
        id: DownloadId,
        before: Option<DownloadId>,
    },
    /// Replaces all settings; the HTTP client is rebuilt for proxy and timeout changes.
    UpdateSettings(Box<Settings>),
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Queued,
    Downloading,
    /// All data is in; the file is being checked against its checksum.
    Verifying,
    Paused,
    Completed {
        path: PathBuf,
        size: u64,
        /// The checksum the file was checked against and matched; `None` when it was not checked.
        verified: Option<Checksum>,
        /// A live broadcast broke off and could not be reached again: the file is what was recorded until then.
        cut_short: bool,
    },
    Failed {
        kind: ErrorKind,
        /// The HTTP status, when the server's answer is why it failed.
        code: Option<u16>,
        /// Technical detail, in English.
        message: String,
    },
    Cancelled,
    /// Not downloaded because the file already existed ([`ExistsPolicy::Skip`]).
    Skipped {
        path: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The file name and size are known.
    Resolved {
        id: DownloadId,
        path: PathBuf,
        size: Option<u64>,
        resumable: bool,
        /// The server the data comes from (after redirects).
        host: String,
    },
    Progress {
        id: DownloadId,
        downloaded: u64,
        size: Option<u64>,
        speed: u64,
        connections: usize,
        segments: Vec<SegmentView>,
    },
    Status {
        id: DownloadId,
        status: Status,
    },
    /// Which mirrors a download uses: sent when they were checked and each time one is dropped.
    Mirrors {
        id: DownloadId,
        /// The servers of the main link and of each mirror that passed the checks, in the order of
        /// [`crate::segments::SegmentView::source`].
        hosts: Vec<String>,
        /// Mirrors in use besides the main link.
        used: usize,
        /// The mirrors left out (as given), and why.
        dropped: Vec<(String, MirrorIssue)>,
    },
    /// A running queue has nothing left to wait for or to download. Sent once each time it empties.
    QueueDone {
        queue: QueueId,
    },
}

/// Owns the engine thread. Dropping it shuts the engine down; running downloads save their state first.
pub struct EngineHandle {
    commands: async_channel::Sender<Command>,
    events: async_channel::Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl EngineHandle {
    pub fn start(settings: Settings) -> Result<Self> {
        let client = http::client(&settings)?;
        let (commands, command_rx) = async_channel::unbounded();
        let (event_tx, events) = async_channel::unbounded();
        let thread = std::thread::Builder::new()
            .name("ferry-engine".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("ferry-io")
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                runtime.block_on(Actor::new(settings, client, command_rx, event_tx).run());
            })
            .map_err(Error::Io)?;
        Ok(Self { commands, events, thread: Some(thread) })
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.try_send(command);
    }

    /// The event stream. Every clone shares the same queue (each event goes to one receiver).
    pub fn events(&self) -> async_channel::Receiver<Event> {
        self.events.clone()
    }

    /// Stops all downloads (their state is saved, so they continue next time) and waits for the engine thread.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let _ = self.commands.try_send(Command::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug)]
enum StopReason {
    Pause,
    Cancel,
    Restart,
    Shutdown,
    /// Its queue stopped: back to waiting.
    QueueStop,
    /// It got a new link: back to waiting, to start again on it.
    Relink,
}

struct Entry {
    spec: DownloadSpec,
    phase: Phase,
    cancel: Option<CancellationToken>,
    stop_reason: Option<StopReason>,
    limiter: Arc<RateLimiter>,
    path: Option<PathBuf>,
    /// Connections the running job should have; shared with it.
    target: Arc<AtomicUsize>,
    /// The link was replaced: the next run may only continue the same file, never silently start over.
    relinked: bool,
    /// Download in order; shared with the running job.
    sequential: Arc<AtomicBool>,
    /// The user asked to end the running job and keep what arrived; a new one for each run.
    keep: Arc<AtomicBool>,
    /// What the finished file is checked against; shared with the running job, so it can still change.
    checksum: Arc<std::sync::Mutex<Option<Checksum>>>,
}

#[derive(Clone, Copy, Debug)]
struct QueueState {
    max_active: usize,
    running: bool,
    /// Started something since it last emptied, so emptying is worth an event.
    had_work: bool,
}

impl QueueState {
    fn new(max_active: usize, running: bool) -> Self {
        Self { max_active, running, had_work: false }
    }
}

struct Actor {
    settings: Settings,
    queues: HashMap<QueueId, QueueState>,
    client: Client,
    /// Clients for the proxies site rules name, made when first needed.
    rule_clients: HashMap<Proxy, Client>,
    host_limits: Arc<HostLimits>,
    global: Arc<RateLimiter>,
    entries: HashMap<DownloadId, Entry>,
    order: Vec<DownloadId>,
    commands: async_channel::Receiver<Command>,
    events: async_channel::Sender<Event>,
    notes_tx: mpsc::UnboundedSender<(DownloadId, JobNote)>,
    notes_rx: mpsc::UnboundedReceiver<(DownloadId, JobNote)>,
}

impl Actor {
    fn new(
        settings: Settings,
        client: Client,
        commands: async_channel::Receiver<Command>,
        events: async_channel::Sender<Event>,
    ) -> Self {
        let (notes_tx, notes_rx) = mpsc::unbounded_channel();
        Self {
            global: Arc::new(RateLimiter::new(settings.global_rate)),
            settings,
            queues: HashMap::from([(MAIN_QUEUE, QueueState::new(0, true))]),
            client,
            rule_clients: HashMap::new(),
            host_limits: Arc::new(HostLimits::default()),
            entries: HashMap::new(),
            order: Vec::new(),
            commands,
            events,
            notes_tx,
            notes_rx,
        }
    }

    async fn run(mut self) {
        loop {
            tokio::select! {
                command = self.commands.recv() => match command {
                    Ok(Command::Shutdown) | Err(_) => break,
                    Ok(c) => self.handle(c),
                },
                Some((id, note)) = self.notes_rx.recv() => self.on_note(id, note),
            }
            self.schedule();
        }
        self.shutdown().await;
    }

    fn emit(&self, id: DownloadId, status: Status) {
        let _ = self.events.try_send(Event::Status { id, status });
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Add { id, spec, paused } => {
                if self.entries.contains_key(&id) {
                    return;
                }
                let phase = if paused { Phase::Paused } else { Phase::Queued };
                let connections = spec.connections.unwrap_or_else(|| self.default_connections(&spec.url)).clamp(1, 32);
                let entry = Entry {
                    target: Arc::new(AtomicUsize::new(connections)),
                    limiter: Arc::new(RateLimiter::new(spec.rate)),
                    path: spec.resume_path.clone(),
                    sequential: Arc::new(AtomicBool::new(spec.sequential)),
                    keep: Arc::new(AtomicBool::new(false)),
                    checksum: Arc::new(std::sync::Mutex::new(spec.checksum.clone())),
                    spec,
                    phase,
                    cancel: None,
                    stop_reason: None,
                    relinked: false,
                };
                self.entries.insert(id, entry);
                self.order.push(id);
                self.emit(id, if paused { Status::Paused } else { Status::Queued });
            }
            Command::Pause(id) => self.stop_or(id, StopReason::Pause, |a, id| {
                if let Some(e) = a.entries.get_mut(&id).filter(|e| e.phase == Phase::Queued) {
                    e.phase = Phase::Paused;
                    a.emit(id, Status::Paused);
                }
            }),
            Command::Resume(id) => {
                if let Some(e) = self.entries.get_mut(&id).filter(|e| matches!(e.phase, Phase::Paused | Phase::Failed))
                {
                    e.phase = Phase::Queued;
                    self.emit(id, Status::Queued);
                }
            }
            Command::Cancel(id) => self.stop_or(id, StopReason::Cancel, |a, id| a.finish_cancel(id)),
            Command::Keep(id) => {
                if let Some(e) = self.entries.get(&id).filter(|e| e.phase == Phase::Running && e.spec.video.is_none()) {
                    e.keep.store(true, Ordering::SeqCst);
                }
            }
            Command::SetRate { id, rate } => {
                if let Some(e) = self.entries.get_mut(&id) {
                    e.spec.rate = rate;
                    e.limiter.set_rate(rate);
                }
            }
            Command::SetGlobalRate(rate) => {
                self.settings.global_rate = rate;
                self.global.set_rate(rate);
            }
            Command::SetMaxActive(n) => self.settings.max_active = n.max(1),
            Command::SetConnections(n) => self.set_default_connections(n),
            Command::SetDownloadConnections { id, connections } => {
                if let Some(e) = self.entries.get_mut(&id) {
                    let n = connections.clamp(1, 32);
                    e.spec.connections = Some(n);
                    e.target.store(n, Ordering::SeqCst);
                }
            }
            Command::SetUrl { id, url } => self.set_url(id, url),
            Command::SetChecksum { id, checksum } => {
                // Videos come through yt-dlp and are never checked.
                if let Some(e) = self.entries.get_mut(&id).filter(|e| e.phase != Phase::Done && e.spec.video.is_none())
                {
                    *e.checksum.lock().unwrap() = checksum.clone();
                    e.spec.checksum = checksum;
                }
            }
            Command::SetSequential { id, on } => {
                if let Some(e) = self.entries.get_mut(&id) {
                    e.spec.sequential = on;
                    e.sequential.store(on, Ordering::SeqCst);
                }
            }
            Command::Restart(id) => self.stop_or(id, StopReason::Restart, |a, id| a.restart(id)),
            Command::SetQueues(configs) => self.set_queues(configs),
            Command::SetQueueRunning { queue, running } => self.set_queue_running(queue, running),
            Command::MoveToQueue { id, queue } => {
                let queue = if self.queues.contains_key(&queue) { queue } else { MAIN_QUEUE };
                let Some(e) = self.entries.get_mut(&id) else { return };
                e.spec.queue = queue;
                if e.phase == Phase::Running && !self.queues[&queue].running {
                    self.stop_or(id, StopReason::QueueStop, |_, _| {});
                }
            }
            Command::Reorder { id, before } => {
                if before == Some(id) || !self.entries.contains_key(&id) {
                    return;
                }
                self.order.retain(|&x| x != id);
                let at = before.and_then(|b| self.order.iter().position(|&x| x == b)).unwrap_or(self.order.len());
                self.order.insert(at, id);
            }
            Command::UpdateSettings(settings) => self.update_settings(*settings),
            Command::Shutdown => {}
        }
    }

    /// Stops a running download for `reason`, or applies `otherwise` when it is not running.
    fn stop_or(&mut self, id: DownloadId, reason: StopReason, otherwise: impl FnOnce(&mut Self, DownloadId)) {
        match self.entries.get_mut(&id) {
            Some(e) if e.phase == Phase::Running => {
                e.stop_reason = Some(reason);
                if let Some(c) = &e.cancel {
                    c.cancel();
                }
            }
            Some(_) => otherwise(self, id),
            None => {}
        }
    }

    /// The queue a download counts in: its own, or the main queue when that one is gone.
    fn queue_of(&self, e: &Entry) -> QueueId {
        if self.queues.contains_key(&e.spec.queue) { e.spec.queue } else { MAIN_QUEUE }
    }

    fn set_queues(&mut self, configs: Vec<QueueConfig>) {
        let mut queues = HashMap::new();
        let main = self.queues[&MAIN_QUEUE];
        queues.insert(MAIN_QUEUE, main);
        for c in configs {
            let old = self.queues.get(&c.id).copied();
            let state = old.unwrap_or(QueueState::new(c.max_active, false));
            queues.insert(c.id, QueueState { max_active: c.max_active, ..state });
        }
        self.queues = queues;
        // The main queue always runs; downloads of a removed queue are now in it.
        if let Some(q) = self.queues.get_mut(&MAIN_QUEUE) {
            q.running = true;
        }
    }

    fn set_queue_running(&mut self, queue: QueueId, running: bool) {
        let Some(q) = self.queues.get_mut(&queue) else { return };
        if queue == MAIN_QUEUE && !running {
            return;
        }
        q.running = running;
        if running {
            return;
        }
        let stopping: Vec<DownloadId> = self
            .entries
            .iter()
            .filter(|(_, e)| e.phase == Phase::Running && self.queue_of(e) == queue)
            .map(|(&id, _)| id)
            .collect();
        for id in stopping {
            self.stop_or(id, StopReason::QueueStop, |_, _| {});
        }
    }

    /// Connections for a download without a count of its own: its site rule's, else the general setting.
    fn default_connections(&self, url: &str) -> usize {
        rules::find_for_url(&self.settings.site_rules, url)
            .and_then(|r| r.connections)
            .unwrap_or(self.settings.connections)
            .clamp(1, 32)
    }

    /// Downloads without their own connection count follow the default (or their site rule).
    fn set_default_connections(&mut self, n: usize) {
        self.settings.connections = n.clamp(1, 32);
        for e in self.entries.values().filter(|e| e.spec.connections.is_none()) {
            e.target.store(self.default_connections(&e.spec.url), Ordering::SeqCst);
        }
    }

    /// The client and settings for a download under `rule`: its own proxy when it names one. An unusable proxy is
    /// an error, so the download never reaches the site another way.
    fn client_for(&mut self, rule: Option<&SiteRule>) -> Result<(Client, Settings)> {
        let Some(proxy) = rule.and_then(|r| r.proxy.clone()).filter(|p| *p != self.settings.proxy) else {
            return Ok((self.client.clone(), self.settings.clone()));
        };
        let settings = Settings { proxy: proxy.clone(), ..self.settings.clone() };
        if let Some(client) = self.rule_clients.get(&proxy) {
            return Ok((client.clone(), settings));
        }
        let client = http::client(&settings)?;
        self.rule_clients.insert(proxy, client.clone());
        Ok((client, settings))
    }

    fn update_settings(&mut self, settings: Settings) {
        self.rule_clients.clear();
        match http::client(&settings) {
            Ok(client) => self.client = client,
            // Keep the old client: a bad proxy setting should not stop the engine.
            Err(e) => eprintln!("ferry: keeping the previous HTTP client: {e}"),
        }
        self.global.set_rate(settings.global_rate);
        let connections = settings.connections;
        self.settings = Settings { max_active: settings.max_active.max(1), ..settings };
        self.set_default_connections(connections);
    }

    fn set_url(&mut self, id: DownloadId, url: String) {
        let Some(link) = crate::http::parse_link(&url) else { return };
        let Some(e) = self.entries.get_mut(&id) else { return };
        if e.phase == Phase::Done || e.spec.video.is_some() {
            return;
        }
        // Browser cookies and logins belong to the old link's site: never hand them to another one.
        crate::http::keep_credentials_for(&e.spec.url, &link.url, &mut e.spec.headers);
        e.spec.url = link.url;
        e.relinked = true;
        match e.phase {
            Phase::Running => self.stop_or(id, StopReason::Relink, |_, _| {}),
            Phase::Paused | Phase::Failed => {
                e.phase = Phase::Queued;
                self.emit(id, Status::Queued);
            }
            Phase::Queued | Phase::Done => {}
        }
    }

    /// Throws away the partial data of a download that is not running and queues it again.
    fn restart(&mut self, id: DownloadId) {
        let Some(e) = self.entries.get_mut(&id) else { return };
        if let Some(path) = e.path.take()
            && e.phase != Phase::Done
        {
            let _ = std::fs::remove_file(state::part_path(&path));
            let _ = std::fs::remove_file(state::state_path(&path));
        }
        e.spec.resume_path = None;
        e.relinked = false;
        e.phase = Phase::Queued;
        self.emit(id, Status::Queued);
    }

    fn finish_cancel(&mut self, id: DownloadId) {
        if let Some(e) = self.entries.remove(&id)
            && e.phase != Phase::Done
            && let Some(path) = &e.path
        {
            let _ = std::fs::remove_file(state::part_path(path));
            let _ = std::fs::remove_file(state::state_path(path));
        }
        self.order.retain(|&x| x != id);
        self.emit(id, Status::Cancelled);
    }

    fn schedule(&mut self) {
        let mut running = 0;
        let mut per_queue: HashMap<QueueId, usize> = HashMap::new();
        for e in self.entries.values().filter(|e| e.phase == Phase::Running) {
            running += 1;
            *per_queue.entry(self.queue_of(e)).or_default() += 1;
        }
        let mut start = Vec::new();
        for &id in &self.order {
            if running >= self.settings.max_active {
                break;
            }
            let e = &self.entries[&id];
            if e.phase != Phase::Queued {
                continue;
            }
            let queue = self.queue_of(e);
            let q = self.queues[&queue];
            let busy = per_queue.entry(queue).or_default();
            if !q.running || (q.max_active > 0 && *busy >= q.max_active) {
                continue;
            }
            *busy += 1;
            running += 1;
            start.push((id, queue));
        }
        for (id, queue) in start {
            if let Some(q) = self.queues.get_mut(&queue) {
                q.had_work = true;
            }
            self.start_job(id);
        }
        self.report_empty_queues();
    }

    /// Tells the app about running queues that just ran out of downloads (for "when done: shut down" and the like).
    fn report_empty_queues(&mut self) {
        let mut busy: Vec<QueueId> = Vec::new();
        for e in self.entries.values().filter(|e| matches!(e.phase, Phase::Queued | Phase::Running)) {
            busy.push(self.queue_of(e));
        }
        for (&id, q) in self.queues.iter_mut() {
            if q.running && q.had_work && !busy.contains(&id) {
                q.had_work = false;
                let _ = self.events.try_send(Event::QueueDone { queue: id });
            }
        }
    }

    fn start_job(&mut self, id: DownloadId) {
        let token = CancellationToken::new();
        let entry = self.entries.get_mut(&id).expect("queued entry");
        entry.phase = Phase::Running;
        entry.cancel = Some(token.clone());
        entry.stop_reason = None;
        let same_file = std::mem::take(&mut entry.relinked);
        entry.keep = Arc::new(AtomicBool::new(false));
        let keep = entry.keep.clone();
        let mut spec = entry.spec.clone();
        spec.resume_path = entry.path.clone();
        let (target, limiter, sequential) = (entry.target.clone(), entry.limiter.clone(), entry.sequential.clone());
        let checksum = entry.checksum.clone();
        let rule = rules::find_for_url(&self.settings.site_rules, &spec.url).cloned();
        let own_headers = spec.headers.clone();
        if let Some(rule) = &rule {
            spec.headers = rules::merge_headers(rule, &spec.headers);
        }
        let (client, settings) = match self.client_for(rule.as_ref()) {
            Ok(pair) => pair,
            Err(e) => {
                self.emit(id, Status::Downloading);
                let _ = self.notes_tx.send((id, JobNote::Finished(Outcome::Failed(e))));
                return;
            }
        };
        let ctx = JobContext {
            id,
            spec,
            settings,
            client,
            global: self.global.clone(),
            local: limiter,
            target,
            events: self.events.clone(),
            notes: self.notes_tx.clone(),
            cancel: token,
            same_file,
            general_proxy: self.settings.proxy.clone(),
            host_limits: self.host_limits.clone(),
            sequential,
            checksum,
            keep,
            own_headers,
        };
        let notes = self.notes_tx.clone();
        tokio::spawn(async move {
            let outcome = match ctx.spec.video.clone() {
                Some(request) => crate::video::run(ctx, request).await,
                None => download::run(ctx).await,
            };
            let _ = notes.send((id, JobNote::Finished(outcome)));
        });
        self.emit(id, Status::Downloading);
    }

    fn on_note(&mut self, id: DownloadId, note: JobNote) {
        match note {
            JobNote::Resolved(path) => {
                if let Some(e) = self.entries.get_mut(&id) {
                    e.path = Some(path);
                }
            }
            JobNote::Finished(outcome) => self.on_finished(id, outcome),
        }
    }

    fn on_finished(&mut self, id: DownloadId, outcome: Outcome) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        entry.cancel = None;
        let reason = entry.stop_reason.take();
        // A mirror caught sending other bytes is not asked again: its parts come from the other sources.
        if let Outcome::Failed(Error::MirrorMismatch(link)) = &outcome {
            entry.spec.mirrors.retain(|m| m != link);
        }
        match (reason, outcome) {
            (_, Outcome::Completed { path, size, verified, cut_short }) => {
                entry.phase = Phase::Done;
                entry.path = Some(path.clone());
                self.emit(id, Status::Completed { path, size, verified, cut_short });
            }
            (_, Outcome::Skipped { path }) => {
                entry.phase = Phase::Done;
                entry.path = Some(path.clone());
                self.emit(id, Status::Skipped { path });
            }
            (Some(StopReason::Cancel), _) => {
                entry.phase = Phase::Paused;
                self.finish_cancel(id);
            }
            (Some(StopReason::Restart), _) => {
                entry.phase = Phase::Paused;
                self.restart(id);
            }
            (Some(StopReason::Relink), Outcome::Stopped | Outcome::Failed(_)) => {
                entry.phase = Phase::Queued;
                entry.relinked = true;
                self.emit(id, Status::Queued);
            }
            (Some(StopReason::QueueStop), Outcome::Stopped | Outcome::Failed(_)) => {
                entry.phase = Phase::Queued;
                self.emit(id, Status::Queued);
            }
            (Some(StopReason::Pause | StopReason::Shutdown) | None, Outcome::Stopped) => {
                entry.phase = Phase::Paused;
                self.emit(id, Status::Paused);
            }
            (Some(StopReason::Pause | StopReason::Shutdown), Outcome::Failed(_)) => {
                entry.phase = Phase::Paused;
                self.emit(id, Status::Paused);
            }
            (None, Outcome::Failed(error)) => {
                entry.phase = Phase::Failed;
                // Resuming stays protected: only Restart throws the kept part away.
                entry.relinked = error.kind() == ErrorKind::LinkMismatch;
                self.emit(
                    id,
                    Status::Failed { kind: error.kind(), code: error.status_code(), message: error.to_string() },
                );
            }
        }
    }

    /// Stops every running download and waits (up to 10 s) until each has saved its state.
    async fn shutdown(&mut self) {
        for e in self.entries.values_mut().filter(|e| e.phase == Phase::Running) {
            e.stop_reason = Some(StopReason::Shutdown);
            if let Some(c) = &e.cancel {
                c.cancel();
            }
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while self.entries.values().any(|e| e.phase == Phase::Running) {
            match tokio::time::timeout_at(deadline, self.notes_rx.recv()).await {
                Ok(Some((id, note))) => self.on_note(id, note),
                _ => break,
            }
        }
    }
}
