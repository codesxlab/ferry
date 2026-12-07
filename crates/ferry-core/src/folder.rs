//! Listing a whole folder to download: an FTP folder (`MLSD`, else `LIST`) or a web server's index page ("Index of
//! /pub/…", Apache, nginx, lighttpd and the like), with its subfolders. Also the files of a GitHub release and of a
//! Hugging Face model or dataset, through their public APIs, with the SHA-256 each publishes as the checksum.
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
    /// Known from FTP listings and the APIs; index pages do not say it reliably.
    pub size: Option<u64>,
    /// Published by GitHub (`digest`) and Hugging Face (large files): the finished file must match it.
    pub checksum: Option<crate::Checksum>,
}

#[derive(Clone, Debug)]
pub struct FolderListing {
    /// The folder's own name (clean), to download it into a folder of that name.
    pub name: String,
    pub items: Vec<FolderItem>,
    /// A limit was reached: there is more than listed.
    pub truncated: bool,
}

/// What a link that can be listed is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listable {
    /// An FTP folder or a web server's folder page.
    Folder,
    GitHubRelease,
    HuggingFace,
}

/// Whether `link` can be listed, and as what.
pub fn listable(link: &str) -> Option<Listable> {
    let url = Url::parse(link).ok()?;
    if github_release(&url).is_some() {
        Some(Listable::GitHubRelease)
    } else if hugging_face(&url).is_some() {
        Some(Listable::HuggingFace)
    } else {
        is_folder_link(link).then_some(Listable::Folder)
    }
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
    // The listing itself stops at `limits.timeout` with what it found; this only catches a request that hangs.
    runtime.block_on(async {
        tokio::time::timeout(limits.timeout + Duration::from_secs(60), list(link, settings, headers, limits))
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
    if listable(link).is_none() {
        return Err(Error::InvalidUrl(format!("{link} is not a folder")));
    }
    if let Some(release) = github_release(&url) {
        let client = api_client(settings)?;
        return list_github(&client, &release, limits).await;
    }
    if let Some(repo) = hugging_face(&url) {
        let client = api_client(settings)?;
        // A token for private or gated repositories, from the browser or a site rule for huggingface.co.
        let headers = match rules::find(&settings.site_rules, "huggingface.co") {
            Some(rule) => rules::merge_headers(rule, headers),
            None => headers.to_vec(),
        };
        return list_hugging_face(&client, &repo, &headers, limits).await;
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
                checksum: None,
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
    let deadline = std::time::Instant::now() + limits.timeout;
    // The top folder as the server names it (a redirect may add the final slash or move it).
    let (top, first_page) = fetch_page(client, url.clone(), headers).await?;
    if !top.path().ends_with('/') {
        return Err(Error::Other("the link leads to a file, not a folder".into()));
    }
    // Cookies and other headers belong to the link they came with: none for another site the folder moved to.
    let no_headers = reqwest::header::HeaderMap::new();
    let headers = if same_origin(&url, &top) { headers } else { &no_headers };
    let mut items = Vec::new();
    let mut truncated = false;
    let mut seen_files = HashSet::new();
    let mut seen_folders = HashSet::from([top.as_str().to_string()]);
    let mut pending = VecDeque::from([(top.clone(), Some(first_page), 0usize)]);
    'pages: while let Some((page_url, page, depth)) = pending.pop_front() {
        let (base, html) = match page {
            Some(html) => (page_url, html),
            // Out of time: what was found so far, marked as not all.
            None if std::time::Instant::now() >= deadline => {
                truncated = true;
                break;
            }
            None => match fetch_page(client, page_url.clone(), headers).await {
                // A subfolder page that moved stays in the folder, and its links are read from where it is now.
                Ok((final_url, html)) if same_origin(&final_url, &top) && final_url.path().starts_with(top.path()) => {
                    (final_url, html)
                }
                // One that moved elsewhere, or fails, does not end the listing; it is just not in it.
                Ok(_) | Err(_) => {
                    truncated = true;
                    continue;
                }
            },
        };
        for link in hrefs(&html) {
            let Some(target) = inside(&top, &base, &link) else { continue };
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
                    break 'pages;
                }
                let mut names = relative_names(&top, &target);
                let Some(name) = names.pop() else { continue };
                items.push(FolderItem { url: target.to_string(), folders: names, name, size: None, checksum: None });
            }
        }
    }
    Ok(FolderListing { name: folder_name(&top), items, truncated })
}

/// The client for the GitHub and Hugging Face APIs: the general proxy, no site rules (these are fixed, known hosts).
fn api_client(settings: &Settings) -> Result<reqwest::Client> {
    http::client(settings)
}

