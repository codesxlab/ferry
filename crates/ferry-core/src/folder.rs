//! Listing a whole folder to download: an FTP folder (`MLSD`, else `LIST`) or a web server's index page ("Index of
//! /pub/…", Apache, nginx, lighttpd and the like), with its subfolders.
//!
//! Only links inside the folder are followed: the same scheme, host and port, a path under the folder's own, and no
//! query, so the parent link, sorting links and other sites are left out. Depth and the numbers of folders and files
//! are limited ([`Limits`]). Every folder and file name is cleaned like any file name ([`crate::naming::sanitize`]),
//! so nothing a listing says can place a file outside the folder it is downloaded to.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use futures_util::StreamExt;
use percent_encoding::percent_decode_str;
use reqwest::Url;

use crate::engine::{Proxy, Settings};
use crate::error::{Error, Result};
use crate::{http, naming, rules};

/// An index page larger than this is not read further.
const MAX_PAGE: usize = 8 << 20;

/// How far a listing goes.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Subfolder levels below the folder itself.
    pub depth: usize,
    pub folders: usize,
    pub files: usize,
    /// For the whole listing.
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self { depth: 10, folders: 1000, files: 20_000, timeout: Duration::from_secs(180) }
    }
}

/// A file in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderItem {
    pub url: String,
    /// The folders between the listed folder and the file, each a clean name.
    pub folders: Vec<String>,
    /// A clean file name.
    pub name: String,
    /// Known from FTP listings; index pages do not say it reliably.
    pub size: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct FolderListing {
    /// The folder's own name (clean), to download it into a folder of that name.
    pub name: String,
    pub items: Vec<FolderItem>,
    /// A limit was reached: there is more than listed.
    pub truncated: bool,
}

/// Whether `link` names a folder that can be listed: an http(s) or ftp(s) link whose path ends with `/`.
pub fn is_folder_link(link: &str) -> bool {
    Url::parse(link).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https" | "ftp" | "ftps") && u.path().ends_with('/') && u.query().is_none()
    })
}

/// Lists `link` and its subfolders. `headers` (cookies, referrer) go with every page request; site rules apply as for
/// downloads. Blocks the calling thread (it runs its own small runtime), so call it off the UI thread.
pub fn list_blocking(
    link: &str,
    settings: &Settings,
    headers: &[(String, String)],
    limits: &Limits,
) -> Result<FolderListing> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Other(format!("cannot start a runtime: {e}")))?;
    runtime.block_on(async {
        tokio::time::timeout(limits.timeout, list(link, settings, headers, limits))
            .await
            .map_err(|_| Error::Network("the folder took too long to list".into()))?
    })
}

/// Lists `link` and its subfolders; see [`list_blocking`].
pub async fn list(
    link: &str,
    settings: &Settings,
    headers: &[(String, String)],
    limits: &Limits,
) -> Result<FolderListing> {
    let url = Url::parse(link).map_err(|_| Error::InvalidUrl(link.to_string()))?;
    if !is_folder_link(link) {
        return Err(Error::InvalidUrl(format!("{link} is not a folder")));
    }
    let rule = url.host_str().and_then(|h| rules::find(&settings.site_rules, h));
    let proxy = rule.and_then(|r| r.proxy.clone()).unwrap_or_else(|| settings.proxy.clone());
    match url.scheme() {
        "ftp" | "ftps" => list_ftp(&url, settings, &proxy, limits).await,
        _ => {
            let client = http::client(&Settings { proxy, ..settings.clone() })?;
            let pairs = match rule {
                Some(rule) => rules::merge_headers(rule, headers),
                None => headers.to_vec(),
            };
            list_http(&client, url, &http::header_map(&pairs), limits).await
        }
    }
}

async fn list_ftp(url: &Url, settings: &Settings, proxy: &Proxy, limits: &Limits) -> Result<FolderListing> {
    let host = url.host_str().unwrap_or_default();
    let from_environment =
        *proxy == Proxy::System && crate::ftp::environment_proxy_applies(host, |k| std::env::var(k).ok());
    if matches!(proxy, Proxy::Manual { .. }) || from_environment {
        return Err(Error::ProxyUnsupported);
    }
    let target = crate::ftp::FtpTarget::folder(url, settings.connect_timeout)?;
    let (found, truncated) = target.list_tree(limits).await?;
    let items = found
        .into_iter()
        .map(|f| {
            let mut segments = f.folders.clone();
            segments.push(f.name.clone());
            FolderItem {
                url: child_url(url, &segments),
                folders: f.folders.iter().map(|n| naming::sanitize(n)).collect(),
                name: naming::sanitize(&f.name),
                size: Some(f.size),
            }
        })
        .collect();
    Ok(FolderListing { name: folder_name(url), items, truncated })
}

