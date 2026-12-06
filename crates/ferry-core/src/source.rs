//! Where the bytes of a download come from.
//!
//! The segment planner and the connections in [`crate::download`] only ask a [`Source`] for a stream of bytes from a
//! given offset; how that stream is opened (an HTTP range request today, FTP and mirrors later) stays here.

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
}

impl Source {
    /// Opens a stream that starts at `offset`. Without `ranged` the server can only send the whole file, so the
    /// stream starts at byte 0 and `offset` must be 0, except for a live broadcast: it starts wherever it is on air,
    /// and the caller writes it after what it recorded (`offset`).
    pub(crate) async fn open(&self, offset: u64, ranged: bool) -> Result<ByteStream> {
        match self {
            Source::Http { client, url, headers } => {
                let mut req = client.get(url.clone()).headers(headers.clone());
                if ranged {
                    // Open-ended on purpose: when a segment is done, its connection can read on into an idle neighbour.
                    req = req.header(RANGE, format!("bytes={offset}-"));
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
