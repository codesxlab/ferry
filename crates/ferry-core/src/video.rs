//! Videos from web pages, through yt-dlp run as a separate program.
//!
//! yt-dlp finds the media behind a page (YouTube and many other sites), picks the formats and, with ffmpeg, joins
//! video and sound. Ferry starts it with a fixed output template and reads its progress lines; pausing stops the
//! program, and yt-dlp continues its `.part` file the next time.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::download::{JobContext, JobNote, Outcome};
use crate::engine::{Event, Proxy, ProxyKind};
use crate::error::{Error, Result};
use crate::segments::SegmentView;

/// How a video is fetched. Saved with the download, so it continues the same way after a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoRequest {
    pub quality: VideoQuality,
    /// The whole playlist when the link is one, else only the video it points at.
    #[serde(default)]
    pub playlist: bool,
    /// Subtitle languages to save next to the video (`en,de`, `all`), if any.
    #[serde(default)]
    pub subtitles: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum VideoQuality {
    /// The best video with the best sound.
    #[default]
    Best,
    /// The best video at most this many lines high (1080, 720, …).
    MaxHeight(u32),
    /// Sound only: as the site has it, or converted to MP3 when ffmpeg is there.
    Audio,
}

/// Lines Ferry asks yt-dlp to print, so they can be told apart from its other output.
const PROGRESS: &str = "FERRY-PROGRESS";
const NAME: &str = "FERRY-NAME";
const DONE: &str = "FERRY-DONE";

/// Everything the yt-dlp command line is built from.
#[derive(Clone, Copy)]
pub(crate) struct Invocation<'a> {
    pub url: &'a str,
    pub dir: &'a Path,
    pub request: &'a VideoRequest,
    pub ffmpeg: Option<&'a Path>,
    /// The JavaScript runtime yt-dlp runs YouTube's player code with.
    pub deno: Option<&'a Path>,
    pub connections: usize,
    /// Bytes per second, 0 = unlimited.
    pub rate: u64,
    /// Direct connections, even when the environment names a proxy.
    pub no_proxy: bool,
    /// A private yt-dlp config file with the manual proxy (its password stays off the command line).
    pub config: Option<&'a Path>,
    /// A private cookies file scoped to the page's own host.
    pub cookies: Option<&'a Path>,
    /// Browser headers; only Referer and User-Agent are passed on as headers.
    pub headers: &'a [(String, String)],
}

/// Headers yt-dlp may send anywhere, also after a redirect to another site. Cookies go through a cookies file
/// scoped to the page's host instead, and logins are never passed on.
const PASSED_HEADERS: [&str; 2] = ["referer", "user-agent"];

/// The yt-dlp command line for a download.
pub(crate) fn arguments(inv: &Invocation) -> Vec<String> {
    let Invocation { url, dir, request, ffmpeg, deno, connections, rate, no_proxy, config, cookies, headers } = *inv;
    let mut a: Vec<String> =
        ["--newline", "--no-colors", "--progress", "--no-simulate", "--continue", "--no-mtime", "--progress-template"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    a.push(format!(
        "download:{PROGRESS} %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.speed)s"
    ));
    a.extend(["--print".into(), format!("before_dl:{NAME} %(filename)s")]);
    a.extend(["--print".into(), format!("after_move:{DONE} %(filepath)s")]);
    a.extend(["-o".into(), dir.join("%(title).150B [%(id)s].%(ext)s").to_string_lossy().into_owned()]);
    let joins = ffmpeg.is_some();
    let format = match request.quality {
        VideoQuality::Best if joins => "bv*+ba/b".to_string(),
        VideoQuality::Best => "b".to_string(),
        VideoQuality::MaxHeight(h) if joins => format!("bv*[height<={h}]+ba/b[height<={h}]/b"),
        VideoQuality::MaxHeight(h) => format!("b[height<={h}]/b"),
        VideoQuality::Audio if joins => "ba/b".to_string(),
        VideoQuality::Audio => "ba[ext=m4a]/ba/b".to_string(),
    };
    a.extend(["-f".into(), format]);
    if request.quality == VideoQuality::Audio && joins {
        a.extend(["-x".into(), "--audio-format".into(), "mp3".into()]);
    }
    if let Some(f) = ffmpeg {
        a.extend(["--ffmpeg-location".into(), f.to_string_lossy().into_owned()]);
    }
    if let Some(d) = deno {
        a.extend(["--js-runtimes".into(), format!("deno:{}", d.to_string_lossy())]);
    }
    a.extend(["--concurrent-fragments".into(), connections.clamp(1, 32).to_string()]);
    if rate > 0 {
        a.extend(["--limit-rate".into(), rate.to_string()]);
    }
    a.push(if request.playlist { "--yes-playlist" } else { "--no-playlist" }.into());
    if let Some(langs) = request.subtitles.as_deref().filter(|l| !l.trim().is_empty()) {
        a.extend(["--write-subs".into(), "--sub-langs".into(), langs.trim().to_string()]);
    }
    if no_proxy {
        a.extend(["--proxy".into(), String::new()]);
    }
    if let Some(c) = config {
        a.extend(["--config-locations".into(), c.to_string_lossy().into_owned()]);
    }
    if let Some(c) = cookies {
        a.extend(["--cookies".into(), c.to_string_lossy().into_owned()]);
    }
    for (name, value) in headers.iter().filter(|(n, _)| PASSED_HEADERS.contains(&n.to_ascii_lowercase().as_str())) {
        a.extend(["--add-header".into(), format!("{name}:{value}")]);
    }
    // The link last, after "--", so it can never be read as an option.
    a.extend(["--".into(), url.to_string()]);
    a
}

/// What one line of yt-dlp's output tells.
#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    Progress { downloaded: u64, total: Option<u64>, speed: u64 },
    Name(PathBuf),
    Done(PathBuf),
    Other,
}

