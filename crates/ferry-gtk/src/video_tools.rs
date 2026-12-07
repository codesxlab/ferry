//! The state of the helper programs for videos, as both preference windows show it, and setting up yt-dlp and
//! Deno together.

use gettextrs::gettext;
use gtk::glib;
use gtk::prelude::*;

use crate::application::{Ferry, data_dir};
use crate::format::fill;

/// What the preferences say about yt-dlp, Deno and ffmpeg.
pub struct Status {
    pub ytdlp: String,
    pub deno: String,
    pub ffmpeg: String,
    /// The button reads "Update" rather than "Set Up": yt-dlp and Deno are both there.
    pub ytdlp_ready: bool,
}

/// "Version 1.2, Ferry's own copy" or "Version 1.2, from the system (/usr/bin/x)".
fn found(version: &str, path: &std::path::Path, own: bool) -> String {
    if own {
        // Translators: the placeholder is a version number
        fill(&gettext("Version {}, Ferry’s own copy"), &[version])
    } else {
        // Translators: the placeholders are a version number and a file path
        fill(&gettext("Version {}, from the system ({})"), &[version, &path.display().to_string()])
    }
}

/// Looks at both programs (running `--version`), off the UI thread.
pub async fn status() -> Status {
    gtk::gio::spawn_blocking(|| {
        let data = data_dir();
        let (ytdlp, has_ytdlp) = match ferry_core::tools::find_ytdlp(&data) {
            Some(path) => {
                let version = ferry_core::tools::version(&path).unwrap_or_else(|| "?".into());
                (found(&version, &path, ferry_core::tools::is_own(&path, &data)), true)
            }
            None => (gettext("Not set up: needed for videos"), false),
        };
        let (deno, has_deno) = match ferry_core::tools::find_deno(&data) {
            Some(path) => {
                let version = ferry_core::tools::deno_version(&path).unwrap_or_else(|| "?".into());
                (found(&version, &path, ferry_core::tools::is_own(&path, &data)), true)
            }
            None => (gettext("Not set up: YouTube may offer fewer formats, often not the best quality"), false),
        };
        let ffmpeg = match ferry_core::tools::find_ffmpeg(&data) {
            // Translators: the placeholder is a file path
            Some(path) => fill(&gettext("Found ({}): the best video and sound are joined"), &[&path.display().to_string()]),
            None if ferry_core::tools::can_install_ffmpeg() => gettext(
                "Not found: videos come as the best single file the site offers, often up to 720p. Set Up downloads ffmpeg too.",
            ),
            None => gettext(
                "Not found: videos come as the best single file the site offers, often up to 720p. Install ffmpeg from your system’s software to get the best quality.",
            ),
        };
        Status { ytdlp, deno, ffmpeg, ytdlp_ready: has_ytdlp && has_deno }
    })
    .await
    .unwrap_or(Status { ytdlp: String::new(), deno: String::new(), ffmpeg: String::new(), ytdlp_ready: false })
}

/// Downloads the latest yt-dlp and Deno (each checked against its published checksum) and tells the engine.
/// `report` gets a sentence for the user; `button` is insensitive meanwhile.
pub fn install(ferry: &Ferry, button: &gtk::Button, report: impl Fn(&str) + 'static) {
    button.set_sensitive(false);
    let (ferry, button) = (ferry.clone(), button.clone());
    glib::spawn_future_local(async move {
        let result = gtk::gio::spawn_blocking(|| {
            let data = data_dir();
            let ytdlp = ferry_core::tools::install_ytdlp(&data);
            // Deno only after yt-dlp worked: without yt-dlp it is of no use.
            let deno = ytdlp.as_ref().ok().map(|_| ferry_core::tools::install_deno(&data));
            // ffmpeg too where Ferry provides it (Windows); elsewhere it comes from the system.
            let ffmpeg = (ytdlp.is_ok() && ferry_core::tools::can_install_ffmpeg())
                .then(|| ferry_core::tools::install_ffmpeg(&data));
            (ytdlp, deno, ffmpeg)
        })
        .await;
        button.set_sensitive(true);
        let ffmpeg = match &result {
            Ok((_, _, Some(Ok(version)))) => Some(Ok(version.clone())),
            Ok((_, _, Some(Err(e)))) => Some(Err(e.to_string())),
            _ => None,
        };
        let result = result.map(|(ytdlp, deno, _)| (ytdlp, deno));
        let text = match result {
            Ok((Ok(ytdlp), Some(Ok(deno)))) => {
                ferry.tools_changed();
                match ffmpeg {
                    // Translators: the placeholders are version numbers of yt-dlp, Deno and ffmpeg
                    Some(Ok(ffmpeg)) => {
                        fill(&gettext("yt-dlp {}, Deno {} and ffmpeg {} are ready"), &[&ytdlp, &deno, &ffmpeg])
                    }
                    Some(Err(e)) => fill(
                        // Translators: the placeholders are version numbers of yt-dlp and Deno, and a technical error message
                        &gettext("yt-dlp {} and Deno {} are ready, but ffmpeg could not be set up: {}"),
                        &[&ytdlp, &deno, &e],
                    ),
                    // Translators: the placeholders are version numbers of yt-dlp and Deno
                    None => fill(&gettext("yt-dlp {} and Deno {} are ready"), &[&ytdlp, &deno]),
                }
            }
            Ok((Ok(ytdlp), Some(Err(e)))) => {
                ferry.tools_changed();
                // Translators: the placeholders are a version number and a technical error message
                fill(&gettext("yt-dlp {} is ready, but Deno could not be set up: {}"), &[&ytdlp, &e.to_string()])
            }
            // Translators: the placeholder is a technical error message
            Ok((Err(e), _)) => fill(&gettext("yt-dlp could not be set up: {}"), &[&e.to_string()]),
            Ok((Ok(_), None)) | Err(_) => gettext("yt-dlp could not be set up"),
        };
        report(&text);
    });
}
