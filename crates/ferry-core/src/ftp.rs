//! FTP and FTPS: what a file is (size, date, whether it can be continued) and its data from an offset.
//!
//! Every stream gets a control connection of its own, as every HTTP segment gets its own request: log in, binary
//! mode, `REST <offset>`, `RETR`. A segment that is done simply closes its connection. `ftps://` is explicit TLS
//! (`AUTH TLS` on port 21, then a protected data channel); the server's certificate is checked like a website's.
//! A link's user name and password are used to log in; without them the login is anonymous.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use percent_encoding::percent_decode_str;
use reqwest::Url;
use suppaftp::FtpError;
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;

use crate::error::{Error, Result};
use crate::http::ProbeInfo;
use crate::naming;
use crate::source::ByteStream;

/// Where an FTP file is and how to log in.
#[derive(Clone)]
pub(crate) struct FtpTarget {
    url: Url,
    host: String,
    port: u16,
    secure: bool,
    user: String,
    password: String,
    path: String,
    connect_timeout: Duration,
}

impl std::fmt::Debug for FtpTarget {
    // Never the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FtpTarget({}://{}:{}{})", self.url.scheme(), self.host, self.port, self.path)
    }
}

impl FtpTarget {
    pub(crate) fn new(url: &Url, connect_timeout: Duration) -> Result<Self> {
        Self::parse(url, connect_timeout, false)
    }

    /// A folder (its path ends with `/`), to list.
    pub(crate) fn folder(url: &Url, connect_timeout: Duration) -> Result<Self> {
        Self::parse(url, connect_timeout, true)
    }

    fn parse(url: &Url, connect_timeout: Duration, folder: bool) -> Result<Self> {
        let secure = match url.scheme() {
            "ftp" => false,
            "ftps" => true,
            other => return Err(Error::InvalidUrl(format!("unsupported scheme: {other}"))),
        };
        let host = url.host_str().filter(|h| !h.is_empty()).ok_or_else(|| Error::InvalidUrl(url.to_string()))?;
        // An IPv6 address comes in brackets in a link, but not in a TLS name or a socket address.
        let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
        let decode = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
        let path = decode(url.path());
        if folder && !path.ends_with('/') {
            return Err(Error::InvalidUrl(format!("{url} names a file, not a folder")));
        }
        if !folder && (path.is_empty() || path.ends_with('/')) {
            return Err(Error::InvalidUrl(format!("{url} names a folder, not a file")));
        }
        // Control characters would end the FTP command early and start another one.
        if path.chars().any(char::is_control) {
            return Err(Error::InvalidUrl(format!("{url} has control characters in its path")));
        }
        let (user, password) = match url.username() {
            "" => ("anonymous".to_string(), "anonymous@".to_string()),
            name => (decode(name), decode(url.password().unwrap_or_default())),
        };
        if user.chars().chain(password.chars()).any(char::is_control) {
            return Err(Error::InvalidUrl("the link's login has control characters".into()));
        }
        Ok(Self {
            url: url.clone(),
            host,
            port: url.port().unwrap_or(21),
            secure,
            user,
            password,
            path,
            connect_timeout,
        })
    }

    /// The server it reads from, with its port when that is not the usual one.
    pub(crate) fn host(&self) -> String {
        if self.port == 21 { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }

    /// Logs in and switches to binary mode.
    async fn connect(&self) -> Result<AsyncRustlsFtpStream> {
        let addr = tokio::net::lookup_host((self.host.as_str(), self.port))
            .await
            .map_err(|e| Error::Network(format!("cannot find {}: {e}", self.host)))?
            .next()
            .ok_or_else(|| Error::Network(format!("cannot find {}", self.host)))?;
        let mut ftp = AsyncRustlsFtpStream::connect_timeout(addr, self.connect_timeout).await.map_err(from_ftp)?;
        if self.secure {
            ftp = ftp.into_secure(tls()?, &self.host).await.map_err(from_ftp)?;
        }
        // Extended passive mode works over IPv6 and through NAT.
        ftp.set_mode(suppaftp::Mode::ExtendedPassive);
        ftp.login(self.user.as_str(), self.password.as_str()).await.map_err(from_ftp)?;
        ftp.transfer_type(FileType::Binary).await.map_err(from_ftp)?;
        Ok(ftp)
    }

    /// The size and date of the file, and whether the server continues transfers (`REST STREAM` in `FEAT`).
    pub(crate) async fn probe(&self) -> Result<ProbeInfo> {
        let mut ftp = self.connect().await?;
        let size = ftp.size(&self.path).await.map_err(from_ftp)?;
        let ranges = ftp.feat().await.is_ok_and(|f| {
            f.get("REST").is_some_and(|v| v.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("STREAM")))
        });
        let last_modified = ftp.mdtm(&self.path).await.ok().map(|t| t.to_string());
        let _ = ftp.quit().await;
        Ok(ProbeInfo {
            final_url: self.url.clone(),
            size: Some(size as u64),
            ranges,
            etag: None,
            last_modified,
            filename: naming::from_url(&self.url),
            content_type: None,
            live: false,
        })
    }