/// `base` (a folder) with more path segments, each percent-encoded as needed.
fn child_url(base: &Url, segments: &[String]) -> String {
    let mut url = base.clone();
    if let Ok(mut path) = url.path_segments_mut() {
        path.pop_if_empty().extend(segments);
    }
    url.to_string()
}

/// The last folder name of `url`, clean; the host for the top of a server.
fn folder_name(url: &Url) -> String {
    let last = url.path_segments().and_then(|mut s| s.rfind(|p| !p.is_empty()).map(str::to_string));
    match last {
        Some(name) => naming::sanitize(&percent_decode_str(&name).decode_utf8_lossy()),
        None => naming::sanitize(url.host_str().unwrap_or("folder")),
    }
}

async fn list_http(
    client: &reqwest::Client,
    url: Url,
    headers: &reqwest::header::HeaderMap,
    limits: &Limits,
) -> Result<FolderListing> {
    // The top folder as the server names it (a redirect may add the final slash or move it).
    let (top, first_page) = fetch_page(client, url, headers).await?;
    if !top.path().ends_with('/') {
        return Err(Error::Other("the link leads to a file, not a folder".into()));
    }
    let mut items = Vec::new();
    let mut truncated = false;
    let mut seen_files = HashSet::new();
    let mut seen_folders = HashSet::from([top.as_str().to_string()]);
    let mut pending = VecDeque::from([(top.clone(), Some(first_page), 0usize)]);
    while let Some((page_url, page, depth)) = pending.pop_front() {
        let html = match page {
            Some(html) => html,
            None => match fetch_page(client, page_url.clone(), headers).await {
                // A subfolder that moved elsewhere is not followed.
                Ok((final_url, html)) if final_url.path().starts_with(top.path()) => html,
                Ok(_) => continue,
                // One subfolder that fails does not end the listing.
                Err(e) if !matches!(e, Error::Network(_)) => continue,
                Err(e) => return Err(e),
            },
        };
        for link in hrefs(&html) {
            let Some(target) = inside(&top, &page_url, &link) else { continue };
            if target.path().ends_with('/') {
                if !seen_folders.insert(target.as_str().to_string()) {
                    continue;
                }
                if depth + 1 > limits.depth || seen_folders.len() > limits.folders + 1 {
                    truncated = true;
                    continue;
                }
                pending.push_back((target, None, depth + 1));
            } else if seen_files.insert(target.as_str().to_string()) {
                if items.len() >= limits.files {
                    truncated = true;
                    break;
                }
                let mut names = relative_names(&top, &target);
                let Some(name) = names.pop() else { continue };
                items.push(FolderItem { url: target.to_string(), folders: names, name, size: None });
            }
        }
    }
    Ok(FolderListing { name: folder_name(&top), items, truncated })
}

/// Reads an HTML page (at most [`MAX_PAGE`]); returns where it ended up after redirects.
async fn fetch_page(client: &reqwest::Client, url: Url, headers: &reqwest::header::HeaderMap) -> Result<(Url, String)> {
    let resp = client.get(url).headers(headers.clone()).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status(status.as_u16()));
    }
    let html = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.to_ascii_lowercase().contains("html"));
    if !html {
        return Err(Error::Other("the link does not lead to a folder listing".into()));
    }
    let final_url = resp.url().clone();
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        let room = MAX_PAGE - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() >= MAX_PAGE {
            break;
        }
    }
    Ok((final_url, String::from_utf8_lossy(&body).into_owned()))
}

/// `link` from `page`, if it lies inside `top`: same scheme, host and port, no query, a path under `top`'s and not
/// `top` itself. The fragment is dropped.
fn inside(top: &Url, page: &Url, link: &str) -> Option<Url> {
    let mut target = page.join(link.trim()).ok()?;
    target.set_fragment(None);
    let same_place = target.scheme() == top.scheme()
        && target.host_str() == top.host_str()
        && target.port_or_known_default() == top.port_or_known_default();
    let under = target.path().len() > top.path().len() && target.path().starts_with(top.path());
    (same_place && under && target.query().is_none() && target.username().is_empty()).then_some(target)
}