/// A release on github.com: `/<owner>/<repo>/releases/tag/<tag>`, `/releases/latest` or `/releases`.
#[derive(Debug, PartialEq, Eq)]
struct GitHubRelease {
    owner: String,
    repo: String,
    /// None: the latest release.
    tag: Option<String>,
}

fn github_release(url: &Url) -> Option<GitHubRelease> {
    if url.scheme() != "https" || !matches!(url.host_str(), Some("github.com" | "www.github.com")) {
        return None;
    }
    let segments: Vec<String> = url
        .path_segments()?
        .filter(|s| !s.is_empty())
        .map(|s| percent_decode_str(s).decode_utf8_lossy().into_owned())
        .collect();
    let parts: Vec<&str> = segments.iter().map(String::as_str).collect();
    let (owner, repo, tag) = match parts.as_slice() {
        [owner, repo, "releases"] | [owner, repo, "releases", "latest"] => (*owner, *repo, None),
        [owner, repo, "releases", "tag", tag @ ..] if !tag.is_empty() => (*owner, *repo, Some(tag.join("/"))),
        _ => return None,
    };
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    (plain(owner) && plain(repo) && owner != "." && repo != "..").then(|| GitHubRelease {
        owner: owner.to_string(),
        repo: repo.to_string(),
        tag,
    })
}

#[derive(serde::Deserialize)]
struct GitHubReleaseInfo {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(serde::Deserialize)]
struct GitHubAsset {
    name: String,
    size: u64,
    browser_download_url: String,
    /// `sha256:<hex>`, on files uploaded since mid-2025.
    #[serde(default)]
    digest: Option<String>,
}

async fn list_github(client: &reqwest::Client, release: &GitHubRelease, limits: &Limits) -> Result<FolderListing> {
    let mut api = Url::parse("https://api.github.com/repos/").expect("a valid link");
    if let Ok(mut path) = api.path_segments_mut() {
        path.pop_if_empty().extend([release.owner.as_str(), release.repo.as_str(), "releases"]);
        match &release.tag {
            Some(tag) => path.extend(["tags", tag.as_str()]),
            None => path.push("latest"),
        };
    }
    let info: GitHubReleaseInfo = get_json(client, api, &[("Accept", "application/vnd.github+json")]).await?;
    let mut items = Vec::new();
    let mut truncated = false;
    for asset in info.assets {
        // Only GitHub's own download links.
        let Ok(link) = Url::parse(&asset.browser_download_url) else { continue };
        if link.scheme() != "https" || link.host_str() != Some("github.com") {
            continue;
        }
        if items.len() >= limits.files {
            truncated = true;
            break;
        }
        items.push(FolderItem {
            url: link.to_string(),
            folders: Vec::new(),
            name: naming::sanitize(&asset.name),
            size: Some(asset.size),
            checksum: asset.digest.as_deref().and_then(crate::Checksum::parse),
        });
    }
    let name = naming::sanitize(&format!("{}-{}", release.repo, info.tag_name));
    Ok(FolderListing { name, items, truncated })
}

/// A model or dataset on huggingface.co: `/<owner>/<name>` or `/datasets/<owner>/<name>`, optionally with
/// `/tree/<revision>/<folder>`.
#[derive(Debug, PartialEq, Eq)]
struct HuggingFaceRepo {
    /// "models" or "datasets", as the API names them.
    kind: &'static str,
    owner: String,
    name: String,
    revision: String,
    /// A folder inside the repository, without slashes at the ends; empty for all of it.
    path: String,
}

/// First path parts on huggingface.co that are pages, not owners.
const HF_PAGES: [&str; 22] = [
    "api",
    "blog",
    "chat",
    "collections",
    "docs",
    "enterprise",
    "join",
    "learn",
    "login",
    "models",
    "new",
    "notifications",
    "organizations",
    "papers",
    "posts",
    "pricing",
    "settings",
    "spaces",
    "tasks",
    "datasets",
    "inference",
    "storage",
];

