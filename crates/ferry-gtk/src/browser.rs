//! Registers Ferry as a native messaging host, so the browser extension can hand over downloads.
//!
//! Each browser looks for `io.github.codesxlab.ferry.json` in its own folder. The browser passes its extension origin
//! (Chromium) or the manifest path and extension id (Firefox), which switches Ferry into native-host mode.
//!
//! Inside Flatpak the app has no write access to these folders on purpose: a manifest decides which program the
//! browser runs outside the sandbox. Setup is a one-line command the user runs on the host ([`FLATPAK_SETUP_COMMAND`]);
//! it reads the script from the read-only `/app` and points the manifests at the launcher Flatpak exports for Ferry.

use std::io::Write;

use gtk::glib;

pub const HOST_NAME: &str = "io.github.codesxlab.ferry";
/// Fixed by the public key in `browser/manifest.chromium.json`.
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

/// The host-side setup for the Flatpak build; see `data/install-browser-host.sh`.
pub const FLATPAK_SETUP_COMMAND: &str =
    "flatpak run --command=cat io.github.codesxlab.Ferry /app/share/ferry/install-browser-host.sh | sh";

pub fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some()
}

/// Writes the manifests for every browser found (not inside Flatpak, see the module notes). Returns the browser names.
pub fn install() -> std::io::Result<Vec<String>> {
    let home = glib::home_dir();
    let host = crate::config::launcher()?;
    let mut done = Vec::new();
    for (name, dir) in CHROMIUM_BROWSERS {
        let base = home.join(dir);
        if !base.exists() {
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
        if !base.exists() {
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

/// Browsers that have our manifest (outside Flatpak; the sandbox cannot see these folders).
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
