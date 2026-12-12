//! Native messaging host: the browser extension talks to this process over stdin/stdout (4-byte length + JSON).
//!
//! A download request is written to a private file and handed to the running app (started by D-Bus activation if
//! needed) through its `add-request` action. Cookies travel in that file, never on a command line. A request is a
//! file link (`download`) or a page with a video on it (`video`), which opens the add dialog with the video options.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;

use gtk::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};

use crate::add_dialog::download_url;
use crate::browser::{FIREFOX_EXTENSION_ID, HOST_NAME};
use crate::config::{APP_ID, VERSION};

/// Largest message we accept from the browser.
const MAX_MESSAGE: u32 = 1 << 20;

/// What the extension sends for a download.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Request {
    pub url: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub referrer: Option<String>,
    #[serde(default)]
    pub cookies: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    /// A page with a video on it, to fetch with yt-dlp, rather than a file.
    #[serde(default)]
    pub video: bool,
}

impl Request {
    pub const PREFIX: &'static str = "ferry-request-";

    /// Private folder for request files, visible to every instance of the app (also inside Flatpak).
    pub fn dir() -> PathBuf {
        glib::user_cache_dir().join("ferry").join("requests")
    }

    /// Headers for the download: referrer, cookies and user agent of the browser session.
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut h = Vec::new();
        if let Some(r) = self.referrer.as_ref().filter(|r| !r.is_empty()) {
            h.push(("Referer".into(), r.clone()));
        }
        if let Some(c) = self.cookies.as_ref().filter(|c| !c.is_empty()) {
            h.push(("Cookie".into(), c.clone()));
        }
        if let Some(ua) = self.user_agent.as_ref().filter(|u| !u.is_empty()) {
            h.push(("User-Agent".into(), ua.clone()));
        }
        h
    }
}

/// Chromium passes the extension origin, Firefox the manifest path and the extension id; `--native-host` is there for
/// testing by hand.
pub fn is_native_host_call(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| {
        a == "--native-host"
            || a.starts_with("chrome-extension://")
            || a == FIREFOX_EXTENSION_ID
            || a.ends_with(&format!("{HOST_NAME}.json"))
    })
}

pub fn run() -> glib::ExitCode {
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    while let Ok(Some(message)) = read_message(&mut stdin) {
        let reply = handle(&message);
        if write_message(&mut stdout, &reply).is_err() {
            break;
        }
    }
    glib::ExitCode::SUCCESS
}

fn handle(message: &serde_json::Value) -> serde_json::Value {
    match message.get("type").and_then(|t| t.as_str()) {
        Some("ping") => serde_json::json!({ "ok": true, "version": VERSION }),
        Some(kind @ ("download" | "video")) => match forward(message, kind == "video") {
            Ok(()) => serde_json::json!({ "ok": true }),
            Err(e) => serde_json::json!({ "ok": false, "error": e }),
        },
        _ => serde_json::json!({ "ok": false, "error": "unknown message" }),
    }
}

fn forward(message: &serde_json::Value, video: bool) -> Result<(), String> {
    let mut request: Request = serde_json::from_value(message.clone()).map_err(|e| e.to_string())?;
    request.video = video;
    if download_url(&request.url).is_none() {
        return Err("not an http(s) link".into());
    }
    let path = write_request(&request).map_err(|e| e.to_string())?;
    let path_text = path.to_string_lossy().into_owned();
    match activate_action(&path_text) {
        Ok(()) => Ok(()),
        // No D-Bus activation (AppImage, or a build run from the source tree): start the app directly.
        Err(_) => std::process::Command::new(crate::config::launcher().map_err(|e| e.to_string())?)
            .args(["--request", &path_text])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string()),
    }
}

fn write_request(request: &Request) -> std::io::Result<PathBuf> {
    let dir = Request::dir();
    std::fs::create_dir_all(&dir)?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let path = dir.join(format!("{}{}-{nanos}.json", Request::PREFIX, std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(&path)?;
    f.write_all(&serde_json::to_vec(request).map_err(std::io::Error::other)?)?;
    Ok(path)
}

/// Calls `org.freedesktop.Application.ActivateAction("add-request", [path])` on the app; the session bus starts it
/// when it is not running.
fn activate_action(path: &str) -> Result<(), glib::Error> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let object_path = format!("/{}", APP_ID.replace('.', "/"));
    let params = ("add-request", vec![path.to_variant()], HashMap::<String, glib::Variant>::new()).to_variant();
    bus.call_sync(
        Some(APP_ID),
        &object_path,
        "org.freedesktop.Application",
        "ActivateAction",
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        15_000,
        gio::Cancellable::NONE,
    )?;
    Ok(())
}

fn read_message(input: &mut impl Read) -> std::io::Result<Option<serde_json::Value>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_ne_bytes(len);
    if len > MAX_MESSAGE {
        return Err(std::io::Error::other("message too large"));
    }
    let mut body = vec![0u8; len as usize];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(std::io::Error::other)
}

fn write_message(output: &mut impl Write, value: &serde_json::Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    output.write_all(&(body.len() as u32).to_ne_bytes())?;
    output.write_all(&body)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_round_trip() {
        let mut buf = Vec::new();
        write_message(&mut buf, &serde_json::json!({"type": "ping"})).unwrap();
        let back = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(back["type"], "ping");
        assert!(read_message(&mut [].as_slice()).unwrap().is_none());
    }

    #[test]
    fn detects_browser_calls() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(is_native_host_call(&s(&["ferry", "chrome-extension://abc/"])));
        assert!(is_native_host_call(&s(&["ferry", "/x/io.github.codesxlab.ferry.json", "ferry@codesxlab.github.io"])));
        assert!(!is_native_host_call(&s(&["ferry", "https://example.com/a.iso"])));
    }

    #[test]
    fn headers_skip_empty_values() {
        let r = Request {
            url: "https://a/x".into(),
            cookies: Some(String::new()),
            referrer: Some("https://a/".into()),
            ..Default::default()
        };
        assert_eq!(r.headers(), vec![("Referer".to_string(), "https://a/".to_string())]);
    }
}
