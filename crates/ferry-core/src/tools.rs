//! The helper programs videos need: finding yt-dlp, ffmpeg and Deno, and setting up Ferry's own copies of yt-dlp
//! and Deno.
//!
//! Ferry's copies live in `<data dir>/tools/`. Each is downloaded from the program's latest GitHub release and kept
//! only if its SHA-256 matches the checksum published with that release (`SHA2-256SUMS` for yt-dlp, a
//! `.sha256sum` file next to each Deno archive). A copy on the PATH (from the system's packages) is used when Ferry
//! has none of its own.
//!
//! yt-dlp runs YouTube's player code with a JavaScript runtime, Deno by default; without one, YouTube offers fewer
//! formats. Ferry hands its Deno to yt-dlp with `--js-runtimes` ([`crate::video`]).
//!
//! On Windows, which has no ffmpeg package of its own, Ferry also sets up ffmpeg: the builds yt-dlp's authors make
//! for it (FFmpeg-Builds, `checksums.sha256`), unpacked into `<data dir>/tools/ffmpeg/` with their libraries.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::fsx::{exe, is_executable, on_path};

const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const DENO_RELEASES: &str = "https://github.com/denoland/deno/releases";
/// Deno's program is about 100 MB; an archive entry far larger than that is not Deno.
const DENO_MAX_SIZE: u64 = 512 << 20;
const FFMPEG_RELEASE: &str = "https://github.com/yt-dlp/FFmpeg-Builds/releases/latest/download";
/// All of ffmpeg's programs and libraries together are about 250 MB.
const FFMPEG_MAX_SIZE: u64 = 1 << 30;

/// Where Ferry keeps its own helper programs.
pub fn tools_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tools")
}

/// Ferry's own yt-dlp, else one on the PATH.
pub fn find_ytdlp(data_dir: &Path) -> Option<PathBuf> {
    let own = tools_dir(data_dir).join(exe("yt-dlp"));
    if is_executable(&own) { Some(own) } else { on_path("yt-dlp") }
}

/// Ferry's own ffmpeg, else one on the PATH. The Flatpak finds the GNOME runtime's `/usr/bin/ffmpeg` there; its
/// codecs come from `org.freedesktop.Platform.codecs-extra`, installed with the runtime. The .deb recommends the
/// system's package.
pub fn find_ffmpeg(data_dir: &Path) -> Option<PathBuf> {
    [ffmpeg_dir(data_dir).join(exe("ffmpeg")), tools_dir(data_dir).join(exe("ffmpeg"))]
        .into_iter()
        .find(|p| is_executable(p))
        .or_else(|| on_path("ffmpeg"))
}

/// Where Ferry's own ffmpeg (Windows) lives, with ffprobe and the libraries both need.
fn ffmpeg_dir(data_dir: &Path) -> PathBuf {
    tools_dir(data_dir).join("ffmpeg")
}

/// The FFmpeg-Builds archive for this system: the build with shared libraries, half the download of the static one.
fn ffmpeg_asset() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("ffmpeg-master-latest-win64-gpl-shared.zip"),
        ("windows", "aarch64") => Some("ffmpeg-master-latest-winarm64-gpl-shared.zip"),
        _ => None,
    }
}

/// Whether Ferry sets up its own ffmpeg on this system (Windows); elsewhere the system's packages provide it.
pub fn can_install_ffmpeg() -> bool {
    ffmpeg_asset().is_some()
}

/// Downloads the latest ffmpeg build into `<data dir>/tools/ffmpeg/`, checked against the release's checksums, and
/// returns its version. Windows only ([`can_install_ffmpeg`]). Blocks the calling thread.
pub fn install_ffmpeg(data_dir: &Path) -> Result<String> {
    block_on(install_ffmpeg_async(data_dir))
}

/// Ferry's own Deno, else one on the PATH.
pub fn find_deno(data_dir: &Path) -> Option<PathBuf> {
    let own = tools_dir(data_dir).join(exe("deno"));
    if is_executable(&own) { Some(own) } else { on_path("deno") }
}

/// Whether `path` is Ferry's own copy (it can be updated) rather than the system's.
pub fn is_own(path: &Path, data_dir: &Path) -> bool {
    path.starts_with(tools_dir(data_dir))
}

/// The version a program reports with `--version` (its first line), if it runs.
pub fn version(program: &Path) -> Option<String> {
    first_line_of(program, "--version")
}

