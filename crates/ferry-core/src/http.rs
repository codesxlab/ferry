//! The HTTP client and the first request that finds out what we are downloading.

use std::sync::Once;

use reqwest::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap, HeaderName, HeaderValue,
    LAST_MODIFIED, LOCATION, RANGE, RETRY_AFTER,
};
use reqwest::{Client, StatusCode, Url};

use crate::engine::{Proxy, ProxyKind, Settings};
use crate::error::{Error, Result};
use crate::naming;
use crate::rules::{self, SiteRule};

static CRYPTO: Once = Once::new();

/// One client for the whole engine. HTTP/1.1 only, on purpose: each segment must get its own TCP connection,
/// which is where the speed-up comes from. HTTP/2 would multiplex them all into one.
pub(crate) fn client(settings: &Settings) -> Result<Client> {
    CRYPTO.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
    let mut builder = Client::builder()
        .user_agent(&settings.user_agent)
        .http1_only()
        .connect_timeout(settings.connect_timeout)
        .read_timeout(settings.read_timeout)
        .redirect(redirect_policy(settings.site_rules.clone()));
    builder = match &settings.proxy {
        Proxy::None => builder.no_proxy(),
        // reqwest reads the environment by default.
        Proxy::System => builder,
        Proxy::Manual { kind, host, port, username, password } => {
            builder.proxy(manual_proxy(*kind, host, *port, username, password)?)
        }
    };
    builder.build().map_err(|e| Error::Other(format!("cannot create the HTTP client: {e}")))
}

fn manual_proxy(
    kind: ProxyKind,
    host: &str,
    port: u16,
    username: &Option<String>,
    password: &Option<String>,
) -> Result<reqwest::Proxy> {
    let host = host.trim();
    if host.is_empty() || host.contains(['/', '@', ' ']) {
        return Err(Error::Other(format!("invalid proxy host: {host:?}")));
    }
    // socks5h: the proxy resolves names too, so DNS does not leak around it.
    let scheme = match kind {
        ProxyKind::Http => "http",
        ProxyKind::Socks5 => "socks5h",
    };
    let mut proxy = reqwest::Proxy::all(format!("{scheme}://{host}:{port}"))
        .map_err(|e| Error::Other(format!("invalid proxy: {e}")))?;
    if let Some(user) = username.as_deref().filter(|u| !u.is_empty()) {
        proxy = proxy.basic_auth(user, password.as_deref().unwrap_or(""));
    }
    Ok(proxy)
}

/// A download link as the engine reads it (WHATWG URL rules, the same parser reqwest uses).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// Normalised; this is what should be handed to the engine.
    pub url: String,
    /// Lower case.
    pub host: String,
    /// An https link: the only kind a saved site login is sent with.
    pub https: bool,
}

/// Parses a download link with a host (http, https, ftp or ftps), or `None`. Use the result for anything that depends
/// on the host (logins), so the UI and the engine can never disagree about where a request goes.
pub fn parse_link(text: &str) -> Option<Link> {
    let url = Url::parse(text.trim()).ok()?;
    let https = match url.scheme() {
        "https" => true,
        "http" | "ftp" | "ftps" => false,
        _ => return None,
    };
    let host = url.host_str().filter(|h| !h.is_empty())?.to_ascii_lowercase();
    Some(Link { url: url.as_str().to_string(), host, https })
}

/// Takes the password out of an ftp(s) link, so it can go to the keyring instead of the download list: returns the
/// link without it, the password (as written in the link) and the key it is kept under ([`ftp_login_key`]). `None`
/// for other links and for links without a password.
pub fn take_ftp_password(link: &str) -> Option<(String, String, String)> {
    let mut url = Url::parse(link.trim()).ok()?;
    let password = url.password().filter(|p| !p.is_empty())?.to_string();
    let key = ftp_login_key(url.as_str())?;
    url.set_password(None).ok()?;
    Some((url.to_string(), password, key))
}

/// The key an ftp(s) link's password is kept under: `scheme://user@host:port`. The scheme is part of it, so a password
/// given for ftps never goes out over plain ftp. `None` for other links and without a user.
pub fn ftp_login_key(link: &str) -> Option<String> {
    let url = Url::parse(link.trim()).ok()?;
    if !matches!(url.scheme(), "ftp" | "ftps") || url.username().is_empty() {
        return None;
    }
    // ftps is explicit TLS on FTP's own port ([`crate::ftp`]).
    Some(format!("{}://{}@{}:{}", url.scheme(), url.username(), url.host_str()?, url.port().unwrap_or(21)))
}

