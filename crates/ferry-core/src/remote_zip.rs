//! Looking inside a ZIP file on a server without downloading it: the directory at the end of the file is read with
//! byte ranges, and only the files chosen are fetched and unpacked, each checked against its CRC-32.
//!
//! [`RangeReader`] gives the `zip` crate a `Read + Seek` view of the remote file. Reading on from where the last read
//! stopped continues the same response, so unpacking a file costs one request; the last 256 KiB (where the ZIP
//! directory ends) are fetched once and kept. Listing may read at most [`LIST_BUDGET`] bytes, so a server cannot make
//! Ferry read a huge "directory". Names are cleaned like any file name; an unpacked file never grows past the size the
//! directory gives for it, and lands next to the others only once complete.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use bytes::Bytes;
use reqwest::Url;
use reqwest::header::{HeaderMap, RANGE};

use crate::engine::Settings;
use crate::error::{Error, Result};
use crate::{http, naming, rules};

/// The end of the file read at once: the ZIP directory's last record and usually the whole directory.
const TAIL: u64 = 256 << 10;
/// Most a listing reads (the directory of a ZIP with hundreds of thousands of files fits).
const LIST_BUDGET: u64 = 64 << 20;

/// A file in the ZIP.
#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub index: usize,
    /// The folders on the way, clean.
    pub folders: Vec<String>,
    /// The file name, clean.
    pub name: String,
    pub size: u64,
    /// Stored or deflated, and not encrypted: what Ferry can unpack.
    pub can_extract: bool,
}

/// An open ZIP on a server.
pub struct RemoteZip {
    archive: zip::ZipArchive<RangeReader>,
    stop: Arc<AtomicBool>,
    /// The ZIP's own name without `.zip`, clean: a folder to unpack into.
    pub name: String,
}

/// Whether `link` looks like a ZIP file (its path ends with `.zip`).
pub fn is_zip_link(link: &str) -> bool {
    Url::parse(link)
        .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.path().to_ascii_lowercase().ends_with(".zip"))
}

/// Opens the ZIP at `link` (http or https; the server must send parts of files). Blocks the calling thread.
pub fn open(link: &str, settings: &Settings, headers: &[(String, String)]) -> Result<RemoteZip> {
    let url = Url::parse(link).map_err(|_| Error::InvalidUrl(link.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::InvalidUrl(format!("{link}: only http and https")));
    }
    let rule = url.host_str().and_then(|h| rules::find(&settings.site_rules, h));
    let proxy = rule.and_then(|r| r.proxy.clone()).unwrap_or_else(|| settings.proxy.clone());
    let pairs = match rule {
        Some(rule) => rules::merge_headers(rule, headers),
        None => headers.to_vec(),
    };
    let client = http::client(&Settings { proxy, ..settings.clone() })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Other(format!("cannot start a runtime: {e}")))?;
    let headers = http::header_map(&pairs);
    let info = match runtime.block_on(http::probe(&client, url.clone(), &headers))? {
        http::Probed::File(info) => info,
        // A redirect into another site rule: not followed here.
        http::Probed::Moved(_) => return Err(Error::Other("the ZIP moved to a site with other rules".into())),
    };
    let size = info.size.filter(|_| info.ranges).ok_or_else(|| {
        Error::Other("the server does not send parts of this file, so Ferry cannot look inside it".into())
    })?;
    let name = info
        .filename
        .clone()
        .or_else(|| naming::from_url(&info.final_url))
        .map(|n| naming::split_extension(&n).0.to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "zip".into());
    let budget = Arc::new(AtomicU64::new(LIST_BUDGET));
    let stop = Arc::new(AtomicBool::new(false));
    let mut reader = RangeReader {
        runtime,
        client,
        // The link itself, not where it led: a signed CDN address (GitHub, Hugging Face) expires within minutes, while
        // the user may take longer to choose. Each request follows the redirects again; credentials do not cross
        // to another host.
        url,
        headers,
        size,
        pos: 0,
        tail_start: size.saturating_sub(TAIL),
        tail: Vec::new(),
        open: None,
        budget: budget.clone(),
        stop: stop.clone(),
    };
    reader.fetch_tail()?;
    let archive = zip::ZipArchive::new(reader).map_err(from_zip)?;
    // Unpacking reads what the directory lists, no more: no limit from here on.
    budget.store(u64::MAX, Ordering::SeqCst);
    Ok(RemoteZip { archive, stop, name: naming::sanitize(&name) })
}