/// The first line a program prints when run with `flag`.
fn first_line_of(program: &Path, flag: &str) -> Option<String> {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, crate::fsx::CREATE_NO_WINDOW);
    let out = command.arg(flag).stdin(std::process::Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

/// The version Deno reports: `deno 2.9.8 (stable, …)` → `2.9.8`.
pub fn deno_version(program: &Path) -> Option<String> {
    deno_number(&version(program)?)
}

fn deno_number(first_line: &str) -> Option<String> {
    let number = first_line.strip_prefix("deno ")?.split_whitespace().next()?;
    is_version(number).then(|| number.to_string())
}

/// `2.9.8`: digits and dots only, so it is safe in a download link.
fn is_version(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'.') && text.as_bytes()[0].is_ascii_digit()
}

/// The release file for this system and processor.
fn asset() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("yt-dlp_linux"),
        ("linux", "aarch64") => Ok("yt-dlp_linux_aarch64"),
        ("windows", "x86_64") => Ok("yt-dlp.exe"),
        ("windows", "aarch64") => Ok("yt-dlp_arm64.exe"),
        ("macos", _) => Ok("yt-dlp_macos"),
        (os, arch) => Err(Error::Other(format!("no yt-dlp build for {os} on {arch}"))),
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
    block_on(install_ytdlp_async(data_dir))
}

/// Downloads the latest Deno into `<data dir>/tools/deno`, checked against the checksum published with its archive,
/// and returns its version. Ferry's copy is left alone when it already is the latest. Blocks the calling thread.
pub fn install_deno(data_dir: &Path) -> Result<String> {
    block_on(install_deno_async(data_dir))
}

fn block_on<T>(work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Other(format!("cannot start a runtime: {e}")))?;
    runtime.block_on(work)
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(format!("Ferry/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .https_only(true)
        .build()
        .map_err(|e| Error::Other(format!("cannot create the HTTP client: {e}")))
}

/// Saves `url` as `dest` and checks it against the SHA-256 `expected`; a file that does not match is deleted.
async fn fetch_checked(client: &reqwest::Client, url: &str, expected: &str, dest: &Path) -> Result<()> {
    let resp = client.get(url).send().await?.error_for_status()?;
    let mut hasher = Sha256::new();
    {
        use std::io::Write;
        let mut file = std::fs::File::create(dest)?;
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
        let _ = std::fs::remove_file(dest);
        return Err(Error::ChecksumMismatch { algo: "SHA-256", expected: expected.to_string(), actual });
    }
    Ok(())
}

/// Makes `partial` executable and puts it in `target`'s place.
fn put_in_place(partial: &Path, target: &Path) -> Result<()> {
    crate::fsx::make_executable(partial)?;
    std::fs::rename(partial, target)?;
    Ok(())
}

async fn install_ytdlp_async(data_dir: &Path) -> Result<String> {
    let name = asset()?;
    let client = client()?;
    let sums = client.get(format!("{RELEASE}/SHA2-256SUMS")).send().await?.error_for_status()?.text().await?;
    let expected = checksum_for(&sums, name).ok_or_else(|| Error::Other(format!("{name} is not in SHA2-256SUMS")))?;

    let dir = tools_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let partial = dir.join("yt-dlp.download");
    fetch_checked(&client, &format!("{RELEASE}/{name}"), &expected, &partial).await?;
    let target = dir.join(exe("yt-dlp"));
    put_in_place(&partial, &target)?;
    version(&target).ok_or_else(|| Error::Tool("the downloaded yt-dlp does not start".into()))
}

/// The Deno archive for this system and processor.
fn deno_asset() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("deno-x86_64-unknown-linux-gnu.zip"),
        ("linux", "aarch64") => Ok("deno-aarch64-unknown-linux-gnu.zip"),
        ("windows", "x86_64") => Ok("deno-x86_64-pc-windows-msvc.zip"),
        ("macos", "x86_64") => Ok("deno-x86_64-apple-darwin.zip"),
        ("macos", "aarch64") => Ok("deno-aarch64-apple-darwin.zip"),
        (os, arch) => Err(Error::Other(format!("no Deno build for {os} on {arch}"))),
    }
}

/// The version of Deno's latest release, read from where `releases/latest` leads (`…/releases/tag/v2.9.8`). The
/// files are then fetched from that release, so the checksum and the archive always belong together.
async fn latest_deno(client: &reqwest::Client) -> Result<String> {
    let resp = client.head(format!("{DENO_RELEASES}/latest")).send().await?.error_for_status()?;
    let tag = resp.url().path().rsplit('/').next().unwrap_or_default();
    tag.strip_prefix('v')
        .filter(|v| is_version(v))
        .map(str::to_string)
        .ok_or_else(|| Error::Other(format!("cannot read Deno's latest release from {}", resp.url())))
}