/// Puts a password taken by [`take_ftp_password`] back into its link.
pub fn with_ftp_password(link: &str, password: &str) -> Option<String> {
    let mut url = Url::parse(link.trim()).ok()?;
    ftp_login_key(url.as_str())?;
    url.set_password(Some(password)).ok()?;
    Some(url.to_string())
}

/// Follows up to 10 redirects but never from https down to http. A redirect to a host under another site rule (or
/// out of a rule's hosts) is not followed: the answer comes back as it is, so the download can take that step itself
/// with the other rule's proxy and headers ([`Probed::Moved`]); a rule's headers never travel to hosts it does not
/// cover.
fn redirect_policy(site_rules: Vec<SiteRule>) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        let downgrade = attempt.url().scheme() == "http" && attempt.previous().iter().any(|u| u.scheme() == "https");
        let other_rule = attempt.previous().first().is_some_and(|first| !same_rule(&site_rules, first, attempt.url()));
        if downgrade {
            attempt.error("refusing a redirect from https to http")
        } else if attempt.previous().len() > 10 {
            attempt.error("too many redirects")
        } else if other_rule {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

/// Whether the same site rule (or none) covers both links.
pub(crate) fn same_rule(site_rules: &[SiteRule], a: &Url, b: &Url) -> bool {
    let rule_of = |u: &Url| u.host_str().and_then(|h| rules::find(site_rules, h)).map(|r| r.pattern.clone());
    site_rules.is_empty() || rule_of(a) == rule_of(b)
}

/// Headers that identify the user. Kept only while the file stays on the origin they were given for.
const CREDENTIAL_HEADERS: [&str; 3] = ["cookie", "authorization", "proxy-authorization"];

/// The headers to send to `target`: credentials are dropped when it is not the origin of `original`.
pub(crate) fn headers_for(original: &Url, target: &Url, headers: &HeaderMap) -> HeaderMap {
    if original.origin() == target.origin() {
        return headers.clone();
    }
    let mut cleaned = headers.clone();
    for name in CREDENTIAL_HEADERS {
        cleaned.remove(name);
    }
    cleaned
}

/// Drops the credential headers from `headers` unless `new` is on the origin of `old` (both are links).
pub(crate) fn keep_credentials_for(old: &str, new: &str, headers: &mut Vec<(String, String)>) {
    let same = matches!((Url::parse(old), Url::parse(new)), (Ok(a), Ok(b)) if a.origin() == b.origin());
    if !same {
        headers.retain(|(name, _)| !CREDENTIAL_HEADERS.iter().any(|c| name.trim().eq_ignore_ascii_case(c)));
    }
}

/// What the server told us about the file.
#[derive(Clone, Debug)]
pub struct ProbeInfo {
    /// After redirects. Segments are fetched from here.
    pub final_url: Url,
    pub size: Option<u64>,
    /// The server answered a byte-range request with 206.
    pub ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    /// A live broadcast (internet radio, a camera): sound or video with no size and no ranges. When its connection
    /// breaks, a new one joins the broadcast where it is now, so its data goes after what was recorded.
    pub live: bool,
}

/// What the first request found.
#[derive(Clone, Debug)]
pub(crate) enum Probed {
    File(ProbeInfo),
    /// A redirect the client did not follow because the next host falls under another site rule.
    Moved(Url),
}

/// Asks for the first byte only. A 206 answer proves range support and carries the full size in `Content-Range`.
pub(crate) async fn probe(client: &Client, url: Url, headers: &HeaderMap) -> Result<Probed> {
    let mut resp = client.get(url.clone()).headers(headers.clone()).header(RANGE, "bytes=0-0").send().await?;
    if matches!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE | StatusCode::NOT_IMPLEMENTED) {
        // Some servers refuse ranges outright (or the file is empty): ask for the whole thing.
        resp = client.get(url).headers(headers.clone()).send().await?;
    }
    let status = resp.status();
    if status.is_redirection()
        && let Some(next) =
            resp.headers().get(LOCATION).and_then(|v| v.to_str().ok()).and_then(|l| resp.url().join(l).ok())
    {
        return Ok(Probed::Moved(next));
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::RateLimited(retry_after(resp.headers())));
    }
    if !status.is_success() {
        return Err(Error::Status(status.as_u16()));
    }
    let h = resp.headers();
    let ranges = status == StatusCode::PARTIAL_CONTENT;
    let size = if ranges { content_range_total(h) } else { resp.content_length() };
    let text = |name: HeaderName| h.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let content_type = text(CONTENT_TYPE);
    // Shoutcast and Icecast name their streams in `icy-*` headers.
    let icy = h.keys().any(|k| k.as_str().starts_with("icy-"));
    let live = size.is_none() && !ranges && is_live(content_type.as_deref(), icy);
    let info = ProbeInfo {
        final_url: resp.url().clone(),
        size,
        ranges: ranges && accepts_ranges(h),
        etag: text(ETAG),
        last_modified: text(LAST_MODIFIED),
        filename: text(CONTENT_DISPOSITION).as_deref().and_then(naming::from_content_disposition),
        content_type,
        live,
    };
    // Dropping the response closes the connection without reading the body.
    Ok(Probed::File(info))
}