    /// Every file under the folder, with the folders on its way (from the folder itself) and its size, in listing
    /// order, over one control connection: `MLSD`, or `LIST` where the server lacks it. Links (symlinks) are left out,
    /// as they may lead in circles; so are names a command could not carry. Stops at the limits, saying so.
    pub(crate) async fn list_tree(&self, limits: &crate::folder::Limits) -> Result<(Vec<FtpFound>, bool)> {
        let mut ftp = self.connect().await?;
        let mut found = Vec::new();
        let mut truncated = false;
        let mut folders_seen = 0usize;
        // (path on the server, folders from the top, depth)
        let mut pending = std::collections::VecDeque::from([(self.path.clone(), Vec::<String>::new(), 0usize)]);
        let mut mlsd = true;
        let deadline = std::time::Instant::now() + limits.timeout;
        'folders: while let Some((path, folders, depth)) = pending.pop_front() {
            if std::time::Instant::now() >= deadline {
                truncated = true;
                break;
            }
            let listed = if mlsd {
                match ftp.mlsd(Some(&path)).await {
                    // 500/501/502: no MLSD here; the plain listing has the same facts in another form.
                    Err(FtpError::UnexpectedResponse(r)) if matches!(r.status.code(), 500..=502) => {
                        mlsd = false;
                        ftp.list(Some(&path)).await
                    }
                    other => other,
                }
            } else {
                ftp.list(Some(&path)).await
            };
            let lines = match listed {
                Ok(lines) => lines,
                // A subfolder the server refuses (no permission, gone) is left out; the folder asked for must work.
                Err(FtpError::UnexpectedResponse(_)) if depth > 0 => {
                    truncated = true;
                    continue;
                }
                Err(e) => return Err(from_ftp(e)),
            };
            for line in &lines {
                let Ok(entry) = suppaftp::list::File::try_from(line.as_str()) else { continue };
                let name = entry.name();
                if matches!(name, "" | "." | "..") || name.contains('/') || name.chars().any(char::is_control) {
                    continue;
                }
                if entry.is_directory() {
                    if depth + 1 > limits.depth || folders_seen >= limits.folders {
                        truncated = true;
                        continue;
                    }
                    folders_seen += 1;
                    let mut inner = folders.clone();
                    inner.push(name.to_string());
                    pending.push_back((format!("{path}{name}/"), inner, depth + 1));
                } else if entry.is_file() {
                    if found.len() >= limits.files {
                        truncated = true;
                        break 'folders;
                    }
                    found.push(FtpFound {
                        folders: folders.clone(),
                        name: name.to_string(),
                        size: entry.size() as u64,
                    });
                }
            }
        }
        let _ = ftp.quit().await;
        Ok((found, truncated))
    }

    /// The file's data from `offset` on (from the start when the server does not continue transfers).
    pub(crate) async fn open(&self, offset: u64, ranged: bool) -> Result<ByteStream> {
        let mut ftp = self.connect().await?;
        if ranged && offset > 0 {
            let offset = usize::try_from(offset).map_err(|_| Error::RangeIgnored)?;
            ftp.resume_transfer(offset).await.map_err(from_ftp)?;
        }
        let transfer = ftp.retr_as_stream(&self.path).await.map_err(|e| match e {
            // REST refused (350 expected): the server cannot start in the middle.
            FtpError::UnexpectedResponse(r) if ranged && offset > 0 && r.status.code() != 550 => Error::RangeIgnored,
            other => from_ftp(other),
        })?;
        let reader = tokio_util::io::ReaderStream::with_capacity(transfer, 64 << 10);
        // The control connection must live as long as the data connection.
        let stream = futures_util::stream::unfold((reader, ftp), |(mut reader, ftp)| async move {
            let item = reader.next().await?;
            Some((item.map_err(|e| Error::Network(e.to_string())), (reader, ftp)))
        });
        Ok(stream.boxed())
    }
}

