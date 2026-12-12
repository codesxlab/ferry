//! Registers Ferry as a native messaging host, so the browser extension can hand over downloads.
//!
//! Each browser looks for `io.github.codesxlab.ferry.json` in its own folder. The browser passes its extension origin
//! (Chromium) or the manifest path and extension id (Firefox), which switches Ferry into native-host mode.
//!
//! Inside Flatpak the app has no write access to these folders on purpose: a manifest decides which program the
//! browser runs outside the sandbox. Setup is a one-line command the user runs on the host ([`FLATPAK_SETUP_COMMAND`]);
//! it reads the script from the read-only `/app` and points the manifests at the launcher Flatpak exports for Ferry.
//!
//! On Windows the browsers find the manifest through the registry (`HKEY_CURRENT_USER\Software\<browser>\
//! NativeMessagingHosts\io.github.codesxlab.ferry`); the manifests live in Ferry's own folder. The installer runs
//! `ferry.exe --register-browsers` and the uninstaller `--unregister-browsers`.

use std::io::Write;

use gtk::glib;

pub const HOST_NAME: &str = "io.github.codesxlab.ferry";
/// Fixed by the public key in `browser/manifest.chromium.json`.
pub const CHROMIUM_EXTENSION_ID: &str = "ejkbckelbbhdpdjmbjboaagbgjflcboi";
pub const FIREFOX_EXTENSION_ID: &str = "ferry@codesxlab.github.io";

#[cfg(not(windows))]
const CHROMIUM_BROWSERS: [(&str, &str); 6] = [
    ("Chrome", ".config/google-chrome"),
    ("Chromium", ".config/chromium"),
    ("Brave", ".config/BraveSoftware/Brave-Browser"),
    ("Edge", ".config/microsoft-edge"),
    ("Vivaldi", ".config/vivaldi"),
    ("Opera", ".config/opera"),
];
#[cfg(not(windows))]
const FIREFOX_BROWSERS: [(&str, &str); 2] = [("Firefox", ".mozilla"), ("LibreWolf", ".librewolf")];

/// The host-side setup for the Flatpak build; see `data/install-browser-host.sh`.
pub const FLATPAK_SETUP_COMMAND: &str =
    "flatpak run --command=cat io.github.codesxlab.Ferry /app/share/ferry/install-browser-host.sh | sh";

pub fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some()
}

fn chromium_manifest(host: &std::path::Path) -> serde_json::Value {
    serde_json::json!({
        "name": HOST_NAME,
        "description": "Ferry download manager",
        "path": host,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{CHROMIUM_EXTENSION_ID}/")],
    })
}

fn firefox_manifest(host: &std::path::Path) -> serde_json::Value {
    serde_json::json!({
        "name": HOST_NAME,
        "description": "Ferry download manager",
        "path": host,
        "type": "stdio",
        "allowed_extensions": [FIREFOX_EXTENSION_ID],
    })
}

/// Writes the manifests for every browser found (not inside Flatpak, see the module notes). Returns the browser names.
#[cfg(not(windows))]
pub fn install() -> std::io::Result<Vec<String>> {
    let home = glib::home_dir();
    let host = crate::config::launcher()?;
    let mut done = Vec::new();
    for (name, dir) in CHROMIUM_BROWSERS {
        let base = home.join(dir);
        if base.exists() && write_manifest(&base.join("NativeMessagingHosts"), &chromium_manifest(&host)).is_ok() {
            done.push(name.to_string());
        }
    }
    for (name, dir) in FIREFOX_BROWSERS {
        let base = home.join(dir);
        if base.exists() && write_manifest(&base.join("native-messaging-hosts"), &firefox_manifest(&host)).is_ok() {
            done.push(name.to_string());
        }
    }
    Ok(done)
}

