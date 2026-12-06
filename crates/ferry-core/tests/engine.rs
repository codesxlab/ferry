mod support;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ferry_core::engine::{ExistsPolicy, Proxy, ProxyKind};
use ferry_core::segments::SegmentView;
use ferry_core::{
    Checksum, Command, DestDirs, DownloadSpec, EngineHandle, ErrorKind, Event, MirrorIssue, QueueConfig, Settings,
    SiteRule, Status, state,
};
use sha2::{Digest, Sha256};
use support::ftp::{FtpOptions, FtpServer};
use support::{Options, Server, data, temp_dir};

const MIB: usize = 1 << 20;

fn settings() -> Settings {
    Settings {
        min_split: 64 * 1024,
        retry_base: Duration::from_millis(50),
        progress_interval: Duration::from_millis(50),
        ..Settings::default()
    }
}

fn spec(url: String, dir: &Path, connections: usize) -> DownloadSpec {
    DownloadSpec { url, dirs: DestDirs::new(dir.to_path_buf()), connections: Some(connections), ..Default::default() }
}

fn sha(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// What the test saw of one download.
#[derive(Default, Debug)]
struct Seen {
    path: Option<PathBuf>,
    resumable: Option<bool>,
    last_size: Option<u64>,
    downloaded: u64,
    status: Option<Status>,
    segments: Vec<SegmentView>,
    host: Option<String>,
    /// The last word on mirrors: how many are used, which were dropped.
    mirrors: Option<(usize, Vec<(String, MirrorIssue)>)>,
}

/// Reads events until `done` says stop (or 20 s pass).
async fn watch(engine: &EngineHandle, seen: &mut Seen, done: impl Fn(&Seen) -> bool) {
    let events = engine.events();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(seen) {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = tokio::time::timeout(left, events.recv()).await.expect("timed out").expect("engine gone");
        match event {
            Event::Resolved { path, resumable, size, host, .. } => {
                seen.path = Some(path);
                seen.resumable = Some(resumable);
                seen.last_size = size;
                seen.host = Some(host);
            }
            Event::Progress { downloaded, size, segments, .. } => {
                seen.downloaded = downloaded;
                seen.last_size = size;
                seen.segments = segments;
            }
            Event::Status { status, .. } => seen.status = Some(status),
            Event::Mirrors { used, dropped, .. } => seen.mirrors = Some((used, dropped)),
            Event::QueueDone { .. } => {}
        }
    }
}

fn finished(s: &Seen) -> bool {
    matches!(
        s.status,
        Some(Status::Completed { .. } | Status::Failed { .. } | Status::Cancelled | Status::Skipped { .. })
    )
}

fn completed_path(s: &Seen) -> PathBuf {
    match &s.status {
        Some(Status::Completed { path, .. }) => path.clone(),
        other => panic!("not completed: {other:?}"),
    }
}

async fn download(server: &Server, path: &str, dir: &Path, connections: usize) -> Seen {
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url(path), dir, connections), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    seen
}

#[tokio::test]
async fn segmented_download_matches_the_source() {
    let body = data(3 * MIB, 1);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(4 * MIB as u64), ..Default::default() })
            .await;
    let dir = temp_dir("segmented");
    let seen = download(&server, "/file.bin", &dir, 8).await;
    let path = completed_path(&seen);
    assert_eq!(path, dir.join("file.bin"));
    assert_eq!(sha(&std::fs::read(&path).unwrap()), sha(&body));
    assert_eq!(seen.resumable, Some(true));
    assert!(server.state.max_active.load(Ordering::SeqCst) >= 4, "segments were not fetched in parallel");
    assert!(!state::part_path(&path).exists() && !state::state_path(&path).exists(), "leftover partial files");
}

