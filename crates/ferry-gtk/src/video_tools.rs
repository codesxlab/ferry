//! The state of the helper programs for videos, as both preference windows show it, and setting up yt-dlp.

use gettextrs::gettext;
use gtk::glib;
use gtk::prelude::*;

use crate::application::{Ferry, data_dir};
use crate::format::fill;

/// What the preferences say about yt-dlp and ffmpeg.
pub struct Status {
    pub ytdlp: String,
    pub ffmpeg: String,
    /// The button reads "Update" rather than "Set Up".
    pub ytdlp_ready: bool,
}

/// Looks at both programs (running `--version`), off the UI thread.
pub async fn status() -> Status {
    gtk::gio::spawn_blocking(|| {
        let data = data_dir();
        let (ytdlp, ytdlp_ready) = match ferry_core::tools::find_ytdlp(&data) {
            Some(path) => {
                let version = ferry_core::tools::version(&path).unwrap_or_else(|| "?".into());
                let text = if ferry_core::tools::is_own(&path, &data) {
                    // Translators: the placeholder is a version number
                    fill(&gettext("Version {}, Ferry’s own copy"), &[&version])
                } else {
                    // Translators: the placeholders are a version number and a file path
                    fill(&gettext("Version {}, from the system ({})"), &[&version, &path.display().to_string()])
                };
                (text, true)
            }
            None => (gettext("Not set up: needed for videos"), false),
        };
        let ffmpeg = match ferry_core::tools::find_ffmpeg(&data) {
            // Translators: the placeholder is a file path
            Some(path) => fill(&gettext("Found ({}): the best video and sound are joined"), &[&path.display().to_string()]),
            None => gettext(
                "Not found: videos come as the best single file the site offers, often up to 720p. Install ffmpeg from your system’s software to get the best quality.",
            ),
        };
        Status { ytdlp, ffmpeg, ytdlp_ready }
    })
    .await
    .unwrap_or(Status { ytdlp: String::new(), ffmpeg: String::new(), ytdlp_ready: false })
}

/// Downloads the latest yt-dlp (checked against its published checksum) and tells the engine. `report` gets a
/// sentence for the user; `button` is insensitive meanwhile.
pub fn install(ferry: &Ferry, button: &gtk::Button, report: impl Fn(&str) + 'static) {
    button.set_sensitive(false);
    let (ferry, button) = (ferry.clone(), button.clone());
    glib::spawn_future_local(async move {
        let result = gtk::gio::spawn_blocking(|| ferry_core::tools::install_ytdlp(&data_dir())).await;
        button.set_sensitive(true);
        let text = match result {
            Ok(Ok(version)) => {
                ferry.tools_changed();
                // Translators: the placeholder is a version number
                fill(&gettext("yt-dlp {} is ready"), &[&version])
            }
            // Translators: the placeholder is a technical error message
            Ok(Err(e)) => fill(&gettext("yt-dlp could not be set up: {}"), &[&e.to_string()]),
            Err(_) => gettext("yt-dlp could not be set up"),
        };
        report(&text);
    });
}
