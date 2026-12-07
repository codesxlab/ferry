//! The running app's D-Bus interface for other programs of the same user: `ferry list/add/pause/resume/remove` on the
//! command line and the MCP server (`ferry mcp`) use it. `io.github.codesxlab.Ferry.Downloads` on the application's
//! own object path, on the session bus (on Windows GLib's own session bus).
//!
//! It offers what the window offers and no more: removing takes a download off the list (an unfinished one is
//! cancelled) and never deletes a finished file.

use std::collections::HashMap;

use gtk::gio;
use gtk::glib::Variant;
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
            let new = NewDownload {
                url,
                filename: text("filename"),
                dir: text("folder").map(std::path::PathBuf::from),
                paused: options.get("paused").and_then(|v| v.get::<bool>()).unwrap_or(false),
                checksum,
                ..Default::default()
            };
            let id = ferry.add(new).ok_or("not an http, https, ftp or ftps link")?;
            Ok(Some((id,).to_variant()))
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