pub(crate) fn parse_line(line: &str) -> Line {
    let number = |s: Option<&str>| s.and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0);
    if let Some(rest) = line.strip_prefix(PROGRESS) {
        let mut parts = rest.split_whitespace();
        let downloaded = number(parts.next()).unwrap_or(0.0) as u64;
        let total = number(parts.next());
        let estimate = number(parts.next());
        let speed = number(parts.next()).unwrap_or(0.0) as u64;
        return Line::Progress { downloaded, total: total.or(estimate).map(|t| t as u64), speed };
    }
    if let Some(rest) = line.strip_prefix(NAME) {
        return Line::Name(PathBuf::from(rest.trim()));
    }
    if let Some(rest) = line.strip_prefix(DONE) {
        return Line::Done(PathBuf::from(rest.trim()));
    }
    Line::Other
}

pub(crate) async fn run(ctx: JobContext, request: VideoRequest) -> Outcome {
    match run_inner(&ctx, &request).await {
        Ok(outcome) => outcome,
        Err(Error::Stopped) => Outcome::Stopped,
        Err(e) => Outcome::Failed(e),
    }
}

async fn run_inner(ctx: &JobContext, request: &VideoRequest) -> Result<Outcome> {
    let host = ferry_host(&ctx.spec.url);
    // A video is saved where its type goes (Videos, or Music for sound only).
    let probe_name = if request.quality == VideoQuality::Audio { "a.mp3" } else { "a.mp4" };
    let dir = match ctx.spec.resume_path.as_deref().and_then(Path::parent) {
        Some(d) => d.to_path_buf(),
        None => ctx.spec.dirs.dir_for(probe_name),
    };
    std::fs::create_dir_all(&dir)?;
    let program = ctx.settings.ytdlp.clone().unwrap_or_else(|| PathBuf::from("yt-dlp"));
    // Removed when this function returns, whatever happens.
    let private = Private::create(ctx.id, &ctx.settings.proxy, &ctx.spec.url, &ctx.spec.headers)?;
    let args = arguments(&Invocation {
        url: &ctx.spec.url,
        dir: &dir,
        request,
        ffmpeg: ctx.settings.ffmpeg.as_deref(),
        deno: ctx.settings.deno.as_deref(),
        connections: ctx.target.load(std::sync::atomic::Ordering::SeqCst),
        rate: ctx.spec.rate.max(ctx.settings.global_rate),
        no_proxy: ctx.settings.proxy == Proxy::None,
        config: private.config.as_deref(),
        cookies: private.cookies.as_deref(),
        headers: &ctx.spec.headers,
    });
    let mut child = Command::new(&program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => Error::ToolMissing("yt-dlp"),
            _ => Error::Io(e),
        })?;
    let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
    let stderr = child.stderr.take().expect("piped stderr");
    // The last error lines, for the message when it fails.
    let errors = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut kept: Vec<String> = Vec::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.starts_with("ERROR") || kept.is_empty() {
                kept.push(line);
            }
            if kept.len() > 5 {
                kept.remove(0);
            }
        }
        kept
    });

    let mut current: Option<PathBuf> = None;
    let mut finished: Vec<PathBuf> = Vec::new();
    let mut last_emit = tokio::time::Instant::now() - Duration::from_secs(1);
    loop {
        let line = tokio::select! {
            _ = ctx.cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(Error::Stopped);
            }
            l = stdout.next_line() => l?,
        };
        let Some(line) = line else { break };
        match parse_line(&line) {
            Line::Progress { downloaded, total, speed } => {
                if last_emit.elapsed() >= ctx.settings.progress_interval {
                    last_emit = tokio::time::Instant::now();
                    let _ = ctx.events.try_send(progress_event(ctx, downloaded, total, speed));
                }
            }
            Line::Name(path) => {
                if current.as_ref() != Some(&path) {
                    let _ = ctx.notes.send((ctx.id, JobNote::Resolved(path.clone())));
                    let _ = ctx.events.try_send(Event::Resolved {
                        id: ctx.id,
                        path: path.clone(),
                        size: None,
                        resumable: true,
                        host: host.clone(),
                    });
                    current = Some(path);
                }
            }
            Line::Done(path) => finished.push(path),
            Line::Other => {}
        }
    }
    let status = child.wait().await?;
    let errors = errors.await.unwrap_or_default();
    if !status.success() {
        let message = errors
            .iter()
            .rev()
            .find(|l| l.starts_with("ERROR"))
            .or(errors.last())
            .map(|l| l.trim_start_matches("ERROR:").trim().to_string())
            .unwrap_or_else(|| format!("yt-dlp stopped ({status})"));
        return Err(Error::Tool(message));
    }
    // A playlist ends in its folder; a single video in its file.
    let path = match finished.as_slice() {
        [one] => one.clone(),
        [] => current.unwrap_or(dir),
        _ => dir,
    };
    let size = std::fs::metadata(&path).map(|m| if m.is_file() { m.len() } else { 0 }).unwrap_or(0);
    Ok(Outcome::Completed { path, size, verified: None, cut_short: false })
}