#[tokio::test]
async fn single_connection_matches_too() {
    let body = data(MIB + 123, 2);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("single");
    let seen = download(&server, "/one.bin", &dir, 1).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(server.state.max_active.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn server_without_ranges_uses_one_connection() {
    let body = data(2 * MIB, 3);
    let server = Server::start(body.clone(), Options { ranges: false, send_length: true, ..Default::default() }).await;
    let dir = temp_dir("noranges");
    let seen = download(&server, "/plain.bin", &dir, 8).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(seen.resumable, Some(false));
    assert_eq!(server.state.max_active.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unknown_size_is_streamed_to_the_end() {
    let body = data(700_000, 4);
    let server = Server::start(body.clone(), Options { ranges: false, send_length: false, ..Default::default() }).await;
    let dir = temp_dir("unknown");
    let seen = download(&server, "/stream", &dir, 8).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(seen.last_size, Some(body.len() as u64));
}

#[tokio::test]
async fn an_endless_stream_is_stopped_and_kept() {
    let body = data(100_000, 6);
    let server = Server::start(body.clone(), Options::default()).await;
    let dir = temp_dir("live");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 3, spec: spec(server.url("/endless/radio.mp3"), &dir, 8), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 250_000).await;
    engine.send(Command::Keep(3));
    watch(&engine, &mut seen, finished).await;
    let kept = std::fs::read(completed_path(&seen)).unwrap();
    // What arrived, whole and in order: the source repeated, cut where the user stopped.
    assert!(kept.len() > 250_000);
    assert!(matches!(seen.status, Some(Status::Completed { size, verified: None, .. }) if size == kept.len() as u64));
    assert!(kept.iter().enumerate().all(|(i, b)| *b == body[i % body.len()]));
    assert!(!state::part_path(&completed_path(&seen)).exists());
}

/// Settings for a stream whose connection hangs: give up on it after a moment.
fn live_settings() -> Settings {
    Settings { read_timeout: Duration::from_millis(400), max_retries: 2, ..settings() }
}

#[tokio::test]
async fn a_live_stream_that_breaks_off_records_on_after_what_arrived() {
    let body = data(100_000, 8);
    let opts = Options { stall_count: 1, stall_after: 40_000, ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("live-reconnect");
    let engine = EngineHandle::start(live_settings()).unwrap();
    engine.send(Command::Add { id: 5, spec: spec(server.url("/endless/radio.mp3"), &dir, 8), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 200_000).await;
    engine.send(Command::Keep(5));
    watch(&engine, &mut seen, finished).await;
    let kept = std::fs::read(completed_path(&seen)).unwrap();
    // The first 40 000 bytes are kept as they were; the new connection's stream (from the file's start) follows.
    assert!(kept.len() > 200_000);
    assert_eq!(kept[..40_000], body[..40_000]);
    assert!(kept[40_000..].iter().enumerate().all(|(i, b)| *b == body[i % body.len()]));
    assert!(matches!(seen.status, Some(Status::Completed { cut_short: false, .. })));
}

#[tokio::test]
async fn a_live_stream_that_goes_off_the_air_keeps_what_was_recorded() {
    let body = data(100_000, 9);
    let opts = Options { stall_count: 1, stall_after: 60_000, endless_streams: Some(1), ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("live-gone");
    let engine = EngineHandle::start(live_settings()).unwrap();
    engine.send(Command::Add { id: 6, spec: spec(server.url("/endless/radio.mp3"), &dir, 8), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    let kept = std::fs::read(completed_path(&seen)).unwrap();
    assert_eq!(kept, body[..60_000]);
    assert!(matches!(seen.status, Some(Status::Completed { size: 60_000, cut_short: true, .. })));
    assert!(!state::part_path(&completed_path(&seen)).exists());
}

#[tokio::test]
async fn a_live_stream_with_a_checksum_is_never_kept_unchecked() {
    // A checksum means a whole file: when it breaks off for good, the download fails instead of passing cut short.
    let body = data(100_000, 11);
    let opts = Options { stall_count: 1, stall_after: 60_000, endless_streams: Some(1), ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("live-checksum");
    let engine = EngineHandle::start(live_settings()).unwrap();
    let checksum = Checksum::parse(&"ab".repeat(32));
    let spec = DownloadSpec { checksum, ..spec(server.url("/endless/radio.mp3"), &dir, 8) };
    engine.send(Command::Add { id: 8, spec, paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert!(matches!(seen.status, Some(Status::Failed { .. })), "{:?}", seen.status);
}

#[tokio::test]
async fn a_file_without_a_size_still_starts_over_when_its_connection_breaks() {
    // Not sound or video: a new connection sends the file from its start again, so nothing is appended.
    let body = data(300_000, 10);
    // Two: the first request (the probe, answered with the whole file) takes one.
    let opts = Options { ranges: false, send_length: false, stall_count: 2, stall_after: 50_000, ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("unknown-restart");
    let engine = EngineHandle::start(live_settings()).unwrap();
    engine.send(Command::Add { id: 7, spec: spec(server.url("/stream"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    // The probe, the stream that hung and the one that started over.
    assert!(server.state.body_requests.load(Ordering::SeqCst) >= 3);
    assert!(matches!(seen.status, Some(Status::Completed { cut_short: false, .. })));
}

#[tokio::test]
async fn keep_is_ignored_for_a_download_of_known_size() {
    let body = data(2 * MIB, 7);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("keep-known");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 4, spec: spec(server.url("/file.bin"), &dir, 2), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 200_000).await;
    engine.send(Command::Keep(4));
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
}

#[tokio::test]
async fn pause_and_resume_continues_where_it_stopped() {
    let body = data(4 * MIB, 5);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("pause");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 7, spec: spec(server.url("/big.bin"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > MIB as u64).await;
    engine.send(Command::Pause(7));
    watch(&engine, &mut seen, |s| s.status == Some(Status::Paused)).await;
    let path = seen.path.clone().unwrap();
    assert!(state::part_path(&path).exists() && state::state_path(&path).exists());
    engine.send(Command::Resume(7));
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let served = server.state.bytes_served.load(Ordering::SeqCst);
    assert!(served < (body.len() as u64) * 5 / 4, "resume refetched too much: {served}");
}

/// Downloads part of `/signed/big.bin`, pauses, lets the link expire and resumes: the download fails as expired.
async fn expire_midway(server: &Server, dir: &Path) -> (EngineHandle, Seen) {
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 3, spec: spec(server.url("/signed/big.bin?token=old"), dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > MIB as u64).await;
    engine.send(Command::Pause(3));
    watch(&engine, &mut seen, |s| s.status == Some(Status::Paused)).await;
    server.state.expired.store(true, Ordering::SeqCst);
    engine.send(Command::Resume(3));
    watch(&engine, &mut seen, finished).await;
    assert!(
        matches!(seen.status, Some(Status::Failed { kind: ErrorKind::LinkExpired, code: Some(403), .. })),
        "{:?}",
        seen.status
    );
    (engine, seen)
}

#[tokio::test]
async fn a_new_link_continues_an_expired_download() {
    let body = data(4 * MIB, 15);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("relink");
    let (engine, mut seen) = expire_midway(&server, &dir).await;
    let path = seen.path.clone().unwrap();
    engine.send(Command::SetUrl { id: 3, url: server.url("/fresh/big.bin?token=new") });
    seen.status = None;
    watch(&engine, &mut seen, finished).await;
    assert_eq!(completed_path(&seen), path, "the new link must finish the same file");
    assert_eq!(sha(&std::fs::read(&path).unwrap()), sha(&body));
    let served = server.state.bytes_served.load(Ordering::SeqCst);
    assert!(served < (body.len() as u64) * 5 / 4, "the new link refetched too much: {served}");
}

#[tokio::test]
async fn a_link_to_another_file_keeps_the_downloaded_part() {
    let body = data(4 * MIB, 16);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("relink-other");
    let (engine, mut seen) = expire_midway(&server, &dir).await;
    let path = seen.path.clone().unwrap();
    let kept = std::fs::read(state::state_path(&path)).unwrap();
    server.replace(data(3 * MIB, 17), "\"other\"");
    engine.send(Command::SetUrl { id: 3, url: server.url("/fresh/other.bin") });
    seen.status = None;
    watch(&engine, &mut seen, finished).await;
    assert!(matches!(seen.status, Some(Status::Failed { kind: ErrorKind::LinkMismatch, .. })), "{:?}", seen.status);
    assert!(state::part_path(&path).exists(), "the downloaded part was deleted");
    assert_eq!(std::fs::read(state::state_path(&path)).unwrap(), kept, "the resume state changed");
    // Resuming does not throw the part away either; only Restart takes the new file from the start.
    engine.send(Command::Resume(3));
    seen.status = None;
    watch(&engine, &mut seen, finished).await;
    assert!(matches!(seen.status, Some(Status::Failed { kind: ErrorKind::LinkMismatch, .. })), "{:?}", seen.status);
    assert!(state::part_path(&path).exists());
    engine.send(Command::Restart(3));
    seen.status = None;
    watch(&engine, &mut seen, finished).await;
    assert_eq!(std::fs::read(completed_path(&seen)).unwrap().len(), 3 * MIB);
}

#[tokio::test]
async fn new_links_are_ignored_for_finished_downloads_and_bad_urls() {
    let body = data(64 * 1024, 18);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("relink-done");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 4, spec: spec(server.url("/small.bin"), &dir, 1), paused: true });
    engine.send(Command::SetUrl { id: 4, url: "sftp://elsewhere.example/small.bin".into() });
    engine.send(Command::Resume(4));
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    let path = completed_path(&seen);
    let requests = server.state.requests.load(Ordering::SeqCst);
    engine.send(Command::SetUrl { id: 4, url: server.url("/small.bin?again") });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.state.requests.load(Ordering::SeqCst), requests, "a finished download started again");
    assert_eq!(std::fs::read(path).unwrap(), body);
}

#[tokio::test]
async fn resume_survives_an_engine_restart() {
    let body = data(4 * MIB, 6);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("restart");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/iso.bin"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > MIB as u64).await;
    let path = seen.path.clone().unwrap();
    engine.shutdown(); // saves state, like closing the app mid-download
    assert!(state::state_path(&path).exists());

    let engine = EngineHandle::start(settings()).unwrap();
    let mut again = spec(server.url("/iso.bin"), &dir, 4);
    again.resume_path = Some(path.clone());
    engine.send(Command::Add { id: 1, spec: again, paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(completed_path(&seen), path);
    assert_eq!(sha(&std::fs::read(&path).unwrap()), sha(&body));
    let served = server.state.bytes_served.load(Ordering::SeqCst);
    assert!(served < (body.len() as u64) * 5 / 4, "restart refetched too much: {served}");
}

#[tokio::test]
async fn changed_remote_file_starts_over() {
    let body = data(3 * MIB, 7);
    let server = Server::start(body, Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("changed");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/v.bin"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 512 * 1024).await;
    engine.send(Command::Pause(1));
    watch(&engine, &mut seen, |s| s.status == Some(Status::Paused)).await;
    let new_body = data(3 * MIB - 1000, 8);
    server.replace(new_body.clone(), "\"v2\"");
    engine.send(Command::Resume(1));
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&new_body));
}

#[tokio::test]
async fn dropped_connections_are_retried() {
    let body = data(2 * MIB, 9);
    let opts = Options { ranges: true, drop_count: 3, drop_after: 100_000, ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("drops");
    let seen = download(&server, "/flaky.bin", &dir, 4).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
}

#[tokio::test]
async fn a_fast_connection_takes_over_work() {
    let body = data(4 * MIB, 10);
    let opts = Options { ranges: true, throttle: Some(MIB as u64), first_unthrottled: true, ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("steal");
    let seen = download(&server, "/steal.bin", &dir, 4).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let requests = server.state.body_requests.load(Ordering::SeqCst);
    assert!(requests > 4, "no dynamic split happened ({requests} body requests)");
}

#[tokio::test]
async fn global_rate_limit_holds() {
    let body = data(MIB, 11);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("rate");
    let engine = EngineHandle::start(Settings { global_rate: 512 * 1024, ..settings() }).unwrap();
    let start = Instant::now();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/slow.bin"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    let secs = start.elapsed().as_secs_f64();
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    // The lower bound proves the limit (unlimited takes well under 0.1 s); the upper one only allows for busy CI machines.
    assert!((1.8..3.5).contains(&secs), "1 MiB at 512 KiB/s took {secs:.2} s");
}

#[tokio::test]
async fn missing_file_fails_with_an_http_error() {
    let server = Server::start(data(10, 12), Options::default()).await;
    let dir = temp_dir("missing");
    let seen = download(&server, "/missing", &dir, 4).await;
    match seen.status {
        Some(Status::Failed { kind, code, message }) => {
            assert_eq!(kind, ErrorKind::Http);
            assert_eq!(code, Some(404));
            assert!(message.contains("404"), "{message}");
        }
        other => panic!("expected failure, got {other:?}"),
    }
}

#[tokio::test]
async fn server_name_is_used_and_kept_unique() {
    let body = data(1000, 13);
    let opts = Options {
        ranges: true,
        content_disposition: Some("attachment; filename=\"report.pdf\"".into()),
        ..Default::default()
    };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("names");
    std::fs::write(dir.join("report.pdf"), b"older").unwrap();
    let seen = download(&server, "/get?id=1", &dir, 4).await;
    assert_eq!(completed_path(&seen), dir.join("report (1).pdf"));
    assert_eq!(std::fs::read(dir.join("report.pdf")).unwrap(), b"older");
}

#[tokio::test]
async fn cancel_removes_partial_files() {
    let body = data(4 * MIB, 14);
    let server = Server::start(body, Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("cancel");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 3, spec: spec(server.url("/c.bin"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 256 * 1024).await;
    engine.send(Command::Cancel(3));
    watch(&engine, &mut seen, finished).await;
    assert_eq!(seen.status, Some(Status::Cancelled));
    let path = seen.path.unwrap();
    assert!(!state::part_path(&path).exists() && !state::state_path(&path).exists() && !path.exists());
}

#[tokio::test]
async fn queue_runs_at_most_max_active() {
    let body = data(MIB, 15);
    let server =
        Server::start(body, Options { ranges: true, throttle: Some(2 * MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("queue");
    let engine = EngineHandle::start(Settings { max_active: 1, ..settings() }).unwrap();
    for id in 1..=3 {
        engine.send(Command::Add { id, spec: spec(server.url(&format!("/q{id}.bin")), &dir, 1), paused: false });
    }
    let events = engine.events();
    let mut running = std::collections::HashSet::new();
    let mut done = 0;
    let mut max_running = 0;
    while done < 3 {
        let e = tokio::time::timeout(Duration::from_secs(20), events.recv()).await.unwrap().unwrap();
        if let Event::Status { id, status } = e {
            match status {
                Status::Downloading => {
                    running.insert(id);
                }
                Status::Completed { .. } => {
                    running.remove(&id);
                    done += 1;
                }
                Status::Failed { message, .. } => panic!("{message}"),
                _ => {}
            }
            max_running = max_running.max(running.len());
        }
    }
    assert_eq!(max_running, 1);
}

#[tokio::test]
async fn a_connection_limit_on_the_server_is_respected() {
    // Like public mirrors that allow two connections per client and answer the rest with 429.
    let body = data(4 * MIB, 16);
    let opts = Options { ranges: true, throttle: Some(4 * MIB as u64), max_connections: Some(2), ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("limit");
    let start = Instant::now();
    let seen = download(&server, "/limited.bin", &dir, 8).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    // Two connections at 4 MiB/s each: about half a second, not retry backoffs.
    assert!(start.elapsed() < Duration::from_secs(3), "took {:?}", start.elapsed());
    assert!(server.state.max_active.load(Ordering::SeqCst) <= 2);
}

async fn download_with(settings: Settings, server: &Server, path: &str, dir: &Path, connections: usize) -> Seen {
    let engine = EngineHandle::start(settings).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url(path), dir, connections), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    seen
}

#[tokio::test]
async fn segment_views_cover_the_file_without_gaps() {
    let body = data(3 * MIB, 20);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("views");
    let seen = download(&server, "/views.bin", &dir, 6).await;
    completed_path(&seen);
    let mut views = seen.segments.clone();
    views.sort_by_key(|v| v.start);
    let mut at = 0;
    for v in views.iter().filter(|v| v.end > v.start) {
        assert_eq!(v.start, at, "gap or overlap in {views:?}");
        assert_eq!(v.pos, v.end, "unfinished segment in the last progress event");
        at = v.end;
    }
    assert_eq!(at, body.len() as u64);
    assert_eq!(seen.host.as_deref(), Some("127.0.0.1"));
}

#[tokio::test]
async fn connections_change_while_the_download_runs() {
    let body = data(6 * MIB, 21);
    // 1 MiB/s per connection: two connections need three seconds, enough time to change the count.
    let opts = Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("live");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/live.bin"), &dir, 2), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 0).await;
    engine.send(Command::SetDownloadConnections { id: 1, connections: 6 });
    watch(&engine, &mut seen, |s| s.downloaded > 2 * MIB as u64).await;
    let raised = server.state.max_active.load(Ordering::SeqCst);
    assert!(raised >= 5, "only {raised} connections after raising to 6");
    engine.send(Command::SetDownloadConnections { id: 1, connections: 1 });
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
}

#[tokio::test]
async fn existing_file_is_overwritten_when_asked() {
    let body = data(MIB, 22);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("overwrite");
    std::fs::write(dir.join("same.bin"), b"old").unwrap();
    let seen =
        download_with(Settings { on_exists: ExistsPolicy::Overwrite, ..settings() }, &server, "/same.bin", &dir, 4)
            .await;
    assert_eq!(completed_path(&seen), dir.join("same.bin"));
    assert_eq!(sha(&std::fs::read(dir.join("same.bin")).unwrap()), sha(&body));
}

#[tokio::test]
async fn existing_file_is_skipped_when_asked() {
    let body = data(MIB, 23);
    let server = Server::start(body, Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("skip");
    std::fs::write(dir.join("keep.bin"), b"old").unwrap();
    let seen =
        download_with(Settings { on_exists: ExistsPolicy::Skip, ..settings() }, &server, "/keep.bin", &dir, 4).await;
    assert_eq!(seen.status, Some(Status::Skipped { path: dir.join("keep.bin") }));
    assert_eq!(std::fs::read(dir.join("keep.bin")).unwrap(), b"old");
    assert_eq!(server.state.body_requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn downloads_go_through_a_manual_http_proxy() {
    let body = data(2 * MIB, 24);
    let proxy = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("proxy");
    let settings = Settings {
        proxy: Proxy::Manual {
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: proxy.addr.port(),
            username: None,
            password: None,
        },
        ..settings()
    };
    let engine = EngineHandle::start(settings).unwrap();
    // This host does not resolve: the download only works through the proxy.
    let url = "http://ferry-proxy-test.invalid/via-proxy.bin".to_string();
    engine.send(Command::Add { id: 1, spec: spec(url, &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert!(proxy.state.proxied.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn restart_downloads_again_and_keeps_the_finished_file() {
    let body = data(MIB, 25);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("restart");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/again.bin"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    let first = completed_path(&seen);
    engine.send(Command::Restart(1));
    seen.status = None;
    watch(&engine, &mut seen, |s| matches!(s.status, Some(Status::Completed { .. }))).await;
    let second = completed_path(&seen);
    assert_ne!(first, second);
    assert!(first.exists());
    assert_eq!(sha(&std::fs::read(second).unwrap()), sha(&body));
}

#[tokio::test]
async fn two_overwriting_downloads_of_one_name_do_not_share_a_part_file() {
    let body = data(2 * MIB, 26);
    let opts = Options { ranges: true, throttle: Some(4 * MIB as u64), ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("overwrite-twice");
    let engine = EngineHandle::start(Settings { on_exists: ExistsPolicy::Overwrite, ..settings() }).unwrap();
    for id in [1, 2] {
        engine.send(Command::Add { id, spec: spec(server.url("/twice.bin"), &dir, 4), paused: false });
    }
    let events = engine.events();
    let mut done = 0;
    let deadline = Instant::now() + Duration::from_secs(20);
    while done < 2 {
        let left = deadline.saturating_duration_since(Instant::now());
        if let Event::Status { status, .. } = tokio::time::timeout(left, events.recv()).await.unwrap().unwrap() {
            match status {
                Status::Completed { path, .. } => {
                    assert_eq!(path, dir.join("twice.bin"));
                    done += 1;
                }
                Status::Failed { message, .. } => panic!("failed: {message}"),
                _ => {}
            }
        }
    }
    assert_eq!(sha(&std::fs::read(dir.join("twice.bin")).unwrap()), sha(&body));
    let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(leftovers.len(), 1, "left behind: {leftovers:?}");
}

fn hex(bytes: &[u8]) -> String {
    sha(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

async fn download_with_checksum(server: &Server, dir: &Path, checksum: &str) -> Seen {
    let engine = EngineHandle::start(settings()).unwrap();
    let spec = DownloadSpec { checksum: Checksum::parse(checksum), ..spec(server.url("/sum.bin"), dir, 4) };
    engine.send(Command::Add { id: 1, spec, paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    seen
}

#[tokio::test]
async fn matching_checksum_completes() {
    let body = data(2 * MIB, 30);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("checksum-ok");
    let seen = download_with_checksum(&server, &dir, &format!("sha256:{}", hex(&body))).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    // The engine says which checksum it checked.
    assert!(
        matches!(&seen.status, Some(Status::Completed { verified: Some(c), .. }) if c.hex == hex(&body)),
        "{:?}",
        seen.status
    );
}

#[tokio::test]
async fn an_unchecked_download_is_not_reported_as_verified() {
    let body = data(MIB, 32);
    let server = Server::start(body, Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("checksum-none");
    let seen = download(&server, "/plain.bin", &dir, 2).await;
    assert!(matches!(seen.status, Some(Status::Completed { verified: None, .. })), "{:?}", seen.status);
}

#[cfg(unix)]
#[tokio::test]
async fn videos_take_no_checksum() {
    let dir = temp_dir("video-checksum");
    let engine = EngineHandle::start(Settings { ytdlp: Some(fake_ytdlp(&dir, false)), ..settings() }).unwrap();
    let spec = DownloadSpec {
        url: "https://video.example/watch?v=abc".into(),
        dirs: DestDirs::new(dir.to_path_buf()),
        video: Some(ferry_core::VideoRequest::default()),
        ..Default::default()
    };
    engine.send(Command::Add { id: 1, spec, paused: true });
    engine.send(Command::SetChecksum { id: 1, checksum: Checksum::parse(&"0".repeat(64)) });
    engine.send(Command::Resume(1));
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert!(matches!(seen.status, Some(Status::Completed { verified: None, .. })), "{:?}", seen.status);
}

#[tokio::test]
async fn wrong_checksum_fails_as_corrupt() {
    let body = data(MIB, 31);
    let server = Server::start(body, Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("checksum-bad");
    let seen = download_with_checksum(&server, &dir, &"0".repeat(64)).await;
    match seen.status {
        Some(Status::Failed { kind, .. }) => assert_eq!(kind, ErrorKind::Corrupt),
        other => panic!("expected a corrupt file, got {other:?}"),
    }
    // No file under the final name: only the partial data stays, for a restart.
    assert!(!dir.join("sum.bin").exists());
}

/// Collects status changes and finished queues until `done` says stop (or 20 s pass).
async fn statuses(
    engine: &EngineHandle,
    done: impl Fn(&[(u64, Status)], &[u32]) -> bool,
) -> (Vec<(u64, Status)>, Vec<u32>) {
    let events = engine.events();
    let (mut seen, mut queues) = (Vec::new(), Vec::new());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(&seen, &queues) {
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, events.recv()).await.expect("timed out").expect("engine gone") {
            Event::Status { id, status: Status::Failed { message, .. } } => panic!("{id} failed: {message}"),
            Event::Status { id, status } => seen.push((id, status)),
            Event::QueueDone { queue } => queues.push(queue),
            _ => {}
        }
    }
    (seen, queues)
}

fn completed(seen: &[(u64, Status)]) -> usize {
    seen.iter().filter(|(_, s)| matches!(s, Status::Completed { .. })).count()
}

#[tokio::test]
async fn a_stopped_queue_waits_and_runs_in_its_own_order_when_started() {
    let server = Server::start(data(256 * 1024, 40), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("queue-start");
    let engine = EngineHandle::start(Settings { max_active: 3, ..settings() }).unwrap();
    engine.send(Command::SetQueues(vec![QueueConfig { id: 7, max_active: 1 }]));
    for id in 1..=3 {
        let spec = DownloadSpec { queue: 7, ..spec(server.url(&format!("/n{id}.bin")), &dir, 1) };
        engine.send(Command::Add { id, spec, paused: false });
    }
    engine.send(Command::Reorder { id: 3, before: Some(1) });
    // Nothing runs while the queue is stopped.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 0);

    engine.send(Command::SetQueueRunning { queue: 7, running: true });
    let (seen, queues) = statuses(&engine, |seen, queues| completed(seen) == 3 && !queues.is_empty()).await;
    let started: Vec<u64> = seen.iter().filter(|(_, s)| *s == Status::Downloading).map(|(id, _)| *id).collect();
    assert_eq!(started, vec![3, 1, 2], "the queue's order and its limit of one");
    assert_eq!(queues, vec![7]);
}

#[tokio::test]
async fn stopping_a_queue_sends_its_downloads_back_to_waiting() {
    let body = data(2 * MIB, 41);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("queue-stop");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::SetQueues(vec![QueueConfig { id: 2, max_active: 0 }]));
    engine.send(Command::SetQueueRunning { queue: 2, running: true });
    let spec = DownloadSpec { queue: 2, ..spec(server.url("/night.bin"), &dir, 2) };
    engine.send(Command::Add { id: 1, spec, paused: false });
    statuses(&engine, |seen, _| seen.iter().any(|(_, s)| *s == Status::Downloading)).await;
    tokio::time::sleep(Duration::from_millis(400)).await;

    engine.send(Command::SetQueueRunning { queue: 2, running: false });
    let (seen, _) = statuses(&engine, |seen, _| seen.iter().any(|(_, s)| *s == Status::Queued)).await;
    assert!(!seen.iter().any(|(_, s)| *s == Status::Paused));

    // Started again, it continues and the file is whole.
    engine.send(Command::SetQueueRunning { queue: 2, running: true });
    let (seen, _) = statuses(&engine, |seen, _| completed(seen) == 1).await;
    let path = seen
        .iter()
        .find_map(|(_, s)| match s {
            Status::Completed { path, .. } => Some(path.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(sha(&std::fs::read(path).unwrap()), sha(&body));
}

// The stand-in for yt-dlp is a shell script.
#[cfg(unix)]
/// A stand-in for yt-dlp: prints the lines Ferry asks for and writes a small file, or fails like yt-dlp does.
fn fake_ytdlp(dir: &Path, fail: bool) -> PathBuf {
    let script = dir.join("fake-yt-dlp");
    let body = if fail {
        "#!/bin/sh\necho 'ERROR: [site] abc: Video unavailable' >&2\nexit 1\n".to_string()
    } else {
        r#"#!/bin/sh
out=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift ;;
    --) shift; break ;;
  esac
  shift
done
file=$(printf '%s' "$out" | sed 's/%(title).150B \[%(id)s\].%(ext)s/Clip [abc].mp4/')
echo "FERRY-NAME $file"
echo "FERRY-PROGRESS 500 1000 NA 250.0"
printf 'video-bytes' > "$file"
echo "FERRY-PROGRESS 1000 1000 NA 250.0"
echo "FERRY-DONE $file"
"#
        .to_string()
    };
    std::fs::write(&script, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

async fn video_download(ytdlp: PathBuf, dir: &Path) -> Seen {
    let engine = EngineHandle::start(Settings { ytdlp: Some(ytdlp), ..settings() }).unwrap();
    let spec = DownloadSpec {
        url: "https://video.example/watch?v=abc".into(),
        dirs: DestDirs::new(dir.to_path_buf()),
        video: Some(ferry_core::VideoRequest::default()),
        ..Default::default()
    };
    engine.send(Command::Add { id: 1, spec, paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    seen
}

#[cfg(unix)]
#[tokio::test]
async fn a_video_comes_through_ytdlp() {
    let dir = temp_dir("video-ok");
    let seen = video_download(fake_ytdlp(&dir, false), &dir).await;
    let path = completed_path(&seen);
    assert_eq!(path, dir.join("Clip [abc].mp4"));
    assert_eq!(std::fs::read(&path).unwrap(), b"video-bytes");
    assert_eq!(seen.host.as_deref(), Some("video.example"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_ytdlp_error_is_reported() {
    let dir = temp_dir("video-error");
    let seen = video_download(fake_ytdlp(&dir, true), &dir).await;
    match seen.status {
        Some(Status::Failed { kind, message, .. }) => {
            assert_eq!(kind, ErrorKind::Other);
            assert!(message.contains("Video unavailable"), "{message}");
        }
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[tokio::test]
async fn a_missing_ytdlp_is_named() {
    let dir = temp_dir("video-missing");
    let seen = video_download(dir.join("no-such-program"), &dir).await;
    match seen.status {
        Some(Status::Failed { kind, .. }) => assert_eq!(kind, ErrorKind::ToolMissing),
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[tokio::test]
async fn a_site_rule_sets_the_browser_identity_headers_and_connections() {
    let body = data(2 * MIB, 40);
    let server = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("rule-headers");
    let rule = SiteRule {
        pattern: "127.0.0.1".into(),
        user_agent: Some("RuleAgent/1.0".into()),
        headers: vec![("X-Site".into(), "yes".into()), ("Referer".into(), "https://rule.example/".into())],
        connections: Some(1),
        proxy: None,
    };
    let engine = EngineHandle::start(Settings { site_rules: vec![rule], ..settings() }).unwrap();
    let mut s = spec(server.url("/ruled.bin"), &dir, 1);
    s.connections = None;
    s.headers = vec![("Referer".into(), "https://browser.example/".into())];
    engine.send(Command::Add { id: 1, spec: s, paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let heads = server.state.heads.lock().unwrap().clone();
    assert!(!heads.is_empty());
    for head in &heads {
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("user-agent: ruleagent/1.0"), "{head}");
        assert!(lower.contains("x-site: yes"), "{head}");
        assert!(lower.contains("referer: https://rule.example/") && !lower.contains("browser.example"), "{head}");
    }
    assert_eq!(server.state.max_active.load(Ordering::SeqCst), 1, "the rule's one connection was not used");
}

#[tokio::test]
async fn a_site_rule_proxy_applies_to_its_site_only() {
    let body = data(MIB, 41);
    let proxy = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let direct = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("rule-proxy");
    let rule = SiteRule {
        pattern: "ferry-rule-test.invalid".into(),
        proxy: Some(Proxy::Manual {
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: proxy.addr.port(),
            username: None,
            password: None,
        }),
        ..Default::default()
    };
    let engine = EngineHandle::start(Settings { proxy: Proxy::None, site_rules: vec![rule], ..settings() }).unwrap();
    // This host does not resolve: it only works through the rule's proxy.
    engine.send(Command::Add {
        id: 1,
        spec: spec("http://cdn.ferry-rule-test.invalid/a.bin".into(), &dir, 2),
        paused: false,
    });
    engine.send(Command::Add { id: 2, spec: spec(direct.url("/b.bin"), &dir, 2), paused: false });
    let (seen, _) = statuses(&engine, |s, _| completed(s) == 2).await;
    assert_eq!(completed(&seen), 2, "{seen:?}");
    assert!(proxy.state.proxied.load(Ordering::SeqCst) >= 1);
    assert_eq!(direct.state.proxied.load(Ordering::SeqCst), 0, "the other site went through a proxy");
}

#[tokio::test]
async fn an_unusable_rule_proxy_fails_instead_of_going_direct() {
    let body = data(64 * 1024, 42);
    let server = Server::start(body, Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("rule-bad-proxy");
    let rule = SiteRule {
        pattern: "127.0.0.1".into(),
        proxy: Some(Proxy::Manual {
            kind: ProxyKind::Http,
            host: "bad host".into(),
            port: 8080,
            username: None,
            password: None,
        }),
        ..Default::default()
    };
    let engine = EngineHandle::start(Settings { proxy: Proxy::None, site_rules: vec![rule], ..settings() }).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/x.bin"), &dir, 1), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert!(matches!(seen.status, Some(Status::Failed { .. })), "{:?}", seen.status);
    assert_eq!(server.state.requests.load(Ordering::SeqCst), 0, "the site was reached without the proxy");
}

#[tokio::test]
async fn rule_headers_stay_on_their_site_after_a_redirect() {
    let body = data(MIB, 43);
    let start = Server::start(Vec::new(), Options::default()).await;
    let file = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let dir = temp_dir("rule-redirect-headers");
    let rule =
        SiteRule { pattern: "localhost".into(), headers: vec![("X-Secret".into(), "s1".into())], ..Default::default() };
    let engine = EngineHandle::start(Settings { site_rules: vec![rule], ..settings() }).unwrap();
    let target = file.url("/moved.bin");
    let url = format!("http://localhost:{}/go?to={target}", start.addr.port());
    let mut s = spec(url, &dir, 2);
    s.headers = vec![("Cookie".into(), "session=1".into())];
    engine.send(Command::Add { id: 1, spec: s, paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let first = start.state.heads.lock().unwrap().clone();
    assert!(first.iter().all(|h| h.to_ascii_lowercase().contains("x-secret: s1")));
    for head in file.state.heads.lock().unwrap().iter() {
        let lower = head.to_ascii_lowercase();
        assert!(!lower.contains("x-secret"), "the rule's header reached another site: {head}");
        assert!(!lower.contains("session=1"), "the cookie reached another site: {head}");
    }
}

#[tokio::test]
async fn a_redirect_out_of_a_rule_uses_the_general_proxy_again() {
    let body = data(MIB, 44);
    let proxy = Server::start(body.clone(), Options { ranges: true, ..Default::default() }).await;
    let start = Server::start(Vec::new(), Options::default()).await;
    let dir = temp_dir("rule-redirect-proxy");
    let general = Proxy::Manual {
        kind: ProxyKind::Http,
        host: "127.0.0.1".into(),
        port: proxy.addr.port(),
        username: None,
        password: None,
    };
    let rule = SiteRule { pattern: "localhost".into(), proxy: Some(Proxy::None), ..Default::default() };
    let engine = EngineHandle::start(Settings { proxy: general, site_rules: vec![rule], ..settings() }).unwrap();
    // The rule sends localhost direct; the file's host does not resolve, so it only works through the general proxy.
    let url = format!("http://localhost:{}/go?to=http://ferry-redirect-test.invalid/far.bin", start.addr.port());
    engine.send(Command::Add { id: 1, spec: spec(url, &dir, 2), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(start.state.proxied.load(Ordering::SeqCst), 0, "the rule's site went through the proxy");
    assert!(start.state.requests.load(Ordering::SeqCst) >= 1);
    assert!(proxy.state.proxied.load(Ordering::SeqCst) >= 2, "the redirect target skipped the general proxy");
}

#[tokio::test]
async fn a_quiet_connection_is_opened_again_without_waiting_for_the_timeout() {
    let body = data(2 * MIB, 50);
    let opts = Options { ranges: true, stall_count: 2, stall_after: 100 * 1024, ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("stall");
    // The read timeout alone would hang this test for 30 s.
    let settings = Settings { stall_timeout: Duration::from_millis(400), ..settings() };
    let engine = EngineHandle::start(settings).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/quiet.bin"), &dir, 4), paused: false });
    let started = Instant::now();
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());
}

#[tokio::test]
async fn a_connection_far_behind_the_others_is_replaced() {
    let body = data(4 * MIB, 51);
    let opts =
        Options { ranges: true, throttle: Some(2 * MIB as u64), slow_first: Some(8 * 1024), ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("slow");
    let settings = Settings { slow_window: Duration::from_millis(300), ..settings() };
    let engine = EngineHandle::start(settings).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/uneven.bin"), &dir, 4), paused: false });
    let started = Instant::now();
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    // Kept to the end, the 8 KiB/s connection alone would need many seconds for its last piece.
    assert!(started.elapsed() < Duration::from_secs(5), "took {:?}", started.elapsed());
}

#[tokio::test]
async fn a_learned_connection_limit_applies_to_the_next_download_from_that_server() {
    let body = data(2 * MIB, 52);
    let opts = Options { ranges: true, throttle: Some(2 * MIB as u64), max_connections: Some(2), ..Default::default() };
    let server = Server::start(body.clone(), opts).await;
    let dir = temp_dir("host-limit");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/first.bin"), &dir, 8), paused: false });
    let (seen, _) = statuses(&engine, |s, _| completed(s) == 1).await;
    assert_eq!(completed(&seen), 1);
    let first = server.state.refused.swap(0, Ordering::SeqCst);
    assert!(first >= 3, "the server refused only {first} connections");
    server.state.max_active.store(0, Ordering::SeqCst);
    engine.send(Command::Add { id: 2, spec: spec(server.url("/second.bin"), &dir, 8), paused: false });
    let (seen, _) = statuses(&engine, |s, _| completed(s) == 1).await;
    assert_eq!(completed(&seen), 1);
    let second = server.state.refused.load(Ordering::SeqCst);
    assert_eq!(second, 0, "the second download asked for too many again (first: {first} refused)");
    // Two connections, plus a moment of overlap while a finished answer is still being counted out.
    assert!(server.state.max_active.load(Ordering::SeqCst) <= 3);
}

/// Bytes complete from the start of the file without a gap.
fn front(segments: &[SegmentView]) -> u64 {
    let mut sorted: Vec<&SegmentView> = segments.iter().filter(|s| s.end > s.start).collect();
    sorted.sort_by_key(|s| s.start);
    let mut done = 0;
    for s in sorted {
        if s.start > done {
            break;
        }
        done = done.max(s.pos);
        if s.pos < s.end {
            break;
        }
    }
    done
}

/// Downloads until `at` bytes are in and returns the complete front at that moment.
async fn front_at(engine: &EngineHandle, seen: &mut Seen, at: u64) -> u64 {
    watch(engine, seen, |s| s.downloaded >= at).await;
    front(&seen.segments)
}

#[tokio::test]
async fn in_order_the_start_of_the_file_is_complete_first() {
    let body = data(4 * MIB, 60);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("in-order");
    let engine = EngineHandle::start(settings()).unwrap();
    let s = DownloadSpec { sequential: true, ..spec(server.url("/movie.mkv"), &dir, 4) };
    engine.send(Command::Add { id: 1, spec: s, paused: false });
    let mut seen = Seen::default();
    let at = 2 * MIB as u64;
    let complete = front_at(&engine, &mut seen, at).await;
    // Four connections each hold at most one 256 KiB chunk ahead of the front.
    assert!(complete + MIB as u64 >= seen.downloaded, "front {complete} of {} downloaded", seen.downloaded);
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
}

#[tokio::test]
async fn switching_to_in_order_while_running_moves_the_connections_to_the_front() {
    let body = data(4 * MIB, 61);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("in-order-switch");
    // 32 KiB splits: in-order chunks of 128 KiB.
    let engine = EngineHandle::start(Settings { min_split: 32 * 1024, ..settings() }).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/switch.mkv"), &dir, 4), paused: false });
    let mut seen = Seen::default();
    let before = front_at(&engine, &mut seen, MIB as u64 / 2).await;
    // Spread out over four quarters: the front is a fraction of what came in.
    assert!(before * 2 < seen.downloaded, "front {before} of {}", seen.downloaded);
    engine.send(Command::SetSequential { id: 1, on: true });
    // Kept in quarters, the front would be under 1 MiB here.
    let after = front_at(&engine, &mut seen, 7 * MIB as u64 / 2).await;
    assert!(after >= 2 * MIB as u64, "front {after} of {} after switching", seen.downloaded);
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
}

#[tokio::test]
async fn an_in_order_download_resumes_from_its_compact_state() {
    let body = data(4 * MIB, 62);
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("in-order-resume");
    let engine = EngineHandle::start(settings()).unwrap();
    let s = DownloadSpec { sequential: true, ..spec(server.url("/series.mkv"), &dir, 4) };
    engine.send(Command::Add { id: 1, spec: s, paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 2 * MIB as u64).await;
    engine.send(Command::Pause(1));
    watch(&engine, &mut seen, |s| s.status == Some(Status::Paused)).await;
    let path = seen.path.clone().unwrap();
    let saved = state::load(&state::state_path(&path)).unwrap();
    assert!(saved.segments.len() <= 6, "the resume file kept {} segments", saved.segments.len());
    engine.send(Command::Resume(1));
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let served = server.state.bytes_served.load(Ordering::SeqCst);
    assert!(served < (body.len() as u64) * 5 / 4, "resume refetched too much: {served}");
}

#[tokio::test]
async fn a_checksum_given_while_downloading_is_checked_at_the_end() {
    let body = data(2 * MIB, 70);
    let right = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let server =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let dir = temp_dir("late-checksum");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/wrong.iso"), &dir, 2), paused: false });
    engine.send(Command::Add { id: 2, spec: spec(server.url("/right.iso"), &dir, 2), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > 0).await;
    engine.send(Command::SetChecksum { id: 1, checksum: Checksum::parse(&"0".repeat(64)) });
    engine.send(Command::SetChecksum { id: 2, checksum: Checksum::parse(&right) });
    let events = engine.events();
    let (mut one, mut two) = (None, None);
    let deadline = Instant::now() + Duration::from_secs(20);
    while one.is_none() || two.is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        if let Event::Status { id, status } = tokio::time::timeout(left, events.recv()).await.unwrap().unwrap() {
            let done = matches!(status, Status::Completed { .. } | Status::Failed { .. });
            match id {
                1 if done => one = Some(status),
                2 if done => two = Some(status),
                _ => {}
            }
        }
    }
    assert!(matches!(one, Some(Status::Failed { kind: ErrorKind::Corrupt, .. })), "{one:?}");
    assert!(matches!(two, Some(Status::Completed { .. })), "{two:?}");
}

fn mirrored(main: &Server, mirrors: Vec<String>, dir: &Path) -> DownloadSpec {
    DownloadSpec { mirrors, ..spec(main.url("/file.bin"), dir, 4) }
}

#[tokio::test]
async fn mirrors_share_the_work() {
    let body = data(4 * MIB, 30);
    let opts = || Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() };
    let main = Server::start(body.clone(), opts()).await;
    let mirror = Server::start(body.clone(), opts()).await;
    let dir = temp_dir("mirrors");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: mirrored(&main, vec![mirror.url("/copy/file.bin")], &dir), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(seen.mirrors, Some((1, Vec::new())));
    // Both served a real share of the file, not only the compared sample.
    let (a, b) = (main.state.bytes_served.load(Ordering::SeqCst), mirror.state.bytes_served.load(Ordering::SeqCst));
    assert!(a > MIB as u64 && b > MIB as u64, "main {a}, mirror {b}");
}

#[tokio::test]
async fn mirrors_of_another_file_are_left_out() {
    let body = data(2 * MIB, 31);
    let ranged = || Options { ranges: true, ..Default::default() };
    let main = Server::start(body.clone(), ranged()).await;
    let shorter = Server::start(body[..MIB].to_vec(), ranged()).await;
    // Another file of the same size: the samples are taken at random, so it differs everywhere.
    let other = Server::start(data(2 * MIB, 99), ranged()).await;
    let whole_only = Server::start(body.clone(), Options { send_length: true, ..Default::default() }).await;
    let mirrors = vec![
        shorter.url("/file.bin"),
        other.url("/file.bin"),
        whole_only.url("/file.bin"),
        "sftp://mirror.example/file.bin".to_string(),
        main.url("/file.bin"),
    ];
    let dir = temp_dir("mirrors-bad");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: mirrored(&main, mirrors, &dir), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let (used, dropped) = seen.mirrors.clone().expect("mirrors were checked");
    assert_eq!(used, 0);
    let issues: Vec<_> = dropped.iter().map(|(_, issue)| issue.clone()).collect();
    // The main link itself is not a mirror of its own.
    assert_eq!(
        issues,
        [MirrorIssue::OtherSize, MirrorIssue::OtherContent, MirrorIssue::NoRanges, MirrorIssue::BadLink],
        "{dropped:?}"
    );
}

#[tokio::test]
async fn a_mirror_that_starts_failing_is_dropped() {
    let body = data(4 * MIB, 32);
    let opts = || Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() };
    let main = Server::start(body.clone(), opts()).await;
    // Its answers break off after 256 KiB, so its connections come back with new requests.
    let mirror = Server::start(body.clone(), Options { drop_count: 1000, drop_after: 256 * 1024, ..opts() }).await;
    let dir = temp_dir("mirrors-fail");
    let engine = EngineHandle::start(settings()).unwrap();
    let link = mirror.url("/signed/file.bin");
    engine.send(Command::Add { id: 1, spec: mirrored(&main, vec![link.clone()], &dir), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.mirrors.is_some() && s.downloaded > MIB as u64).await;
    // The mirror's links expire: it answers 403 from now on, and the main link finishes alone.
    mirror.state.expired.store(true, Ordering::SeqCst);
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let (used, dropped) = seen.mirrors.clone().unwrap();
    assert_eq!(used, 0);
    assert!(matches!(dropped.as_slice(), [(l, MirrorIssue::Failed(_))] if *l == link), "{dropped:?}");
}

#[tokio::test]
async fn a_mirror_that_sends_other_bytes_later_is_caught_at_the_end() {
    let body = data(4 * MIB, 33);
    let opts = || Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() };
    let main = Server::start(body.clone(), opts()).await;
    let mirror = Server::start(body.clone(), opts()).await;
    let dir = temp_dir("mirrors-liar");
    let engine = EngineHandle::start(settings()).unwrap();
    let link = mirror.url("/file.bin");
    engine.send(Command::Add { id: 1, spec: mirrored(&main, vec![link.clone()], &dir), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.mirrors.is_some()).await;
    // It passed the checks; from now on it sends other bytes under the same ETag.
    mirror.replace(data(4 * MIB, 77), "\"v1\"");
    watch(&engine, &mut seen, finished).await;
    assert!(
        matches!(&seen.status, Some(Status::Failed { kind: ErrorKind::MirrorMismatch, message, .. }) if *message == link),
        "{:?}",
        seen.status
    );
    // Resuming fetches the mirror's parts again, from the main link only: the engine no longer asks that mirror.
    let asked = mirror.state.requests.load(Ordering::SeqCst);
    engine.send(Command::Resume(1));
    seen.status = None;
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(mirror.state.requests.load(Ordering::SeqCst), asked);
}

#[tokio::test]
async fn mirror_data_from_before_a_pause_is_checked_too() {
    let body = data(4 * MIB, 34);
    let opts = || Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() };
    let main = Server::start(body.clone(), opts()).await;
    let mirror = Server::start(body.clone(), opts()).await;
    let dir = temp_dir("mirrors-pause");
    let engine = EngineHandle::start(settings()).unwrap();
    let link = mirror.url("/file.bin");
    engine.send(Command::Add { id: 1, spec: mirrored(&main, vec![link.clone()], &dir), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.mirrors.is_some()).await;
    mirror.replace(data(4 * MIB, 78), "\"v1\"");
    watch(&engine, &mut seen, |s| s.downloaded > 2 * MIB as u64).await;
    engine.send(Command::Pause(1));
    watch(&engine, &mut seen, |s| s.status == Some(Status::Paused)).await;
    // After the pause the mirror no longer passes the check; what it wrote before is still compared at the end.
    engine.send(Command::Resume(1));
    seen.status = None;
    watch(&engine, &mut seen, finished).await;
    assert!(
        matches!(&seen.status, Some(Status::Failed { kind: ErrorKind::MirrorMismatch, message, .. }) if *message == link),
        "{:?}",
        seen.status
    );
    engine.send(Command::Resume(1));
    seen.status = None;
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
}

async fn ftp_download(url: String, dir: &Path, connections: usize, settings: Settings) -> Seen {
    let engine = EngineHandle::start(settings).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(url, dir, connections), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    seen
}

#[tokio::test]
async fn ftp_files_come_in_segments() {
    let body = data(4 * MIB, 40);
    let opts = FtpOptions { rest: true, throttle: Some(2 * MIB as u64), ..Default::default() };
    let server = FtpServer::start(body.clone(), opts).await;
    let dir = temp_dir("ftp");
    let seen = ftp_download(server.url("/pub/file.iso", None), &dir, 4, settings()).await;
    let path = completed_path(&seen);
    assert_eq!(path, dir.join("file.iso"));
    assert_eq!(sha(&std::fs::read(&path).unwrap()), sha(&body));
    assert_eq!(seen.resumable, Some(true));
    assert!(server.state.max_active.load(Ordering::SeqCst) >= 2, "segments were not fetched in parallel");
    // Anonymous login, binary mode, and each segment from its own offset.
    let commands = server.state.commands.lock().unwrap().clone();
    assert!(commands.iter().any(|c| c == "USER anonymous") && commands.iter().any(|c| c == "TYPE I"));
    assert!(commands.iter().any(|c| c.starts_with("REST ") && c != "REST 0"), "{commands:?}");
}

#[tokio::test]
async fn ftp_without_rest_uses_one_connection() {
    let body = data(MIB + 77, 41);
    let server = FtpServer::start(body.clone(), FtpOptions::default()).await;
    let dir = temp_dir("ftp-norest");
    let seen = ftp_download(server.url("/one.bin", None), &dir, 4, settings()).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(seen.resumable, Some(false));
    assert_eq!(server.state.max_active.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn ftp_logs_in_with_the_links_name_and_password() {
    let body = data(MIB, 42);
    let opts = FtpOptions { rest: true, login: Some(("me".into(), "p@ss".into())), ..Default::default() };
    let server = FtpServer::start(body.clone(), opts).await;
    let dir = temp_dir("ftp-login");
    let seen = ftp_download(server.url("/f.bin", Some("me:p%40ss")), &dir, 2, settings()).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));

    let seen = ftp_download(server.url("/g.bin", Some("me:wrong")), &dir, 2, settings()).await;
    assert!(matches!(seen.status, Some(Status::Failed { code: Some(530), .. })), "{:?}", seen.status);
}

#[tokio::test]
async fn a_missing_ftp_file_is_not_found() {
    let server = FtpServer::start(data(1000, 43), FtpOptions::default()).await;
    let dir = temp_dir("ftp-missing");
    let seen = ftp_download(server.url("/missing.bin", None), &dir, 1, settings()).await;
    assert!(
        matches!(seen.status, Some(Status::Failed { kind: ErrorKind::Http, code: Some(404), .. })),
        "{:?}",
        seen.status
    );
}

#[tokio::test]
async fn ftp_never_goes_around_a_manual_proxy() {
    let server = FtpServer::start(data(1000, 44), FtpOptions::default()).await;
    let dir = temp_dir("ftp-proxy");
    let proxy =
        Proxy::Manual { kind: ProxyKind::Socks5, host: "127.0.0.1".into(), port: 9, username: None, password: None };
    let seen = ftp_download(server.url("/f.bin", None), &dir, 1, Settings { proxy, ..settings() }).await;
    assert!(matches!(seen.status, Some(Status::Failed { kind: ErrorKind::ProxyUnsupported, .. })), "{:?}", seen.status);
    assert_eq!(server.state.logins.load(Ordering::SeqCst), 0, "it connected around the proxy");
}

#[tokio::test]
async fn an_ftp_server_that_limits_connections_still_finishes() {
    let body = data(3 * MIB, 45);
    let opts =
        FtpOptions { rest: true, throttle: Some(2 * MIB as u64), max_connections: Some(2), ..Default::default() };
    let server = FtpServer::start(body.clone(), opts).await;
    let dir = temp_dir("ftp-limit");
    let seen = ftp_download(server.url("/f.bin", None), &dir, 6, settings()).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert!(server.state.refused.load(Ordering::SeqCst) > 0, "the limit was never hit");
}

#[tokio::test]
async fn an_ftp_mirror_helps_an_http_download() {
    let body = data(4 * MIB, 46);
    let main =
        Server::start(body.clone(), Options { ranges: true, throttle: Some(MIB as u64), ..Default::default() }).await;
    let mirror =
        FtpServer::start(body.clone(), FtpOptions { rest: true, throttle: Some(MIB as u64), ..Default::default() })
            .await;
    let dir = temp_dir("ftp-mirror");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add {
        id: 1,
        spec: mirrored(&main, vec![mirror.url("/file.bin", None)], &dir),
        paused: false,
    });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    assert_eq!(seen.mirrors, Some((1, Vec::new())));
    assert!(mirror.state.bytes_served.load(Ordering::SeqCst) > MIB as u64);
}

#[tokio::test]
async fn a_paused_ftp_download_continues_where_it_stopped() {
    let body = data(4 * MIB, 47);
    let opts = FtpOptions { rest: true, throttle: Some(MIB as u64), ..Default::default() };
    let server = FtpServer::start(body.clone(), opts).await;
    let dir = temp_dir("ftp-resume");
    let engine = EngineHandle::start(settings()).unwrap();
    engine.send(Command::Add { id: 1, spec: spec(server.url("/r.bin", None), &dir, 4), paused: false });
    let mut seen = Seen::default();
    watch(&engine, &mut seen, |s| s.downloaded > MIB as u64).await;
    engine.send(Command::Pause(1));
    watch(&engine, &mut seen, |s| s.status == Some(Status::Paused)).await;
    engine.send(Command::Resume(1));
    watch(&engine, &mut seen, finished).await;
    assert_eq!(sha(&std::fs::read(completed_path(&seen)).unwrap()), sha(&body));
    let served = server.state.bytes_served.load(Ordering::SeqCst);
    assert!(served < (body.len() as u64) * 3 / 2, "resume fetched too much again: {served}");
}