async fn install_deno_async(data_dir: &Path) -> Result<String> {
    let name = deno_asset()?;
    let client = client()?;
    let latest = latest_deno(&client).await?;
    let dir = tools_dir(data_dir);
    let target = dir.join(exe("deno"));
    if is_executable(&target) && deno_version(&target).as_deref() == Some(latest.as_str()) {
        return Ok(latest);
    }
    let base = format!("{DENO_RELEASES}/download/v{latest}");
    let sums = client.get(format!("{base}/{name}.sha256sum")).send().await?.error_for_status()?.text().await?;
    let expected =
        checksum_for(&sums, name).ok_or_else(|| Error::Other(format!("no checksum for {name} in its .sha256sum")))?;

    std::fs::create_dir_all(&dir)?;
    let archive = dir.join("deno.zip.download");
    fetch_checked(&client, &format!("{base}/{name}"), &expected, &archive).await?;
    let partial = dir.join("deno.download");
    let unpacked = unpack_deno(&archive, &partial);
    let _ = std::fs::remove_file(&archive);
    if let Err(e) = unpacked {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    put_in_place(&partial, &target)?;
    deno_version(&target).ok_or_else(|| Error::Tool("the downloaded Deno does not start".into()))
}

async fn install_ffmpeg_async(data_dir: &Path) -> Result<String> {
    let name = ffmpeg_asset().ok_or_else(|| Error::Other("Ferry sets up ffmpeg on Windows only".into()))?;
    let client = client()?;
    let sums =
        client.get(format!("{FFMPEG_RELEASE}/checksums.sha256")).send().await?.error_for_status()?.text().await?;
    let expected =
        checksum_for(&sums, name).ok_or_else(|| Error::Other(format!("{name} is not in checksums.sha256")))?;

    let tools = tools_dir(data_dir);
    std::fs::create_dir_all(&tools)?;
    let archive = tools.join("ffmpeg.zip.download");
    fetch_checked(&client, &format!("{FFMPEG_RELEASE}/{name}"), &expected, &archive).await?;
    let staging = tools.join("ffmpeg.download");
    let _ = std::fs::remove_dir_all(&staging);
    let unpacked =
        std::fs::create_dir_all(&staging).map_err(Error::from).and_then(|()| unpack_ffmpeg(&archive, &staging));
    let _ = std::fs::remove_file(&archive);
    if let Err(e) = unpacked {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    // The old copy goes aside first (a running ffmpeg on Windows keeps its files), the new one takes its place, and
    // the old one is deleted last; a failed swap puts the old one back.
    let target = ffmpeg_dir(data_dir);
    let old = tools.join("ffmpeg.old");
    let _ = std::fs::remove_dir_all(&old);
    let had_old = target.exists();
    if had_old {
        std::fs::rename(&target, &old)?;
    }
    if let Err(e) = std::fs::rename(&staging, &target) {
        if had_old {
            let _ = std::fs::rename(&old, &target);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e.into());
    }
    let _ = std::fs::remove_dir_all(&old);
    // "ffmpeg version N-118000-g1234abcd-20261207 Copyright …" → "N-118000-g1234abcd-20261207".
    first_line_of(&target.join(exe("ffmpeg")), "-version")
        .and_then(|line| line.split_whitespace().nth(2).map(str::to_string))
        .ok_or_else(|| Error::Tool("the downloaded ffmpeg does not start".into()))
}

/// Takes ffmpeg, ffprobe and their libraries (`<top folder>/bin/*.exe|*.dll`, not ffplay) out of the archive into
/// `dest`, flat. Names with any other shape are skipped, so nothing lands outside `dest`.
fn unpack_ffmpeg(archive: &Path, dest: &Path) -> Result<()> {
    let bad = |e: zip::result::ZipError| Error::Other(format!("the ffmpeg archive cannot be read: {e}"));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?).map_err(bad)?;
    let mut total = 0u64;
    let mut found = (false, false);
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(bad)?;
        if !entry.is_file() {
            continue;
        }
        let name = entry.name().map_err(bad)?.into_owned();
        let parts: Vec<&str> = name.split('/').collect();
        let [_, "bin", file] = parts.as_slice() else { continue };
        let lower = file.to_ascii_lowercase();
        let wanted = (lower.ends_with(".exe") || lower.ends_with(".dll")) && lower != "ffplay.exe";
        if !wanted || file.contains(['\\', ':']) || file.starts_with('.') {
            continue;
        }
        let file = file.to_string();
        total += entry.size();
        if total > FFMPEG_MAX_SIZE {
            return Err(Error::Other("the ffmpeg archive is far larger than ffmpeg".into()));
        }
        let mut out = std::fs::File::create(dest.join(&file))?;
        let copied = std::io::copy(&mut std::io::Read::take(&mut entry, FFMPEG_MAX_SIZE), &mut out)?;
        if copied != entry.size() {
            return Err(Error::Other("the ffmpeg archive is incomplete".into()));
        }
        out.sync_all()?;
        found.0 |= lower == "ffmpeg.exe";
        found.1 |= lower == "ffprobe.exe";
    }
    if found != (true, true) {
        return Err(Error::Other("the ffmpeg archive does not hold ffmpeg and ffprobe".into()));
    }
    Ok(())
}

