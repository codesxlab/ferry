//! Where the bytes of a download come from.
//!
//! The segment planner and the connections in [`crate::download`] only ask a [`Source`] for a stream of bytes from a
//! given offset; how that stream is opened (an HTTP range request, or `REST` + `RETR` on FTP) stays here.

use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use reqwest::header::{HeaderMap, RANGE};
use reqwest::{Client, StatusCode, Url};

use crate::error::{Error, Result};
use crate::http;

/// The data of a file from some offset on, in the order the server sends it.
pub(crate) type ByteStream = BoxStream<'static, Result<Bytes>>;

/// One place a file can be fetched from.
#[derive(Clone, Debug)]
pub(crate) enum Source {
    Http { client: Client, url: Url, headers: HeaderMap },
    Ftp(std::sync::Arc<crate::ftp::FtpTarget>),
}

impl Source {
    /// The server it reads from, with its port when that is not the usual one.
    pub(crate) fn host(&self) -> String {
        match self {
            Source::Http { url, .. } => match url.port() {
                Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
                None => url.host_str().unwrap_or_default().to_string(),
            },
            Source::Ftp(target) => target.host(),
        }
    }

    /// Opens a stream that starts at `offset`. Without `ranged` the server can only send the whole file, so the
    /// stream starts at byte 0 and `offset` must be 0, except for a live broadcast: it starts wherever it is on air,
    /// and the caller writes it after what it recorded (`offset`).
    pub(crate) async fn open(&self, offset: u64, ranged: bool) -> Result<ByteStream> {
        // Open-ended on purpose: when a segment is done, its connection can read on into an idle neighbour.
        self.request(offset, ranged.then_some(None)).await
    }

    /// Opens a stream of exactly `len` bytes (at least one) from `offset`, by a byte-range request.
    pub(crate) async fn open_span(&self, offset: u64, len: u64) -> Result<ByteStream> {
        self.request(offset, Some(Some(offset + len.max(1) - 1))).await
    }

    /// `range`: None for the whole file, `Some(None)` from `offset` to the end, `Some(Some(last))` up to byte `last`.
    async fn request(&self, offset: u64, range: Option<Option<u64>>) -> Result<ByteStream> {
        let ranged = range.is_some();
        match self {
            // FTP has no end to a transfer: the reader stops after what it needs and closes the connection.
            Source::Ftp(target) => target.open(offset, ranged).await,
            Source::Http { client, url, headers } => {
                let mut req = client.get(url.clone()).headers(headers.clone());
                match range {
                    Some(Some(last)) => req = req.header(RANGE, format!("bytes={offset}-{last}")),
                    Some(None) => req = req.header(RANGE, format!("bytes={offset}-")),
                    None => {}
                }
                let resp = req.send().await?;
                let status = resp.status();
                if status == StatusCode::TOO_MANY_REQUESTS {
                    return Err(Error::RateLimited(http::retry_after(resp.headers())));
                }
                if !status.is_success() {
                    return Err(Error::Status(status.as_u16()));
                }
                if ranged
                    && (status != StatusCode::PARTIAL_CONTENT
                        || http::content_range_start(resp.headers()) != Some(offset))
                {
                    return Err(Error::RangeIgnored);
                }
                Ok(resp.bytes_stream().map(|chunk| chunk.map_err(Error::from)).boxed())
            }
        }
    }
}
