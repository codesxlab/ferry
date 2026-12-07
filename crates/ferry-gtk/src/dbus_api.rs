//! The running app's D-Bus interface for other programs of the same user: `ferry list/add/pause/resume/remove` on the
//! command line and the MCP server (`ferry mcp`) use it. `io.github.codesxlab.Ferry.Downloads` on the application's
//! own object path, on the session bus (on Windows GLib's own session bus).
//!
//! It offers what the window offers and no more: removing takes a download off the list (an unfinished one is
//! cancelled) and never deletes a finished file. A download is added without asking only into the download folder
//! (or a folder inside it); for any other folder the add dialog opens, filled in, for the user to confirm, so a
//! program (or an AI assistant talked into it) cannot put a file where it would run, such as an autostart folder.
//! `Add` then answers 0.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use gtk::gio;
use gtk::glib::{self, Variant};
use gtk::prelude::*;

use crate::application::{Ferry, NewDownload};
use crate::config::APP_ID;
use crate::download_object::DownloadState;

pub const INTERFACE: &str = "io.github.codesxlab.Ferry.Downloads";

/// The object path GApplication uses for the app: `/io/github/codesxlab/Ferry`.
pub fn object_path() -> String {
    format!("/{}", APP_ID.replace('.', "/"))
}

/// One download in `List` (`(tssssttts)`): id, name, link, state, file path, size (0 = unknown), bytes done, bytes
/// per second, error text.
pub type Entry = (u64, String, String, String, String, u64, u64, u64, String);

const XML: &str = r#"<node><interface name="io.github.codesxlab.Ferry.Downloads">
  <method name="List"><arg name="downloads" type="a(tssssttts)" direction="out"/></method>
  <method name="Add">
    <arg name="url" type="s" direction="in"/>
    <arg name="options" type="a{sv}" direction="in"/>
    <arg name="id" type="t" direction="out"/>
  </method>
  <method name="Pause"><arg name="id" type="t" direction="in"/></method>
  <method name="Resume"><arg name="id" type="t" direction="in"/></method>
  <method name="Remove"><arg name="id" type="t" direction="in"/></method>
</interface></node>"#;

/// The words `List` uses for states.
pub fn state_word(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "queued",
        DownloadState::Downloading => "downloading",
        DownloadState::Paused => "paused",
        DownloadState::Completed => "finished",
        DownloadState::Failed => "failed",
        DownloadState::Cancelled => "cancelled",
    }
}

/// Serves the interface on the application's connection (none when it has no bus).
pub fn register(ferry: &Ferry) {
    let Some(connection) = ferry.app().dbus_connection() else { return };
    let Some(interface) = gio::DBusNodeInfo::for_xml(XML).ok().and_then(|n| n.lookup_interface(INTERFACE)) else {
        return;
    };
    let weak = ferry.downgrade();
    let _ = connection
        .register_object(&object_path(), &interface)
        .method_call(move |_, _, _, _, method, params, invocation| {
            let Some(ferry) = weak.upgrade() else { return };
            match call(&ferry, method, &params) {
                Ok(reply) => invocation.return_value(reply.as_ref()),
                Err(message) => invocation.return_dbus_error(&format!("{INTERFACE}.Error"), &message),
            }
        })
        .build();
}

/// Whether `dir` is the download folder, a per-type folder or a folder inside one, links followed. The home folder
/// or the top of the file system never count as such a folder (a download folder set to either would let anything
/// through), and the folders where files configure or start programs always need the user's yes.
fn inside_download_folders(ferry: &Ferry, dir: &Path) -> bool {
    let dirs = ferry.dest_dirs();
    let Some(target) = resolve(dir) else { return false };
    let home = resolve(&glib::home_dir());
    let sensitive: Vec<PathBuf> = sensitive_folders().iter().filter_map(|p| resolve(p)).collect();
    if sensitive.iter().any(|s| target.starts_with(s)) {
        return false;
    }
    std::iter::once(&dirs.default)
        .chain(dirs.by_category.values())
        .filter_map(|root| resolve(root))
        .filter(|root| root.parent().is_some() && Some(root) != home.as_ref())
        .any(|root| target.starts_with(root))
}

