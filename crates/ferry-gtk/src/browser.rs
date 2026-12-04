//! Registers Ferry as a native messaging host, so the browser extension can hand over downloads.
//!
//! Each browser looks for `io.github.codesxlab.ferry.json` in its own folder. Inside Flatpak the manifest points at a
//! small script in Ferry's data folder (the same path on the host) that runs `flatpak run … --native-host`.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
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

/// The program the browser starts. Outside Flatpak: this binary. Inside: a launcher script on a host-visible path.
fn host_executable() -> std::io::Result<PathBuf> {
    if !in_flatpak() {
        return std::env::current_exe();
    }
    let dir = glib::user_data_dir().join("ferry");
    std::fs::create_dir_all(&dir)?;
    let script = dir.join("native-host.sh");
    let body = format!("#!/bin/sh\nexec flatpak run --command=ferry {APP_ID} --native-host \"$@\"\n");
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    Ok(script)
}
