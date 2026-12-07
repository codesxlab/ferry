use serde::{Deserialize, Serialize};

/// Why a download failed, coarse enough for the UI to show a translated message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    InvalidUrl,
    /// The server answered with an HTTP error status.
    Http,
    /// The server refused the link (HTTP 401, 403 or 410): signed links from file hosts and browsers expire, and a fresh
    /// link to the same file lets the download go on where it stopped.
    LinkExpired,
    /// A replacement link leads to a different file than the one partly downloaded; the downloaded part is kept.
    LinkMismatch,
    Network,
    /// The server misbehaved: ignored a byte range, ended a response early.
    Server,
    Disk,
    /// The finished file does not match the checksum it was given.
    Corrupt,
    /// A mirror sent other bytes than the main link where they were compared at the end. The mirror's parts are to be
    /// fetched again from the main link; the message is the mirror as the user gave it.
    MirrorMismatch,
    /// An FTP link while a proxy is set: FTP does not go through it, and is not let around it either.
    ProxyUnsupported,
    /// A helper program (yt-dlp) is not installed or cannot be started.
    ToolMissing,
    Other,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("the server answered HTTP {0}")]
    Status(u16),
    /// HTTP 429, with the `Retry-After` delay in seconds when the server sent one.
    #[error("the server asked to slow down (HTTP 429)")]
    RateLimited(Option<u64>),
    #[error("network error: {0}")]
    Network(String),
    /// An FTP server's answer: its reply code and text.
    #[error("the FTP server answered {0} {1}")]
    Ftp(u16, String),
    #[error("the connection ended before the data was complete")]
    Incomplete,
    #[error("the server did not honour the byte range")]
    RangeIgnored,
    #[error("the file's {algo} is {actual}, expected {expected}")]
    ChecksumMismatch { algo: &'static str, expected: String, actual: String },
    /// A replacement link does not lead to the file partly downloaded, or that file cannot be continued from it.
    #[error("the new link {0}")]
    LinkMismatch(&'static str),
    #[error("FTP links cannot go through the proxy set in Ferry")]
    ProxyUnsupported,
    /// The message is the mirror as the user gave it.
    #[error("{0}")]
    MirrorMismatch(String),
    #[error("{0} is not installed")]
    ToolMissing(&'static str),
    #[error("{0}")]
    Tool(String),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
    #[error("stopped")]
    Stopped,
}

impl Error {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::InvalidUrl(_) => ErrorKind::InvalidUrl,
            Error::Status(401 | 403 | 410) => ErrorKind::LinkExpired,
            Error::Status(_) | Error::RateLimited(_) => ErrorKind::Http,
            // Busy, or the data connection broke: like a network error. Anything else is the server's no.
            Error::Ftp(421 | 425 | 426 | 450 | 451, _) => ErrorKind::Network,
            Error::Ftp(..) => ErrorKind::Http,
            Error::Network(_) => ErrorKind::Network,
            Error::Incomplete | Error::RangeIgnored => ErrorKind::Server,
            Error::LinkMismatch(_) => ErrorKind::LinkMismatch,
            Error::Io(_) => ErrorKind::Disk,
            Error::ChecksumMismatch { .. } => ErrorKind::Corrupt,
            Error::MirrorMismatch(_) => ErrorKind::MirrorMismatch,
            Error::ProxyUnsupported => ErrorKind::ProxyUnsupported,
            Error::ToolMissing(_) => ErrorKind::ToolMissing,
            Error::Tool(_) => ErrorKind::Other,
            Error::Other(_) | Error::Stopped => ErrorKind::Other,
        }
    }

    /// The HTTP status the server answered with, if that is why it failed.
    pub fn status_code(&self) -> Option<u16> {
        match self {
            Error::Status(code) => Some(*code),
            Error::RateLimited(_) => Some(429),
            // "No such file" reads like HTTP's 404; other codes are shown as the server's own.
            Error::Ftp(550, _) => Some(404),
            Error::Ftp(code, _) => Some(*code),
            _ => None,
        }
    }

    /// Worth another try after a pause: network trouble, an early end, or a temporary server error.
    pub fn is_retryable(&self) -> bool {
        match self {
            Error::Network(_) | Error::Incomplete | Error::RateLimited(_) => true,
            Error::Status(code) => *code >= 500 || *code == 408 || *code == 429,
            Error::Ftp(code, _) => matches!(code, 421 | 425 | 426 | 450 | 451),
            _ => false,
        }
    }

    /// The server refuses more connections for now (HTTP 429 or 503, FTP 421): the connection steps back.
    pub fn is_busy(&self) -> bool {
        matches!(self, Error::RateLimited(_) | Error::Status(503) | Error::Ftp(421, _))
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if e.is_builder() {
            return Error::InvalidUrl(e.to_string());
        }
        if let Some(status) = e.status() {
            return Error::Status(status.as_u16());
        }
        // Include the cause chain: reqwest's own message is often just "error sending request".
        let mut message = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            message.push_str(": ");
            message.push_str(&s.to_string());
            source = s.source();
        }
        Error::Network(message)
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
