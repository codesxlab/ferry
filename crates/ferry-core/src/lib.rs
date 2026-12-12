//! Ferry's download engine.
//!
//! - **Dynamic segmentation:** a file is fetched over several HTTP/1.1 connections; a connection that finishes takes
//!   over half of the largest remaining range ([`segments`]).
//! - **Resume:** progress is kept next to the partial file (`name.part` + `name.ferry`) and continued after a restart,
//!   unless the server's file changed ([`state`]).
//! - **Retries** with exponential backoff, **rate limits** per download and for all downloads ([`limiter`]),
//!   and a **queue** with a maximum number of active downloads ([`engine`]).

pub mod category;
pub mod checksum;
mod download;
pub mod engine;
pub mod error;
pub mod folder;
mod fsx;
mod ftp;
mod health;
mod http;
pub mod limiter;
pub mod links;
pub mod naming;
pub mod post;
pub mod remote_zip;
pub mod rules;
pub mod schedule;
pub mod segments;
mod source;
pub mod state;
pub mod tools;
pub mod video;

pub use category::{Category, DestDirs, Rules, builtin_extensions, category_for};
pub use checksum::{Checksum, HashAlgo};
pub use engine::{
    Command, DownloadId, DownloadSpec, EngineHandle, Event, MAIN_QUEUE, MirrorIssue, QueueConfig, QueueId, Settings,
    Status,
};
pub use error::{Error, ErrorKind};
pub use http::{Link, ProbeInfo, ftp_login_key, parse_link, take_ftp_password, with_ftp_password};
pub use rules::SiteRule;
pub use schedule::Schedule;
pub use video::{VideoQuality, VideoRequest};