fn hugging_face(url: &Url) -> Option<HuggingFaceRepo> {
    if url.scheme() != "https" || !matches!(url.host_str(), Some("huggingface.co" | "hf.co")) {
        return None;
    }
    let segments: Vec<String> = url
        .path_segments()?
        .filter(|s| !s.is_empty())
        .map(|s| percent_decode_str(s).decode_utf8_lossy().into_owned())
        .collect();
    let parts: Vec<&str> = segments.iter().map(String::as_str).collect();
    let (kind, rest) = match parts.as_slice() {
        ["datasets", rest @ ..] => ("datasets", rest),
        [first, ..] if HF_PAGES.contains(first) => return None,
        rest => ("models", rest),
    };
    let (owner, name, revision, path) = match rest {
        [owner, name] => (*owner, *name, "main", Vec::new()),
        [owner, name, "tree", revision, path @ ..] => (*owner, *name, *revision, path.to_vec()),
        _ => return None,
    };
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    let path_ok = path.iter().all(|p| !matches!(*p, "." | "..") && !p.chars().any(char::is_control));
    (plain(owner) && plain(name) && plain(revision) && path_ok).then(|| HuggingFaceRepo {
        kind,
        owner: owner.to_string(),
        name: name.to_string(),
        revision: revision.to_string(),
        path: path.join("/"),
    })
}

#[derive(serde::Deserialize)]
struct HuggingFaceEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    lfs: Option<HuggingFaceLfs>,
}

#[derive(serde::Deserialize)]
struct HuggingFaceLfs {
    /// The SHA-256 of the file.
    oid: String,
}

async fn list_hugging_face(
    client: &reqwest::Client,
    repo: &HuggingFaceRepo,
    headers: &[(String, String)],
    limits: &Limits,
) -> Result<FolderListing> {
    let mut api = Url::parse("https://huggingface.co/api/").expect("a valid link");
    if let Ok(mut path) = api.path_segments_mut() {
        path.pop_if_empty().extend([
            repo.kind,
            repo.owner.as_str(),
            repo.name.as_str(),
            "tree",
            repo.revision.as_str(),
        ]);
        path.extend(repo.path.split('/').filter(|p| !p.is_empty()));
    }
    api.query_pairs_mut().append_pair("recursive", "true");
    // A token the user gave for this site (gated models) goes along; nothing else from the browser.
    let auth: Vec<(&str, &str)> = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut items = Vec::new();
    let mut truncated = false;
    let mut next = Some(api);
    let mut pages = 0;
    while let Some(page) = next.take() {
        pages += 1;
        let (entries, link): (Vec<HuggingFaceEntry>, Option<Url>) = get_json_page(client, page, &auth).await?;
        for entry in entries.into_iter().filter(|e| e.kind == "file") {
            // Relative to the folder asked for; nothing outside it, no odd names.
            let Some(relative) = entry.path.strip_prefix(&repo.path).map(|r| r.trim_start_matches('/')) else {
                continue;
            };
            let raw: Vec<&str> = relative.split('/').collect();
            if raw.iter().any(|p| p.is_empty() || matches!(*p, "." | "..") || p.chars().any(char::is_control)) {
                continue;
            }
            if items.len() >= limits.files {
                truncated = true;
                break;
            }
            let mut download = Url::parse("https://huggingface.co/").expect("a valid link");
            if let Ok(mut path) = download.path_segments_mut() {
                path.pop_if_empty();
                if repo.kind == "datasets" {
                    path.push("datasets");
                }
                path.extend([repo.owner.as_str(), repo.name.as_str(), "resolve", repo.revision.as_str()]);
                path.extend(entry.path.split('/'));
            }
            let mut names: Vec<String> = raw.iter().map(|p| naming::sanitize(p)).collect();
            let name = names.pop().unwrap_or_default();
            items.push(FolderItem {
                url: download.to_string(),
                folders: names,
                name,
                size: Some(entry.size),
                checksum: entry.lfs.and_then(|l| crate::Checksum::parse(&format!("sha256:{}", l.oid))),
            });
        }
        // The API pages long listings; the next page must be on the same API.
        next = link.filter(|u| u.host_str() == Some("huggingface.co") && u.path().starts_with("/api/"));
        if truncated || pages > limits.folders {
            truncated |= next.is_some();
            break;
        }
    }
    let name = match repo.path.rsplit('/').next().filter(|p| !p.is_empty()) {
        Some(folder) => naming::sanitize(folder),
        None => naming::sanitize(&repo.name),
    };
    Ok(FolderListing { name, items, truncated })
}

/// Largest API answer read.
const MAX_JSON: usize = 32 << 20;

async fn get_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: Url,
    headers: &[(&str, &str)],
) -> Result<T> {
    get_json_page(client, url, headers).await.map(|(value, _)| value)
}

