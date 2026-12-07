//! The download list on disk (`~/.local/share/ferry/downloads.json`), so it survives a restart.
//!
//! Request headers from the browser (cookies) are deliberately not stored.

use std::io::Write;
use std::path::PathBuf;

use gtk::glib;
use serde::{Deserialize, Serialize};

use crate::download_object::{DownloadObject, DownloadState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredState {
    /// Was running or waiting when the app closed: continues automatically.
    Queued,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredDownload {
    pub id: u64,
    pub url: String,
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub downloaded: u64,
    pub state: StoredState,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub added: i64,
    #[serde(default)]
    pub finished: i64,
    #[serde(default)]
    pub host: String,
    /// 0 = the default from the settings.
    #[serde(default)]
    pub connections: u32,
    /// 0 = the main queue.
    #[serde(default)]
    pub queue: u32,
    /// How a video page is fetched with yt-dlp; absent for ordinary downloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<ferry_core::VideoRequest>,
    /// Fetched in order from the front.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sequential: bool,
    /// What the finished file is checked against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<ferry_core::Checksum>,
    /// The finished file matched its checksum.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verified: bool,
    /// Other links to the same file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    downloads: Vec<StoredDownload>,
}

fn file_path() -> PathBuf {
    glib::user_data_dir().join("ferry").join("downloads.json")
}

pub fn load() -> Vec<StoredDownload> {
    std::fs::read(file_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<StoreFile>(&bytes).ok())
        .map(|f| f.downloads)
        .unwrap_or_default()
}

pub fn save(downloads: &[StoredDownload]) -> std::io::Result<()> {
    let path = file_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        let data = StoreFile { version: 1, downloads: downloads.to_vec() };
        f.write_all(&serde_json::to_vec_pretty(&data).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
    }
    std::fs::rename(tmp, path)
}

impl StoredDownload {
    pub fn from_object(o: &DownloadObject) -> Self {
        let state = match o.state() {
            DownloadState::Queued | DownloadState::Downloading => StoredState::Queued,
            DownloadState::Paused => StoredState::Paused,
            DownloadState::Completed => StoredState::Completed,
            DownloadState::Failed => StoredState::Failed,
            DownloadState::Cancelled => StoredState::Cancelled,
        };
        let path = o.path();
        let error = o.error();
        Self {
            id: o.id(),
            url: o.url(),
            name: o.name(),
            path: (!path.is_empty()).then_some(path),
            size: o.size(),
            downloaded: o.downloaded(),
            state,
            error: (!error.is_empty()).then_some(error),
            added: o.added(),
            finished: o.finished(),
            host: o.host(),
            connections: o.wanted_connections(),
            queue: o.queue(),
            video: serde_json::from_str(&o.video()).ok(),
            sequential: o.sequential(),
            checksum: ferry_core::Checksum::parse(&o.checksum()),
            verified: o.verified(),
            mirrors: o.mirror_list(),
        }
    }

    pub fn to_object(&self) -> DownloadObject {
        let o = DownloadObject::new(self.id, &self.url, &self.name);
        o.set_path(self.path.clone().unwrap_or_default());
        o.set_size(self.size);
        o.set_downloaded(self.downloaded);
        o.set_added(self.added);
        o.set_finished(self.finished);
        o.set_host(self.host.clone());
        o.set_wanted_connections(self.connections);
        o.set_queue(self.queue);
        o.set_sequential(self.sequential);
        o.set_checksum(self.checksum.as_ref().map(ToString::to_string).unwrap_or_default());
        o.set_verified(self.verified);
        o.set_mirrors(self.mirrors.join("\n"));
        if let Some(v) = &self.video {
            o.set_video(serde_json::to_string(v).unwrap_or_default());
        }
        o.set_error(self.error.clone().unwrap_or_default());
        o.set_state(match self.state {
            StoredState::Queued => DownloadState::Queued,
            StoredState::Paused => DownloadState::Paused,
            StoredState::Completed => DownloadState::Completed,
            StoredState::Failed => DownloadState::Failed,
            StoredState::Cancelled => DownloadState::Cancelled,
        });
        o
    }
}