/// A file found by [`FtpTarget::list_tree`].
pub(crate) struct FtpFound {
    pub folders: Vec<String>,
    pub name: String,
    pub size: u64,
}

/// Whether the environment names a proxy for FTP to `host` (`ftp_proxy` or `all_proxy`, unless `no_proxy` exempts
/// the host). FTP cannot go through it, so with "the system's proxy" the download must not go around it either.
pub(crate) fn environment_proxy_applies(host: &str, var: impl Fn(&str) -> Option<String>) -> bool {
    let get = |name: &str| var(name).or_else(|| var(&name.to_uppercase())).filter(|v| !v.trim().is_empty());
    if get("ftp_proxy").or_else(|| get("all_proxy")).is_none() {
        return false;
    }
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    let exempt = get("no_proxy").is_some_and(|list| {
        list.split(',')
            .map(|e| e.trim().trim_start_matches('*').trim_start_matches('.').to_ascii_lowercase())
            .any(|e| !e.is_empty() && (host == e || host.ends_with(&format!(".{e}"))))
            || list.split(',').any(|e| e.trim() == "*")
    });
    !exempt
}

/// TLS that checks the server's certificate against the system's trusted ones.
fn tls() -> Result<AsyncRustlsConnector> {
    use rustls_platform_verifier::ConfigVerifierExt;
    let config = rustls::ClientConfig::with_platform_verifier().map_err(|e| Error::Network(format!("TLS: {e}")))?;
    Ok(AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(Arc::new(config))))
}

/// The engine's error for what the FTP server or connection said.
fn from_ftp(e: FtpError) -> Error {
    match e {
        FtpError::ConnectionError(e) => Error::Network(e.to_string()),
        FtpError::SecureError(e) => Error::Network(format!("TLS: {e}")),
        FtpError::UnexpectedResponse(r) => {
            let text = String::from_utf8_lossy(&r.body).trim().to_string();
            Error::Ftp(r.status.code() as u16, text)
        }
        other => Error::Network(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(link: &str) -> Result<FtpTarget> {
        FtpTarget::new(&Url::parse(link).unwrap(), Duration::from_secs(5))
    }

    #[test]
    fn reads_the_link() {
        let t = target("ftp://ftp.example.org/pub/debian%20cd/netinst.iso").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.secure), ("ftp.example.org", 21, false));
        assert_eq!(t.path, "/pub/debian cd/netinst.iso");
        assert_eq!((t.user.as_str(), t.password.as_str()), ("anonymous", "anonymous@"));
        assert_eq!(t.host(), "ftp.example.org");

        let t = target("ftps://me:p%40ss@[::1]:2121/f.bin").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.secure), ("::1", 2121, true));
        assert_eq!((t.user.as_str(), t.password.as_str()), ("me", "p@ss"));
        assert!(!format!("{t:?}").contains("p@ss"), "the password never shows");
    }

    #[test]
    fn a_proxy_from_the_environment_counts_unless_exempt() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert!(!environment_proxy_applies("f.example", env(&[])));
        assert!(!environment_proxy_applies("f.example", env(&[("http_proxy", "http://p:3128")])));
        assert!(environment_proxy_applies("f.example", env(&[("ALL_PROXY", "socks5://p:1080")])));
        assert!(environment_proxy_applies("f.example", env(&[("ftp_proxy", "http://p:3128")])));
        let exempt = env(&[("all_proxy", "socks5://p:1080"), ("no_proxy", "localhost, .example.org,10.0.0.1")]);
        assert!(!environment_proxy_applies("ftp.example.org", exempt));
        assert!(!environment_proxy_applies("10.0.0.1", exempt));
        assert!(environment_proxy_applies("example.com", exempt));
        assert!(!environment_proxy_applies("x.example", env(&[("all_proxy", "socks5://p:1080"), ("NO_PROXY", "*")])));
    }

    #[test]
    fn refuses_folders_and_command_injection() {
        assert!(target("ftp://h.example/pub/").is_err());
        assert!(target("ftp://h.example/a%0D%0ADELE%20b").is_err());
        assert!(target("ftp://u%0D%0A:x@h.example/a").is_err());
        assert!(target("http://h.example/a").is_err());
    }
}