/// The clean names from `top` down to `target` (folders, then the file).
fn relative_names(top: &Url, target: &Url) -> Vec<String> {
    target.path()[top.path().len()..]
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| naming::sanitize(&percent_decode_str(s).decode_utf8_lossy()))
        .collect()
}

/// Every `href` value in `html`, entities decoded. Index pages are plain enough for this; a real parser would only add
/// links that are not inside the folder anyway.
fn hrefs(html: &str) -> Vec<String> {
    // ASCII lower-casing keeps every byte where it was.
    let lower = html.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("href") {
        let after_name = at + i + 4;
        at = after_name;
        let rest = html[after_name..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => rest[1..].find(quote).map(|end| &rest[1..1 + end]),
            Some(_) => Some(rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or_default()),
            None => None,
        };
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            found.push(decode_entities(value));
        }
    }
    found
}

/// `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;` and numeric entities.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.find(';').filter(|&s| s <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn reads_links_from_index_pages() {
        let apache = r#"<tr><td><a href="?C=N;O=D">Name</a></td></tr>
            <tr><td><a href="/pub/">Parent Directory</a></td></tr>
            <tr><td><a href="hello-2.12.tar.gz">hello-2.12.tar.gz</a></td></tr>
            <tr><td><a HREF = 'sub%20dir/'>sub dir/</a></td></tr>
            <a href=plain.txt>plain</a> <a href="a&amp;b.iso">a&amp;b</a> <a href="&#x61;.bin">x</a>"#;
        assert_eq!(
            hrefs(apache),
            ["?C=N;O=D", "/pub/", "hello-2.12.tar.gz", "sub%20dir/", "plain.txt", "a&b.iso", "a.bin"]
        );
    }

    #[test]
    fn follows_only_links_inside_the_folder() {
        let top = url("https://h.example/pub/gnu/");
        let page = url("https://h.example/pub/gnu/hello/");
        let ok = |l: &str| inside(&top, &page, l).map(|u| u.to_string());
        assert_eq!(ok("a.tar.gz").as_deref(), Some("https://h.example/pub/gnu/hello/a.tar.gz"));
        assert_eq!(ok("old/").as_deref(), Some("https://h.example/pub/gnu/hello/old/"));
        assert_eq!(ok("a.iso#x").as_deref(), Some("https://h.example/pub/gnu/hello/a.iso"));
        for outside in [
            "../",
            "../../",
            "/pub/",
            "%2e%2e/%2e%2e/etc/passwd",
            "?C=M;O=A",
            "a.iso?x=1",
            "https://other.example/pub/gnu/a",
            "http://h.example/pub/gnu/a",
            "https://h.example:8443/pub/gnu/a",
            "https://u:p@h.example/pub/gnu/a",
            "mailto:x@h.example",
            "/pub/gnu",
        ] {
            assert_eq!(ok(outside), None, "{outside}");
        }
    }

    #[test]
    fn names_are_clean() {
        let top = url("https://h.example/pub/");
        let target = url("https://h.example/pub/a%2Fb/..%5C..%5Cx/%2e%2ehidden.txt");
        let names = relative_names(&top, &target);
        assert!(names.iter().all(|n| !n.contains(['/', '\\']) && !n.starts_with('.')), "{names:?}");
        assert_eq!(folder_name(&url("https://h.example/pub/debian%20cd/")), "debian cd");
        assert_eq!(folder_name(&url("ftp://ftp.example.org/")), "ftp.example.org");
    }

    #[test]
    fn child_links_are_encoded() {
        let base = url("ftp://ftp.example.org/pub/my files/");
        assert_eq!(
            child_url(&base, &["a b".into(), "c#d.iso".into()]),
            "ftp://ftp.example.org/pub/my%20files/a%20b/c%23d.iso"
        );
    }

    #[test]
    fn knows_folder_links() {
        assert!(is_folder_link("https://h.example/pub/"));
        assert!(is_folder_link("ftp://h.example/"));
        assert!(!is_folder_link("https://h.example/pub/a.iso"));
        assert!(!is_folder_link("https://h.example/pub/?C=N"));
        assert!(!is_folder_link("file:///home/"));
    }
}