/// Files only this user can read, for what must not appear on yt-dlp's command line: the manual proxy (with its
/// password) and the browser's cookies, limited to the page's own host. Deleted when dropped.
struct Private {
    dir: PathBuf,
    config: Option<PathBuf>,
    cookies: Option<PathBuf>,
}

impl Private {
    fn create(id: u64, proxy: &Proxy, url: &str, headers: &[(String, String)]) -> Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let config_text = proxy_config(proxy);
        let cookie_text = cookie_file(url, headers);
        let mut this = Private { dir: PathBuf::new(), config: None, cookies: None };
        if config_text.is_none() && cookie_text.is_none() {
            return Ok(this);
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("ferry-video-{}-{id}-{stamp}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        this.dir = dir.clone();
        let write = |name: &str, text: &str| -> Result<PathBuf> {
            let path = dir.join(name);
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
            f.write_all(text.as_bytes())?;
            Ok(path)
        };
        if let Some(text) = config_text {
            this.config = Some(write("config", &text)?);
        }
        if let Some(text) = cookie_text {
            this.cookies = Some(write("cookies.txt", &text)?);
        }
        Ok(this)
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        if !self.dir.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// A yt-dlp config file that sets the manual proxy, user and password percent-encoded.
fn proxy_config(proxy: &Proxy) -> Option<String> {
    let Proxy::Manual { kind, host, port, username, password } = proxy else { return None };
    let scheme = match kind {
        ProxyKind::Http => "http",
        ProxyKind::Socks5 => "socks5h",
    };
    let enc = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
    let auth = match username.as_deref().filter(|u| !u.is_empty()) {
        Some(u) => format!("{}:{}@", enc(u), enc(password.as_deref().unwrap_or(""))),
        None => String::new(),
    };
    let url = format!("{scheme}://{auth}{}:{port}", host.trim());
    // Shell-like quoting, as yt-dlp reads its config files.
    Some(format!("--proxy '{}'\n", url.replace('\'', "'\"'\"'")))
}

/// The page's cookies in the Netscape format, for its own host only (no subdomains, no other site).
fn cookie_file(url: &str, headers: &[(String, String)]) -> Option<String> {
    let link = crate::http::parse_link(url)?;
    let header = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("cookie"))?;
    let secure = if link.https { "TRUE" } else { "FALSE" };
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for pair in header.1.split(';') {
        let Some((name, value)) = pair.trim().split_once('=') else { continue };
        let bad = |s: &str| s.len() > 4096 || s.contains(['\t', '\n', '\r']);
        if name.trim().is_empty() || bad(name) || bad(value) {
            continue;
        }
        out.push_str(&format!("{}\tFALSE\t/\t{secure}\t0\t{}\t{}\n", link.host, name.trim(), value.trim()));
    }
    out.lines().nth(1).is_some().then_some(out)
}

fn progress_event(ctx: &JobContext, downloaded: u64, total: Option<u64>, speed: u64) -> Event {
    Event::Progress {
        id: ctx.id,
        downloaded,
        size: total,
        speed,
        connections: 1,
        segments: total
            .map(|t| vec![SegmentView { start: 0, end: t, pos: downloaded.min(t), busy: true, speed }])
            .unwrap_or_default(),
    }
}

fn ferry_host(url: &str) -> String {
    crate::http::parse_link(url).map(|l| l.host).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_progress_names_and_results() {
        assert_eq!(
            parse_line("FERRY-PROGRESS 1024 4096 NA 512.5"),
            Line::Progress { downloaded: 1024, total: Some(4096), speed: 512 }
        );
        assert_eq!(
            parse_line("FERRY-PROGRESS 10 NA 2000.0 NA"),
            Line::Progress { downloaded: 10, total: Some(2000), speed: 0 }
        );
        assert_eq!(parse_line("FERRY-NAME /d/A [x].webm"), Line::Name("/d/A [x].webm".into()));
        assert_eq!(parse_line("FERRY-DONE /d/A [x].mkv"), Line::Done("/d/A [x].mkv".into()));
        assert_eq!(parse_line("[youtube] Extracting URL"), Line::Other);
    }

    fn args(url: &str, request: &VideoRequest, ffmpeg: Option<&Path>) -> Vec<String> {
        arguments(&Invocation {
            url,
            dir: Path::new("/d"),
            request,
            ffmpeg,
            deno: None,
            connections: 4,
            rate: 0,
            no_proxy: true,
            config: None,
            cookies: None,
            headers: &[],
        })
    }

    #[test]
    fn secrets_stay_off_the_command_line() {
        let headers = vec![
            ("Cookie".to_string(), "sid=s3cret; theme=dark".to_string()),
            ("Authorization".to_string(), "Basic dXNlcjpwYXNz".to_string()),
            ("Referer".to_string(), "https://video.example/".to_string()),
        ];
        let a = arguments(&Invocation {
            url: "https://video.example/watch",
            dir: Path::new("/d"),
            request: &VideoRequest::default(),
            ffmpeg: None,
            deno: None,
            connections: 1,
            rate: 0,
            no_proxy: false,
            config: None,
            cookies: None,
            headers: &headers,
        });
        let line = a.join(" ");
        assert!(!line.contains("s3cret") && !line.contains("Basic"), "{line}");
        assert!(line.contains("Referer:https://video.example/"));

        let cookies = cookie_file("https://video.example/watch", &headers).unwrap();
        assert!(cookies.contains("video.example\tFALSE\t/\tTRUE\t0\tsid\ts3cret"));
        assert!(cookies.contains("\ttheme\tdark"));

        let proxy = Proxy::Manual {
            kind: ProxyKind::Http,
            host: "proxy.example".into(),
            port: 3128,
            username: Some("me".into()),
            password: Some("p@ss'word".into()),
        };
        let config = proxy_config(&proxy).unwrap();
        assert!(config.starts_with("--proxy 'http://me:p%40ss%27word@proxy.example:3128'"), "{config}");
    }

    #[test]
    fn the_link_comes_last_after_a_separator() {
        let a = args("--exec=evil", &VideoRequest::default(), None);
        assert_eq!(&a[a.len() - 2..], &["--".to_string(), "--exec=evil".to_string()]);
    }

    #[test]
    fn formats_follow_ffmpeg() {
        let req = VideoRequest { quality: VideoQuality::MaxHeight(720), ..Default::default() };
        let with = args("u", &req, Some(Path::new("/f")));
        assert!(with.windows(2).any(|w| w[0] == "-f" && w[1] == "bv*[height<=720]+ba/b[height<=720]/b"));
        let without = args("u", &req, None);
        assert!(without.windows(2).any(|w| w[0] == "-f" && w[1] == "b[height<=720]/b"));
        let audio = VideoRequest { quality: VideoQuality::Audio, ..Default::default() };
        let mp3 = args("u", &audio, Some(Path::new("/f")));
        assert!(mp3.windows(2).any(|w| w[0] == "--audio-format" && w[1] == "mp3"));
    }

    #[test]
    fn deno_is_named_with_its_path() {
        let mut inv = Invocation {
            url: "u",
            dir: Path::new("/d"),
            request: &VideoRequest::default(),
            ffmpeg: None,
            deno: Some(Path::new("/data/tools/deno")),
            connections: 1,
            rate: 0,
            no_proxy: true,
            config: None,
            cookies: None,
            headers: &[],
        };
        let a = arguments(&inv);
        assert!(a.windows(2).any(|w| w[0] == "--js-runtimes" && w[1] == "deno:/data/tools/deno"));
        inv.deno = None;
        assert!(!arguments(&inv).contains(&"--js-runtimes".to_string()));
    }
}