/// Takes the program (`deno`, `deno.exe` on Windows) out of the release archive (its only file) into `dest`.
fn unpack_deno(archive: &Path, dest: &Path) -> Result<()> {
    let bad = |e: zip::result::ZipError| Error::Other(format!("the Deno archive cannot be read: {e}"));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?).map_err(bad)?;
    let mut entry = zip.by_name(&exe("deno")).map_err(bad)?;
    if !entry.is_file() || entry.size() > DENO_MAX_SIZE {
        return Err(Error::Other("the Deno archive does not hold the program".into()));
    }
    let mut out = std::fs::File::create(dest)?;
    // At most the size the archive states (and never more than the limit), whatever the data inflates to.
    let copied = std::io::copy(&mut std::io::Read::take(&mut entry, DENO_MAX_SIZE), &mut out)?;
    if copied != entry.size() {
        return Err(Error::Other("the Deno archive is incomplete".into()));
    }
    out.sync_all()?;
    Ok(())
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
        assert_eq!(checksum_for(&sums, "yt-dlp_linux_aarch64"), Some(a.clone()));
        assert_eq!(checksum_for(&sums, "yt-dlp.exe"), None);
        assert_eq!(checksum_for("nothex  yt-dlp_linux", "yt-dlp_linux"), None);
        // Deno's .sha256sum files hold one line of the same form.
        let deno = format!("{a}  deno-x86_64-unknown-linux-gnu.zip\n");
        assert_eq!(checksum_for(&deno, "deno-x86_64-unknown-linux-gnu.zip"), Some(a.clone()));
    }

    #[test]
    fn reads_the_deno_version() {
        assert_eq!(deno_number("deno 2.9.8 (stable, release, x86_64-unknown-linux-gnu)").as_deref(), Some("2.9.8"));
        assert_eq!(deno_number("deno 2.10.0").as_deref(), Some("2.10.0"));
        assert_eq!(deno_number("node v22.0.0"), None);
        assert_eq!(deno_number("deno ../evil"), None);
        assert!(!is_version("") && !is_version(".1") && !is_version("2.9.8-rc1"));
    }

    #[test]
    fn takes_the_program_out_of_the_archive() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ferry-deno-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("deno.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file(exe("deno"), zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"#!/bin/sh\necho deno 9.9.9\n").unwrap();
        zip.finish().unwrap();
        let dest = dir.join("deno.download");
        unpack_deno(&archive, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho deno 9.9.9\n");

        // An archive without the program is refused.
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("README", zip::write::SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
        assert!(unpack_deno(&archive, &dest).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn takes_ffmpeg_and_its_libraries_out_of_the_archive() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ferry-ffmpeg-{}", std::process::id()));
        let dest = dir.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        let archive = dir.join("ffmpeg.zip");
        let write = |names: &[&str]| {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            for name in names {
                zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                zip.write_all(name.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        };
        write(&[
            "ffmpeg-master/bin/ffmpeg.exe",
            "ffmpeg-master/bin/ffprobe.exe",
            "ffmpeg-master/bin/ffplay.exe",
            "ffmpeg-master/bin/avcodec-62.dll",
            "ffmpeg-master/doc/ffmpeg.html",
            "ffmpeg-master/bin/../../evil.dll",
            "ffmpeg-master/bin/sub/x.dll",
        ]);
        unpack_ffmpeg(&archive, &dest).unwrap();
        let mut names: Vec<String> =
            std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["avcodec-62.dll", "ffmpeg.exe", "ffprobe.exe"]);
        assert!(!dir.join("evil.dll").exists());

        // Without ffprobe the archive is refused.
        write(&["ffmpeg-master/bin/ffmpeg.exe"]);
        assert!(unpack_ffmpeg(&archive, &dir.join("out")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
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
