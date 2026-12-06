//! The helper programs videos need: finding yt-dlp and ffmpeg, and setting up Ferry's own copy of yt-dlp.
//!
//! Ferry's copy lives in `<data dir>/tools/`. It is downloaded from yt-dlp's latest GitHub release and kept only if
//! its SHA-256 matches the `SHA2-256SUMS` file published with that release. A copy on the PATH (from the system's
//! packages) is used when Ferry has none of its own.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";

/// Where Ferry keeps its own helper programs.
pub fn tools_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tools")
}

/// Ferry's own yt-dlp, else one on the PATH.
pub fn find_ytdlp(data_dir: &Path) -> Option<PathBuf> {
    let own = tools_dir(data_dir).join("yt-dlp");
    if is_executable(&own) { Some(own) } else { on_path("yt-dlp") }
}

/// Ferry's own ffmpeg, else one on the PATH. The Flatpak finds the GNOME runtime's `/usr/bin/ffmpeg` there; its
/// codecs come from `org.freedesktop.Platform.codecs-extra`, installed with the runtime. The .deb recommends the
/// system's package.
pub fn find_ffmpeg(data_dir: &Path) -> Option<PathBuf> {
    let own = tools_dir(data_dir).join("ffmpeg");
    if is_executable(&own) { Some(own) } else { on_path("ffmpeg") }
}

/// Whether `path` is Ferry's own copy (it can be updated) rather than the system's.
pub fn is_own(path: &Path, data_dir: &Path) -> bool {
    path.starts_with(tools_dir(data_dir))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| is_executable(p))
}

/// The version a program reports with `--version` (its first line), if it runs.
pub fn version(program: &Path) -> Option<String> {
    let out = std::process::Command::new(program).arg("--version").stdin(std::process::Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

/// The release file for this processor.
fn asset() -> Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("yt-dlp_linux"),
        "aarch64" => Ok("yt-dlp_linux_aarch64"),
        other => Err(Error::Other(format!("no yt-dlp build for {other}"))),
    }
}

/// The SHA-256 a `SHA2-256SUMS` file lists for `name`.
pub(crate) fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hex = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        (file == name && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_lowercase())
    })
}

/// Downloads the latest yt-dlp into `<data dir>/tools/yt-dlp`, checked against the release's checksums, and returns
/// the version it reports. Blocks the calling thread (it runs its own small runtime), so call it off the UI thread.
pub fn install_ytdlp(data_dir: &Path) -> Result<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Other(format!("cannot start a runtime: {e}")))?;
    runtime.block_on(install_ytdlp_async(data_dir))
}

async fn install_ytdlp_async(data_dir: &Path) -> Result<String> {
    let name = asset()?;
    let client = reqwest::Client::builder()
        .user_agent(format!("Ferry/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .https_only(true)
        .build()
        .map_err(|e| Error::Other(format!("cannot create the HTTP client: {e}")))?;
    let sums = client.get(format!("{RELEASE}/SHA2-256SUMS")).send().await?.error_for_status()?.text().await?;
    let expected = checksum_for(&sums, name).ok_or_else(|| Error::Other(format!("{name} is not in SHA2-256SUMS")))?;

    let dir = tools_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let partial = dir.join("yt-dlp.download");
    let resp = client.get(format!("{RELEASE}/{name}")).send().await?.error_for_status()?;
    let mut hasher = Sha256::new();
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&partial)?;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            hasher.update(&chunk);
            file.write_all(&chunk)?;
        }
        file.sync_all()?;
    }
    let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        let _ = std::fs::remove_file(&partial);
        return Err(Error::ChecksumMismatch { algo: "SHA-256", expected, actual });
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755))?;
    let target = dir.join("yt-dlp");
    std::fs::rename(&partial, &target)?;
    version(&target).ok_or_else(|| Error::Tool("the downloaded yt-dlp does not start".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_checksum_of_one_file() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  yt-dlp\n{b}  yt-dlp_linux\n{a} *yt-dlp_linux_aarch64\n");
        assert_eq!(checksum_for(&sums, "yt-dlp_linux"), Some("b".repeat(64)));
        assert_eq!(checksum_for(&sums, "yt-dlp_linux_aarch64"), Some(a));
        assert_eq!(checksum_for(&sums, "yt-dlp.exe"), None);
        assert_eq!(checksum_for("nothex  yt-dlp_linux", "yt-dlp_linux"), None);
    }

    #[test]
    fn own_copies_win_over_the_path() {
        let dir = std::env::temp_dir().join(format!("ferry-tools-{}", std::process::id()));
        let tools = tools_dir(&dir);
        std::fs::create_dir_all(&tools).unwrap();
        let own = tools.join("yt-dlp");
        std::fs::write(&own, "#!/bin/sh\necho 2099.01.01\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_ytdlp(&dir), Some(own.clone()));
        assert!(is_own(&own, &dir));
        assert_eq!(version(&own).as_deref(), Some("2099.01.01"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