/// Where a file can change what runs: settings, program data (launchers, autostart), user programs, keys; on Windows
/// the AppData folders (the Startup folder is under the roaming one).
fn sensitive_folders() -> Vec<PathBuf> {
    let home = glib::home_dir();
    let mut list = vec![
        glib::user_config_dir(),
        glib::user_data_dir(),
        home.join(".config"),
        home.join(".local"),
        home.join(".ssh"),
        home.join(".gnupg"),
    ];
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(dir) = std::env::var_os(var) {
            list.push(PathBuf::from(dir));
        }
    }
    list
}

/// `path` with links resolved: its longest existing part made canonical, then the rest, which must be plain names.
fn resolve(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut rest = Vec::new();
    while !existing.exists() {
        rest.push(existing.file_name()?);
        existing = existing.parent()?;
    }
    let mut resolved = existing.canonicalize().ok()?;
    for name in rest.into_iter().rev() {
        if !matches!(Path::new(name).components().next(), Some(Component::Normal(_))) {
            return None;
        }
        resolved.push(name);
    }
    // `..` and `.` in the part that does not exist yet would leave the folder.
    path.components().all(|c| !matches!(c, Component::ParentDir)).then_some(resolved)
}

fn call(ferry: &Ferry, method: &str, params: &Variant) -> Result<Option<Variant>, String> {
    match method {
        "List" => {
            let mut list: Vec<_> = ferry.downloads();
            list.sort_by_key(|d| d.id());
            let entries: Vec<Entry> = list
                .iter()
                .map(|d| {
                    (
                        d.id(),
                        d.name(),
                        d.url(),
                        state_word(d.state()).to_string(),
                        d.path(),
                        d.size(),
                        d.downloaded(),
                        d.speed(),
                        d.error(),
                    )
                })
                .collect();
            Ok(Some((entries,).to_variant()))
        }
        "Add" => {
            let (url, options) = params.get::<(String, HashMap<String, Variant>)>().ok_or("bad arguments")?;
            let text = |k: &str| options.get(k).and_then(|v| v.get::<String>()).filter(|s| !s.trim().is_empty());
            let checksum = match text("checksum") {
                Some(c) => Some(ferry_core::Checksum::parse(&c).ok_or("not a SHA-256 or SHA-512 checksum")?),
                None => None,
            };
            let dir = text("folder").map(PathBuf::from);
            if let Some(dir) = &dir
                && !dir.is_absolute()
            {
                return Err("the folder must be an absolute path".into());
            }
            ferry_core::parse_link(&url).ok_or("not an http, https, ftp or ftps link")?;
            let new = NewDownload {
                url,
                filename: text("filename"),
                paused: options.get("paused").and_then(|v| v.get::<bool>()).unwrap_or(false),
                checksum,
                ..Default::default()
            };
            match dir {
                Some(dir) if !inside_download_folders(ferry, &dir) => {
                    // Elsewhere only with the user's yes: the dialog, filled in, showing where links really lead.
                    ferry.app().activate_action("show-window", None);
                    let shown = resolve(&dir).unwrap_or(dir);
                    // The dialog shows no file name: the caller's would be used unseen, so it is dropped.
                    crate::add_dialog::show_new(ferry, NewDownload { dir: Some(shown), filename: None, ..new });
                    Ok(Some((0u64,).to_variant()))
                }
                dir => {
                    let id = ferry.add(NewDownload { dir, ..new }).ok_or("not an http, https, ftp or ftps link")?;
                    Ok(Some((id,).to_variant()))
                }
            }
        }
        "Pause" | "Resume" | "Remove" => {
            let (id,) = params.get::<(u64,)>().ok_or("bad arguments")?;
            let d = ferry.get(id).ok_or_else(|| format!("no download with id {id}"))?;
            match method {
                "Pause" => ferry.pause_all_of(&[d]),
                "Resume" => ferry.resume_all_of(&[d]),
                _ => {
                    ferry.remove_quietly(id);
                }
            }
            Ok(None)
        }
        _ => Err(format!("unknown method {method}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_links_and_refuses_climbing_out() {
        let base = std::env::temp_dir().join(format!("ferry-resolve-{}", std::process::id()));
        let downloads = base.join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let root = resolve(&downloads).unwrap();
        assert!(resolve(&downloads.join("new/deeper")).unwrap().starts_with(&root));
        assert!(resolve(&downloads.join("../outside")).is_none());
        #[cfg(unix)]
        {
            let outside = base.join("autostart");
            std::fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, downloads.join("sneaky")).unwrap();
            assert!(!resolve(&downloads.join("sneaky")).unwrap().starts_with(&root));
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