/// An API answer, and the next page its `Link` header names.
async fn get_json_page<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: Url,
    headers: &[(&str, &str)],
) -> Result<(T, Option<Url>)> {
    let mut request = client.get(url);
    for (k, v) in headers {
        request = request.header(*k, *v);
    }
    let resp = request.send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status(status.as_u16()));
    }
    let next = resp.headers().get(reqwest::header::LINK).and_then(|v| v.to_str().ok()).and_then(next_link);
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if body.len() + chunk.len() > MAX_JSON {
            return Err(Error::Other("the API answer is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    let value = serde_json::from_slice(&body).map_err(|e| Error::Other(format!("unexpected API answer: {e}")))?;
    Ok((value, next))
}

/// The `rel="next"` link of a `Link` header.
fn next_link(header: &str) -> Option<Url> {
    header.split(',').find_map(|part| {
        let (target, params) = part.split_once(';')?;
        params.split(';').any(|p| p.trim().eq_ignore_ascii_case("rel=\"next\"")).then_some(())?;
        Url::parse(target.trim().trim_start_matches('<').trim_end_matches('>')).ok()
    })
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

/// Same scheme, host and port.
fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme() && a.host_str() == b.host_str() && a.port_or_known_default() == b.port_or_known_default()
}

/// Whether two links have the same scheme, host and port: headers that came with one (cookies) may go with the
/// other.
pub fn same_site(a: &str, b: &str) -> bool {
    matches!((Url::parse(a), Url::parse(b)), (Ok(a), Ok(b)) if same_origin(&a, &b))
}

/// `link` from `page`, if it lies inside `top`: same scheme, host and port, no query, a path under `top`'s and not
/// `top` itself. The fragment is dropped.
fn inside(top: &Url, page: &Url, link: &str) -> Option<Url> {
    let mut target = page.join(link.trim()).ok()?;
    target.set_fragment(None);
    let same_place = same_origin(&target, top);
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
    fn reads_github_release_links() {
        let r = |s: &str| github_release(&url(s));
        assert_eq!(
            r("https://github.com/codesxlab/ferry/releases/tag/v0.3.1"),
            Some(GitHubRelease { owner: "codesxlab".into(), repo: "ferry".into(), tag: Some("v0.3.1".into()) })
        );
        assert_eq!(r("https://github.com/a/b/releases/latest").and_then(|r| r.tag), None);
        assert!(r("https://github.com/a/b/releases").is_some());
        assert_eq!(
            r("https://github.com/a/b/releases/tag/release%2F1.0").and_then(|r| r.tag).as_deref(),
            Some("release/1.0")
        );
        assert_eq!(r("https://github.com/a/b"), None);
        assert_eq!(r("https://github.com/a/b/releases/download/v1/x.zip"), None);
        assert_eq!(r("http://github.com/a/b/releases"), None);
        assert_eq!(r("https://github.com.evil.example/a/b/releases"), None);
        assert_eq!(listable("https://github.com/a/b/releases/latest"), Some(Listable::GitHubRelease));
    }

    #[test]
    fn reads_hugging_face_links() {
        let h = |s: &str| hugging_face(&url(s));
        let repo = h("https://huggingface.co/Qwen/Qwen3-0.6B").unwrap();
        assert_eq!((repo.kind, repo.owner.as_str(), repo.name.as_str()), ("models", "Qwen", "Qwen3-0.6B"));
        assert_eq!((repo.revision.as_str(), repo.path.as_str()), ("main", ""));
        let repo = h("https://huggingface.co/datasets/a/b/tree/v2/data/train").unwrap();
        assert_eq!((repo.kind, repo.revision.as_str(), repo.path.as_str()), ("datasets", "v2", "data/train"));
        assert_eq!(h("https://huggingface.co/docs/hub"), None);
        assert_eq!(h("https://huggingface.co/spaces/a/b"), None);
        assert_eq!(h("https://huggingface.co/a/b/resolve/main/model.safetensors"), None);
        assert_eq!(h("https://huggingface.co/a/b/tree/main/../../x"), None);
        assert_eq!(listable("https://hf.co/a/b"), Some(Listable::HuggingFace));
        assert_eq!(listable("https://example.com/pub/"), Some(Listable::Folder));
        assert_eq!(listable("https://example.com/a.iso"), None);
    }

    #[test]
    fn finds_the_next_page() {
        let header = r#"<https://huggingface.co/api/models/a/b/tree/main?recursive=true&cursor=xyz>; rel="next""#;
        assert_eq!(next_link(header).unwrap().query(), Some("recursive=true&cursor=xyz"));
        assert_eq!(next_link(r#"<https://x.example/1>; rel="prev""#), None);
    }

    #[test]
    fn same_site_means_scheme_host_and_port() {
        assert!(same_site("https://h.example/pub/", "https://h.example:443/pub/a.iso"));
        assert!(!same_site("https://h.example/pub/", "http://h.example/pub/a.iso"));
        assert!(!same_site("https://h.example/pub/", "https://mirror.example/pub/a.iso"));
        assert!(!same_site("https://h.example/", "https://h.example:8443/a"));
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