/// Removes the manifests `install` wrote.
#[cfg(not(windows))]
pub fn uninstall() -> std::io::Result<()> {
    let home = glib::home_dir();
    let file = format!("{HOST_NAME}.json");
    let chromium = CHROMIUM_BROWSERS.iter().map(|(_, d)| home.join(d).join("NativeMessagingHosts").join(&file));
    let firefox = FIREFOX_BROWSERS.iter().map(|(_, d)| home.join(d).join("native-messaging-hosts").join(&file));
    for path in chromium.chain(firefox) {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Browsers that have our manifest (outside Flatpak; the sandbox cannot see these folders).
#[cfg(not(windows))]
pub fn installed_browsers() -> Vec<String> {
    let home = glib::home_dir();
    let file = format!("{HOST_NAME}.json");
    let chromium = CHROMIUM_BROWSERS.iter().map(|(n, d)| (*n, home.join(d).join("NativeMessagingHosts").join(&file)));
    let firefox = FIREFOX_BROWSERS.iter().map(|(n, d)| (*n, home.join(d).join("native-messaging-hosts").join(&file)));
    chromium.chain(firefox).filter(|(_, p)| p.exists()).map(|(n, _)| n.to_string()).collect()
}

#[cfg(not(windows))]
fn write_manifest(dir: &std::path::Path, manifest: &serde_json::Value) -> std::io::Result<()> {
    write_file(&dir.join(format!("{HOST_NAME}.json")), manifest)
}

fn write_file(path: &std::path::Path, manifest: &serde_json::Value) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(serde_json::to_string_pretty(manifest).map_err(std::io::Error::other)?.as_bytes())
}

/// Where a Windows browser keeps its profile (it is installed when that folder exists), and the registry key under
/// `HKEY_CURRENT_USER` it reads native messaging hosts from. Opera and Vivaldi read Chrome's key.
#[cfg(windows)]
mod windows {
    use std::path::PathBuf;

    use super::*;
    use crate::win32;

    pub enum Kind {
        Chromium,
        Firefox,
    }

    pub struct Browser {
        pub name: &'static str,
        /// Environment variable of the base folder (LOCALAPPDATA or APPDATA), and the profile folder in it.
        pub base: &'static str,
        pub profile: &'static str,
        pub key: &'static str,
        pub kind: Kind,
    }

    const CHROME_KEY: &str = r"Software\Google\Chrome";
    const MOZILLA_KEY: &str = r"Software\Mozilla";

    pub const BROWSERS: [Browser; 8] = [
        Browser {
            name: "Chrome",
            base: "LOCALAPPDATA",
            profile: r"Google\Chrome\User Data",
            key: CHROME_KEY,
            kind: Kind::Chromium,
        },
        Browser {
            name: "Chromium",
            base: "LOCALAPPDATA",
            profile: r"Chromium\User Data",
            key: r"Software\Chromium",
            kind: Kind::Chromium,
        },
        Browser {
            name: "Edge",
            base: "LOCALAPPDATA",
            profile: r"Microsoft\Edge\User Data",
            key: r"Software\Microsoft\Edge",
            kind: Kind::Chromium,
        },
        Browser {
            name: "Brave",
            base: "LOCALAPPDATA",
            profile: r"BraveSoftware\Brave-Browser\User Data",
            key: r"Software\BraveSoftware\Brave-Browser",
            kind: Kind::Chromium,
        },
        Browser {
            name: "Vivaldi",
            base: "LOCALAPPDATA",
            profile: r"Vivaldi\User Data",
            key: CHROME_KEY,
            kind: Kind::Chromium,
        },
        Browser {
            name: "Opera",
            base: "APPDATA",
            profile: r"Opera Software\Opera Stable",
            key: CHROME_KEY,
            kind: Kind::Chromium,
        },
        Browser {
            name: "Firefox",
            base: "APPDATA",
            profile: r"Mozilla\Firefox",
            key: MOZILLA_KEY,
            kind: Kind::Firefox,
        },
        Browser {
            name: "LibreWolf",
            base: "APPDATA",
            profile: "librewolf",
            key: r"Software\LibreWolf",
            kind: Kind::Firefox,
        },
    ];

    impl Browser {
        pub fn present(&self) -> bool {
            std::env::var_os(self.base).is_some_and(|b| PathBuf::from(b).join(self.profile).exists())
        }

        pub fn host_key(&self) -> String {
            format!(r"{}\NativeMessagingHosts\{HOST_NAME}", self.key)
        }
    }

    /// Ferry's own folder for the two manifests.
    pub fn manifest_path(kind: &Kind) -> PathBuf {
        let name = match kind {
            Kind::Chromium => "chromium",
            Kind::Firefox => "firefox",
        };
        glib::user_data_dir().join("Ferry").join("NativeMessagingHosts").join(format!("{HOST_NAME}.{name}.json"))
    }

    pub fn install() -> std::io::Result<Vec<String>> {
        let host = crate::config::launcher()?;
        let chromium = manifest_path(&Kind::Chromium);
        let firefox = manifest_path(&Kind::Firefox);
        write_file(&chromium, &chromium_manifest(&host))?;
        write_file(&firefox, &firefox_manifest(&host))?;
        let mut done = Vec::new();
        // Chrome's and Firefox's keys always: browsers installed later, and others that read them, find Ferry.
        win32::set_registry_default(&BROWSERS[0].host_key(), &chromium.to_string_lossy())?;
        win32::set_registry_default(&BROWSERS[6].host_key(), &firefox.to_string_lossy())?;
        for b in BROWSERS.iter().filter(|b| b.present()) {
            let manifest = match b.kind {
                Kind::Chromium => &chromium,
                Kind::Firefox => &firefox,
            };
            win32::set_registry_default(&b.host_key(), &manifest.to_string_lossy())?;
            done.push(b.name.to_string());
        }
        Ok(done)
    }

    pub fn uninstall() -> std::io::Result<()> {
        for b in &BROWSERS {
            win32::delete_registry_key(&b.host_key())?;
        }
        for kind in [Kind::Chromium, Kind::Firefox] {
            match std::fs::remove_file(manifest_path(&kind)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn installed_browsers() -> Vec<String> {
        BROWSERS
            .iter()
            .filter(|b| b.present())
            .filter(|b| win32::registry_default(&b.host_key()).is_some_and(|p| std::path::Path::new(&p).exists()))
            .map(|b| b.name.to_string())
            .collect()
    }
}

#[cfg(windows)]
pub use windows::{install, installed_browsers, uninstall};
