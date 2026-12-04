//! The engine: a queue of downloads run on its own thread, driven by commands, reporting through events.
//!
//! The UI never touches the network: it sends [`Command`]s and reads [`Event`]s from two channels, which works from
//! any thread or main loop (GTK, a CLI, tests).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use reqwest::Client;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::category::DestDirs;
use crate::download::{self, JobContext, JobNote, Outcome};
use crate::error::{Error, ErrorKind, Result};
use crate::http;
use crate::limiter::RateLimiter;
use crate::state;

pub type DownloadId = u64;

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
}

#[derive(Debug)]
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
    SetRate {
        id: DownloadId,
        rate: u64,
    },
    SetGlobalRate(u64),
    SetMaxActive(usize),
    SetConnections(usize),
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Queued,
    Downloading,
    Paused,
    Completed { path: PathBuf, size: u64 },
    Failed { kind: ErrorKind, message: String },
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The file name and size are known.
    Resolved {
        id: DownloadId,
        path: PathBuf,
        size: Option<u64>,
        resumable: bool,
    },
    Progress {
        id: DownloadId,
        downloaded: u64,
        size: Option<u64>,
        speed: u64,
        connections: usize,
    },
    Status {
        id: DownloadId,
        status: Status,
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
        let client = http::client(&settings.user_agent)?;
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
    Shutdown,
}

struct Entry {
    spec: DownloadSpec,
    phase: Phase,
    cancel: Option<CancellationToken>,
    stop_reason: Option<StopReason>,
    limiter: Arc<RateLimiter>,
    path: Option<PathBuf>,
}

struct Actor {
    settings: Settings,
    client: Client,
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
            client,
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
                let entry = Entry {
                    limiter: Arc::new(RateLimiter::new(spec.rate)),
                    path: spec.resume_path.clone(),
                    spec,
                    phase,
                    cancel: None,
                    stop_reason: None,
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
            Command::SetConnections(n) => self.settings.connections = n.clamp(1, 32),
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
        let running = self.entries.values().filter(|e| e.phase == Phase::Running).count();
        let free = self.settings.max_active.saturating_sub(running);
        let queued: Vec<DownloadId> =
            self.order.iter().copied().filter(|id| self.entries[id].phase == Phase::Queued).take(free).collect();
        for id in queued {
            self.start_job(id);
        }
    }

    fn start_job(&mut self, id: DownloadId) {
        let token = CancellationToken::new();
        let entry = self.entries.get_mut(&id).expect("queued entry");
        entry.phase = Phase::Running;
        entry.cancel = Some(token.clone());
        entry.stop_reason = None;
        let mut spec = entry.spec.clone();
        spec.resume_path = entry.path.clone();
        let ctx = JobContext {
            id,
            spec,
            settings: self.settings.clone(),
            client: self.client.clone(),
            global: self.global.clone(),
            local: entry.limiter.clone(),
            events: self.events.clone(),
            notes: self.notes_tx.clone(),
            cancel: token,
        };
        let notes = self.notes_tx.clone();
        tokio::spawn(async move {
            let outcome = download::run(ctx).await;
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
        match (reason, outcome) {
            (_, Outcome::Completed { path, size }) => {
                entry.phase = Phase::Done;
                entry.path = Some(path.clone());
                self.emit(id, Status::Completed { path, size });
            }
            (Some(StopReason::Cancel), _) => {
                entry.phase = Phase::Paused;
                self.finish_cancel(id);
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
                self.emit(id, Status::Failed { kind: error.kind(), message: error.to_string() });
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