/// Whether an answer with no size is a broadcast: a Shoutcast/Icecast stream, or sound or video. A file made on the
/// fly (an archive, a page) has no size either, but a new connection would send it again from its start.
pub(crate) fn is_live(content_type: Option<&str>, icy: bool) -> bool {
    let mime = content_type.unwrap_or_default().split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    icy || mime.starts_with("audio/") || mime.starts_with("video/") || mime == "application/ogg"
}

/// `Retry-After` in seconds from now: either a number of seconds or an HTTP date (a date in the past is 0).
pub(crate) fn retry_after(h: &HeaderMap) -> Option<u64> {
    let value = h.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse() {
        return Some(seconds);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(http_date(value)?.saturating_sub(now))
}

/// Seconds since the Unix epoch for an HTTP date in its preferred form, `Sun, 06 Nov 1994 08:49:37 GMT` (also
/// without the weekday, and with a two-digit year or dashes as in the obsolete RFC 850 form).
pub(crate) fn http_date(text: &str) -> Option<u64> {
    let text = text.split_once(',').map_or(text, |(_, rest)| rest).trim();
    let mut parts = text.split([' ', '-']).filter(|p| !p.is_empty());
    let day: u64 = parts.next()?.parse().ok()?;
    let month = parts.next()?;
    let month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|m| month.len() >= 3 && month[..3].eq_ignore_ascii_case(m))? as u64
        + 1;
    let mut year: u64 = parts.next()?.parse().ok()?;
    if year < 100 {
        year += if year < 70 { 2000 } else { 1900 };
    }
    let mut clock = parts.next()?.split(':').map(|n| n.parse::<u64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 || year < 1970 {
        return None;
    }
    if !parts.next().is_some_and(|zone| zone.eq_ignore_ascii_case("GMT") || zone.eq_ignore_ascii_case("UTC")) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm), March-based years.
    let (y, m) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let era = y / 400;
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// `Content-Range: bytes 0-0/12345` -> 12345; `*` (unknown) -> None.
fn content_range_total(h: &HeaderMap) -> Option<u64> {
    h.get(CONTENT_RANGE)?.to_str().ok()?.rsplit('/').next()?.trim().parse().ok()
}

/// `Content-Range: bytes 500-999/1000` -> 500.
pub(crate) fn content_range_start(h: &HeaderMap) -> Option<u64> {
    let v = h.get(CONTENT_RANGE)?.to_str().ok()?;
    let range = v.trim().strip_prefix("bytes")?.trim();
    range.split('-').next()?.trim().parse().ok()
}

/// A 206 already proves range support; only an explicit `Accept-Ranges: none` overrides it.
fn accepts_ranges(h: &HeaderMap) -> bool {
    h.get(ACCEPT_RANGES).and_then(|v| v.to_str().ok()).is_none_or(|v| !v.eq_ignore_ascii_case("none"))
}

/// Builds request headers from name/value pairs, skipping any that are not valid HTTP.
pub(crate) fn header_map(pairs: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        if let (Ok(n), Ok(v)) = (HeaderName::try_from(name.as_str()), HeaderValue::try_from(value.as_str())) {
            map.append(n, v);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broadcast_is_sound_video_or_icy() {
        assert!(is_live(Some("audio/mpeg"), false));
        assert!(is_live(Some("Video/MP2T; charset=binary"), false));
        assert!(is_live(Some("application/ogg"), false));
        assert!(is_live(None, true));
        assert!(!is_live(Some("application/x-gzip"), false));
        assert!(!is_live(Some("text/html; charset=utf-8"), false));
        assert!(!is_live(None, false));
    }

    #[test]
    fn links_are_read_like_the_engine_reads_them() {
        let l = parse_link(" https://Files.Example.com/a b.iso ").unwrap();
        assert_eq!(l.host, "files.example.com");
        assert!(l.https);
        assert_eq!(l.url, "https://files.example.com/a%20b.iso");
        // A backslash ends the host for WHATWG parsers: the login must not go to the name after the "@".
        assert_eq!(parse_link("https://evil.example\\@site.example/x").unwrap().host, "evil.example");
        assert!(parse_link("ftp://example.com/x").is_some_and(|l| !l.https && l.host == "example.com"));
        assert!(parse_link("sftp://example.com/x").is_none());
        assert!(parse_link("file:///etc/passwd").is_none());
        assert!(parse_link("not a link").is_none());
    }

    fn headers(name: HeaderName, value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(name, HeaderValue::from_str(value).unwrap());
        h
    }

    #[test]
    fn parses_content_range() {
        let h = headers(CONTENT_RANGE, "bytes 0-0/12345");
        assert_eq!(content_range_total(&h), Some(12345));
        assert_eq!(content_range_start(&h), Some(0));
        let h = headers(CONTENT_RANGE, "bytes 500-999/*");
        assert_eq!(content_range_total(&h), None);
        assert_eq!(content_range_start(&h), Some(500));
    }

    #[test]
    fn credentials_stay_on_their_origin() {
        let h = header_map(&[("Cookie".into(), "s=1".into()), ("Referer".into(), "https://a/".into())]);
        let a = Url::parse("https://files.example.com/x").unwrap();
        let same = Url::parse("https://files.example.com/y?z").unwrap();
        let other = Url::parse("https://cdn.other.net/x").unwrap();
        assert!(headers_for(&a, &same, &h).contains_key("cookie"));
        let moved = headers_for(&a, &other, &h);
        assert!(!moved.contains_key("cookie"));
        assert!(moved.contains_key("referer"));
    }

    #[test]
    fn reads_http_dates() {
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(http_date("Sunday, 06-Nov-94 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(http_date("Tue, 29 Feb 2028 23:59:59 GMT"), Some(1_835_481_599));
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 PST"), None);
        assert_eq!(http_date("soon"), None);
        let mut h = HeaderMap::new();
        h.insert(RETRY_AFTER, HeaderValue::from_static("120"));
        assert_eq!(retry_after(&h), Some(120));
        h.insert(RETRY_AFTER, HeaderValue::from_static("Thu, 01 Jan 1970 00:00:00 GMT"));
        assert_eq!(retry_after(&h), Some(0));
        h.insert(RETRY_AFTER, HeaderValue::from_static("Fri, 31 Dec 9999 23:59:59 GMT"));
        assert!(retry_after(&h).unwrap() > 1_000_000_000);
    }

    #[test]
    fn credentials_stay_with_their_origin_when_the_link_changes() {
        let pairs = || vec![("Cookie".to_string(), "s=1".to_string()), ("Referer".to_string(), "x".to_string())];
        let mut same = pairs();
        keep_credentials_for("https://a.example/old?t=1", "https://a.example/new?t=2", &mut same);
        assert_eq!(same, pairs());
        let mut moved = pairs();
        keep_credentials_for("https://a.example/old", "https://cdn.other.example/new", &mut moved);
        assert_eq!(moved, vec![("Referer".to_string(), "x".to_string())]);
        let mut scheme = pairs();
        keep_credentials_for("https://a.example/old", "http://a.example/old", &mut scheme);
        assert_eq!(scheme.len(), 1);
    }

    #[test]
    fn ftp_passwords_come_out_of_links_and_back() {
        let (bare, password, key) = take_ftp_password("ftp://me:p%40ss@files.example:2121/a.iso").unwrap();
        assert_eq!(bare, "ftp://me@files.example:2121/a.iso");
        assert_eq!((password.as_str(), key.as_str()), ("p%40ss", "ftp://me@files.example:2121"));
        assert_eq!(ftp_login_key(&bare).as_deref(), Some("ftp://me@files.example:2121"));
        assert_eq!(with_ftp_password(&bare, &password).as_deref(), Some("ftp://me:p%40ss@files.example:2121/a.iso"));
        // Not the same key over TLS and without: the password never moves from one to the other.
        assert_eq!(ftp_login_key("ftps://me@h.example/a").as_deref(), Some("ftps://me@h.example:21"));
        assert_ne!(ftp_login_key("ftp://me@h.example/a"), ftp_login_key("ftps://me@h.example/a"));
        // Nothing to take: no password, no user, or not FTP.
        assert!(take_ftp_password("ftp://me@h.example/a").is_none());
        assert!(take_ftp_password("ftp://h.example/a").is_none());
        assert!(take_ftp_password("https://me:x@h.example/a").is_none());
        assert!(with_ftp_password("https://h.example/a", "x").is_none());
    }

    #[test]
    fn header_map_skips_invalid_pairs() {
        let map = header_map(&[("Referer".into(), "https://a/".into()), ("Bad Name".into(), "x".into())]);
        assert_eq!(map.len(), 1);
    }
}
