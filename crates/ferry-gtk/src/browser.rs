//! Registers Ferry as a native messaging host, so the browser extension can hand over downloads.
//!
//! Each browser looks for `io.github.codesxlab.ferry.json` in its own folder. Inside Flatpak the manifest points at the
//! launcher Flatpak itself exports (`…/flatpak/exports/bin/io.github.codesxlab.Ferry`), which the sandbox cannot write:
//! the app never writes code that the browser would run outside the sandbox. The browser passes its extension origin
//! (Chromium) or the manifest path and extension id (Firefox), which switches Ferry into native-host mode.

use std::io::Write;
use std::path::PathBuf;

use gtk::glib;

use crate::config::APP_ID;

pub const HOST_NAME: &str = "io.github.codesxlab.ferry";
/// Fixed by the public key in `browser/chromium/manifest.json`.
pub const CHROMIUM_EXTENSION_ID: &str = "ejkbckelbbhdpdjmbjboaagbgjflcboi";
pub const FIREFOX_EXTENSION_ID: &str = "ferry@codesxlab.github.io";

const CHROMIUM_BROWSERS: [(&str, &str); 6] = [
    ("Chrome", ".config/google-chrome"),
    ("Chromium", ".config/chromium"),
    ("Brave", ".config/BraveSoftware/Brave-Browser"),
    ("Edge", ".config/microsoft-edge"),
    ("Vivaldi", ".config/vivaldi"),
    ("Opera", ".config/opera"),
];
const FIREFOX_BROWSERS: [(&str, &str); 2] = [("Firefox", ".mozilla"), ("LibreWolf", ".librewolf")];

fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some()
}

/// Writes the manifests for every browser found (inside Flatpak: for all of them, their folders are not visible).
/// Returns the browser names.
pub fn install() -> std::io::Result<Vec<String>> {
    let home = glib::home_dir();
    let host = host_executable()?;
    let mut done = Vec::new();
    for (name, dir) in CHROMIUM_BROWSERS {
        let base = home.join(dir);
        if !in_flatpak() && !base.exists() {
            continue;
        }
        let manifest = serde_json::json!({
            "name": HOST_NAME,
            "description": "Ferry download manager",
            "path": host,
            "type": "stdio",
            "allowed_origins": [format!("chrome-extension://{CHROMIUM_EXTENSION_ID}/")],
        });
        if write_manifest(&base.join("NativeMessagingHosts"), &manifest).is_ok() {
            done.push(name.to_string());
        }
    }
    for (name, dir) in FIREFOX_BROWSERS {
        let base = home.join(dir);
        if !in_flatpak() && !base.exists() {
            continue;
        }
        let manifest = serde_json::json!({
            "name": HOST_NAME,
            "description": "Ferry download manager",
            "path": host,
            "type": "stdio",
            "allowed_extensions": [FIREFOX_EXTENSION_ID],
        });
        if write_manifest(&base.join("native-messaging-hosts"), &manifest).is_ok() {
            done.push(name.to_string());
        }
    }
    Ok(done)
}

/// Browsers that have our manifest.
pub fn installed_browsers() -> Vec<String> {
    let home = glib::home_dir();
    let file = format!("{HOST_NAME}.json");
    let chromium = CHROMIUM_BROWSERS.iter().map(|(n, d)| (*n, home.join(d).join("NativeMessagingHosts").join(&file)));
    let firefox = FIREFOX_BROWSERS.iter().map(|(n, d)| (*n, home.join(d).join("native-messaging-hosts").join(&file)));
    chromium.chain(firefox).filter(|(_, p)| p.exists()).map(|(n, _)| n.to_string()).collect()
}

fn write_manifest(dir: &std::path::Path, manifest: &serde_json::Value) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut f = std::fs::File::create(dir.join(format!("{HOST_NAME}.json")))?;
    f.write_all(serde_json::to_string_pretty(manifest).map_err(std::io::Error::other)?.as_bytes())
}

/// The program the browser starts. Outside Flatpak: this binary. Inside: Flatpak's exported launcher for the app,
/// in the user or the system installation, whichever this app was installed to.
fn host_executable() -> std::io::Result<PathBuf> {
    if !in_flatpak() {
        return std::env::current_exe();
    }
    let info = std::fs::read_to_string("/.flatpak-info").unwrap_or_default();
    let app_path =
        info.lines().find_map(|l| l.strip_prefix("app-path=")).map(PathBuf::from).unwrap_or_default();
    let user_installation = glib::home_dir().join(".local/share/flatpak");
    let exports = if app_path.starts_with(&user_installation) {
        user_installation.join("exports/bin")
    } else {
        PathBuf::from("/var/lib/flatpak/exports/bin")
    };
    Ok(exports.join(APP_ID))
}