impl RemoteZip {
    /// The files in the ZIP (folders and entries with names that cannot be used are left out).
    pub fn entries(&self) -> Vec<ZipEntry> {
        (0..self.archive.len())
            .filter_map(|index| {
                let entry = self.archive.by_index_data(index).ok()?;
                if entry.is_dir() {
                    return None;
                }
                let path = entry.enclosed_name()?;
                let mut names: Vec<String> = path
                    .components()
                    .map(|c| match c {
                        Component::Normal(n) => Some(naming::sanitize(&n.to_string_lossy())),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()?;
                let name = names.pop()?;
                let method = entry.compression();
                let can_extract = !entry.encrypted()
                    && matches!(method, zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated);
                Some(ZipEntry { index, folders: names, name, size: entry.size(), can_extract })
            })
            .collect()
    }

    /// Setting it stops unpacking at the next read (the file being unpacked is removed).
    pub fn stop_handle(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// Unpacks `entry` under `dest` (with its folders), calling `progress` with the bytes written so far. Returns the
    /// file's path; an existing file is not replaced, the new one gets a free name.
    pub fn extract(&mut self, entry: &ZipEntry, dest: &Path, mut progress: impl FnMut(u64)) -> Result<PathBuf> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(Error::Stopped);
        }
        let dir = entry.folders.iter().fold(dest.to_path_buf(), |d, f| d.join(f));
        std::fs::create_dir_all(&dir)?;
        let target = naming::unique_path(&dir, &entry.name);
        let partial = naming::with_suffix(&target, ".part");
        let result = (|| {
            let mut file = self.archive.by_index(entry.index).map_err(from_zip)?;
            let declared = file.size();
            let mut out = std::fs::File::create(&partial)?;
            // Never more than the directory says, whatever the data inflates to; the CRC is checked at the end.
            let mut limited = (&mut file).take(declared);
            let mut buf = vec![0u8; 256 << 10];
            let mut written = 0u64;
            loop {
                let n =
                    limited.read(&mut buf).map_err(|e| Error::Other(format!("cannot unpack {}: {e}", entry.name)))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                written += n as u64;
                progress(written);
            }
            // Reading to the end lets the zip crate compare the CRC-32.
            let mut rest = [0u8; 1];
            if file.read(&mut rest).map_err(|e| Error::Other(format!("cannot unpack {}: {e}", entry.name)))? != 0 {
                return Err(Error::Other(format!("{} is larger than the ZIP says", entry.name)));
            }
            if written != declared {
                return Err(Error::Other(format!("{} is incomplete", entry.name)));
            }
            out.sync_all()?;
            Ok(())
        })();
        // A stop shows up as a read error somewhere inside the zip crate: say what it was.
        let result = if self.stop.load(Ordering::SeqCst) { Err(Error::Stopped) } else { result };
        match result {
            Ok(()) => {
                std::fs::rename(&partial, &target)?;
                Ok(target)
            }
            Err(e) => {
                let _ = std::fs::remove_file(&partial);
                Err(e)
            }
        }
    }
}

fn from_zip(e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(e) => Error::Network(e.to_string()),
        other => Error::Other(format!("not a ZIP Ferry can read: {other}")),
    }
}

/// A remote file read with byte ranges, as `Read + Seek`.
struct RangeReader {
    client: reqwest::Client,
    url: Url,
    headers: HeaderMap,
    size: u64,
    pos: u64,
    /// The last bytes of the file, from `tail_start`.
    tail_start: u64,
    tail: Vec<u8>,
    /// A response being read: the offset its next byte has, and bytes of it already received.
    open: Option<(u64, reqwest::Response, Bytes)>,
    /// Bytes still allowed to be fetched.
    budget: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    /// Last, so the response and the client are dropped while it still runs.
    runtime: tokio::runtime::Runtime,
}

impl RangeReader {
    fn fetch_tail(&mut self) -> Result<()> {
        if self.tail_start >= self.size {
            return Ok(());
        }
        self.seek_to(self.tail_start);
        let mut tail = vec![0u8; (self.size - self.tail_start) as usize];
        let mut filled = 0;
        while filled < tail.len() {
            let n = self.read_network(&mut tail[filled..]).map_err(|e| Error::Network(e.to_string()))?;
            if n == 0 {
                return Err(Error::Incomplete);
            }
            filled += n;
        }
        self.tail = tail;
        self.open = None;
        Ok(())
    }

    fn seek_to(&mut self, pos: u64) {
        self.pos = pos;
    }

    /// Reads from the network at `pos`, continuing the open response when it is there, else asking from `pos` on.
    fn read_network(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::SeqCst) {
            // Not `Interrupted`: `read_exact`, which the zip crate uses, would retry that forever.
            return Err(io::Error::other("stopped"));
        }
        // The client's timers and connections belong to this runtime, also when a response is dropped.
        let _context = self.runtime.enter();
        if self.open.as_ref().is_none_or(|(at, _, _)| *at != self.pos) {
            self.open = None;
            let mut headers = self.headers.clone();
            headers.insert(RANGE, format!("bytes={}-", self.pos).parse().map_err(io::Error::other)?);
            let request = self.client.get(self.url.clone()).headers(headers);
            let resp = self.runtime.block_on(async { request.send().await }).map_err(io::Error::other)?;
            let start = http::content_range_start(resp.headers());
            if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT || start != Some(self.pos) {
                return Err(io::Error::other(format!("the server answered {} to a part of the file", resp.status())));
            }
            self.open = Some((self.pos, resp, Bytes::new()));
        }
        let Some((at, resp, pending)) = self.open.as_mut() else { unreachable!("opened above") };
        if pending.is_empty() {
            match self.runtime.block_on(resp.chunk()).map_err(io::Error::other)? {
                Some(chunk) => *pending = chunk,
                None => {
                    self.open = None;
                    return Ok(0);
                }
            }
        }
        let n = buf.len().min(pending.len());
        let left = self.budget.load(Ordering::SeqCst);
        if left != u64::MAX {
            let left =
                left.checked_sub(n as u64).ok_or_else(|| io::Error::other("the ZIP's directory is too large"))?;
            self.budget.store(left, Ordering::SeqCst);
        }
        buf[..n].copy_from_slice(&pending[..n]);
        *pending = pending.slice(n..);
        *at += n as u64;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Read for RangeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || buf.is_empty() {
            return Ok(0);
        }
        if !self.tail.is_empty() && self.pos >= self.tail_start {
            let from = (self.pos - self.tail_start) as usize;
            let n = buf.len().min(self.tail.len() - from);
            buf[..n].copy_from_slice(&self.tail[from..from + n]);
            self.pos += n as u64;
            return Ok(n);
        }
        // Never past the kept tail: that part is read from memory.
        let room = if self.tail.is_empty() { buf.len() } else { buf.len().min((self.tail_start - self.pos) as usize) };
        self.read_network(&mut buf[..room])
    }
}

impl Seek for RangeReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.size.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.seek_to(pos);
        Ok(pos)
    }
}
