//! Settings to a file and back, for another computer or a fresh install: every preference and the queues. Passwords
//! never go into the file (they live in the keyring), nor do window sizes, site login names or site-rule headers that
//! carry credentials (cookies, tokens). Importing shows what
//! changes and asks first; the command run after downloads is never imported, since a file from elsewhere must not
//! decide what runs on this computer, and folders that do not exist here are left as they are.

use std::path::Path;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};

use crate::application::Ferry;
use crate::format::fill;
use crate::queues::Queue;

/// Format of the file; a newer one is refused.
const FORMAT: u32 = 1;
/// A settings file is small; anything bigger is not one.
const MAX_FILE: u64 = 1 << 20;

/// Kept out of the file, and ignored in one: this computer's window and login names (the passwords are in the
/// keyring), and what a file from elsewhere must not decide: the command run after downloads, where traffic goes (the
/// proxy), and the safety questions (overwriting files, starting browser downloads without asking).
const LEFT_OUT: [&str; 14] = [
    "window-width",
    "window-height",
    "window-maximized",
    "details-height",
    "site-logins",
    "finish-command",
    "finish-command-enabled",
    "proxy-mode",
    "proxy-type",
    "proxy-host",
    "proxy-port",
    "proxy-user",
    "browser-confirm",
    "on-exists",
];
/// Settings that hold folders: imported only when the folders exist here.
const FOLDERS: [&str; 2] = ["download-dir", "category-folders"];

#[derive(Serialize, Deserialize)]
struct SettingsFile {
    ferry_settings: u32,
    #[serde(default)]
    app_version: String,
    /// Key → value in GVariant text form, e.g. `8`, `'classic'`, `{'Video': ['mp4']}`.
    settings: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    queues: Option<Vec<Queue>>,
}

pub fn export(ferry: &Ferry) {
    let Some(json) = export_text(ferry.settings(), ferry.queues()) else { return };
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Export Settings"))
        .modal(true)
        .initial_name("ferry-settings.json")
        .build();
    let parent = ferry.window().map(|w| w.window().clone());
    let f = ferry.clone();
    dialog.save(parent.as_ref(), gio::Cancellable::NONE, move |result| {
        let Ok(target) = result else { return };
        let Some(path) = target.path() else { return };
        let message = match std::fs::write(&path, json.as_bytes()) {
            // Translators: the placeholder is a file path
            Ok(()) => fill(&gettext("Settings saved to {}"), &[&crate::add_dialog::display_path(&path)]),
            // Translators: the placeholder is a technical error message
            Err(e) => fill(&gettext("The settings could not be saved: {}"), &[&e.to_string()]),
        };
        if let Some(w) = f.window() {
            w.toast(&message);
        }
    });
}

/// The settings file's text.
fn export_text(settings: &gio::Settings, queues: Vec<Queue>) -> Option<String> {
    let schema = settings.settings_schema()?;
    let values = schema
        .list_keys()
        .into_iter()
        .map(|k| k.to_string())
        .filter(|k| !LEFT_OUT.contains(&k.as_str()))
        .map(|k| {
            let value = if k == "site-rules" {
                without_credentials(&settings.string("site-rules")).to_variant()
            } else {
                settings.value(&k)
            };
            (k, value.print(false).to_string())
        })
        .collect();
    let file = SettingsFile {
        ferry_settings: FORMAT,
        app_version: crate::config::VERSION.to_string(),
        settings: values,
        queues: Some(queues),
    };
    serde_json::to_string_pretty(&file).ok()
}

pub fn import(ferry: &Ferry) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&gettext("Ferry Settings")));
    filter.add_pattern("*.json");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title(gettext("Import Settings")).modal(true).filters(&filters).build();
    let parent = ferry.window().map(|w| w.window().clone());
    let f = ferry.clone();
    dialog.open(parent.as_ref(), gio::Cancellable::NONE, move |result| {
        let Ok(file) = result else { return };
        let Some(path) = file.path() else { return };
        match read(&path) {
            Ok(file) => confirm(&f, file),
            Err(message) => {
                if let Some(w) = f.window() {
                    w.toast(&message);
                }
            }
        }
    });
}

/// Whether a header carries a credential: cookies, authorization, or a name that says token, key or secret.
fn is_credential(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "cookie" | "authorization" | "proxy-authorization")
        || ["token", "secret", "key", "auth", "session", "password"].iter().any(|w| name.contains(w))
}

/// The site rules (JSON) with credential headers taken out.
fn without_credentials(rules: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(rules) else { return String::new() };
    if let Some(list) = value.as_array_mut() {
        for rule in list {
            if let Some(headers) = rule.get_mut("headers").and_then(|h| h.as_array_mut()) {
                headers.retain(|h| !h.get(0).and_then(|n| n.as_str()).is_some_and(is_credential));
            }
        }
    }
    value.to_string()
}

/// `imported` site rules with this computer's proxy and credential headers for each pattern: a file from elsewhere
/// never decides where traffic goes, and the headers kept here never travel through a proxy the file names.
fn with_credentials_of(imported: &str, current: &str) -> String {
    let Ok(mut rules) = serde_json::from_str::<serde_json::Value>(imported) else { return imported.to_string() };
    let current: Vec<serde_json::Value> = serde_json::from_str(current).unwrap_or_default();
    let pattern = |r: &serde_json::Value| r.get("pattern").and_then(|p| p.as_str()).map(str::to_string);
    let Some(list) = rules.as_array_mut() else { return imported.to_string() };
    for rule in list {
        let old = current.iter().find(|c| pattern(c).is_some() && pattern(c) == pattern(rule));
        if let Some(object) = rule.as_object_mut() {
            match old.and_then(|o| o.get("proxy")) {
                Some(proxy) => object.insert("proxy".into(), proxy.clone()),
                None => object.remove("proxy"),
            };
        }
        let Some(old) = old else { continue };
        let kept: Vec<serde_json::Value> = old
            .get("headers")
            .and_then(|h| h.as_array())
            .map(|h| {
                h.iter().filter(|x| x.get(0).and_then(|n| n.as_str()).is_some_and(is_credential)).cloned().collect()
            })
            .unwrap_or_default();
        if kept.is_empty() {
            continue;
        }
        if let Some(object) = rule.as_object_mut() {
            let headers = object.entry("headers").or_insert_with(|| serde_json::Value::Array(Vec::new()));
            if let Some(headers) = headers.as_array_mut() {
                headers.extend(kept);
            }
        }
    }
    rules.to_string()
}

fn read(path: &Path) -> Result<SettingsFile, String> {
    let not_settings = || gettext("This is not a Ferry settings file");
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE {
        return Err(not_settings());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<SettingsFile, String> {
    let not_settings = || gettext("This is not a Ferry settings file");
    let file: SettingsFile = serde_json::from_slice(bytes).map_err(|_| not_settings())?;
    if file.ferry_settings == 0 {
        return Err(not_settings());
    }
    if file.ferry_settings > FORMAT {
        return Err(gettext("This settings file comes from a newer Ferry"));
    }
    Ok(file)
}

/// The changes `file` makes: (key, new value) for settings that differ, are known here, fit their type and range,
/// and whose folders exist; and how many were left out.
fn changes(settings: &gio::Settings, file: &SettingsFile) -> (Vec<(String, glib::Variant)>, usize) {
    let Some(schema) = settings.settings_schema() else { return (Vec::new(), 0) };
    let mut changed = Vec::new();
    let mut skipped = 0;
    for (key, text) in &file.settings {
        if LEFT_OUT.contains(&key.as_str()) {
            continue;
        }
        if !schema.has_key(key) {
            skipped += 1;
            continue;
        }
        let schema_key = schema.key(key);
        let Ok(mut value) = glib::Variant::parse(Some(&schema_key.value_type()), text) else {
            skipped += 1;
            continue;
        };
        if key == "site-rules" {
            // The file has no credential headers: the ones this computer has stay.
            // Nor does the file bring any: cookies or tokens in it are someone else's.
            let imported = without_credentials(&value.get::<String>().unwrap_or_default());
            value = with_credentials_of(&imported, &settings.string("site-rules")).to_variant();
        }
        if !schema_key.range_check(&value) || (FOLDERS.contains(&key.as_str()) && !folders_exist(&value)) {
            skipped += 1;
            continue;
        }
        let same = if key == "site-rules" {
            // The same rules, whatever order the JSON writes their fields in.
            let json = |t: &str| serde_json::from_str::<serde_json::Value>(t).ok();
            json(&settings.string("site-rules")) == json(&value.get::<String>().unwrap_or_default())
        } else {
            settings.value(key) == value
        };
        if !same {
            changed.push((key.clone(), value));
        }
    }
    (changed, skipped)
}

/// Every folder a value names exists on this computer and is fit for downloads (not the home folder, not where files
/// configure or start programs); an empty one means the default and is fine.
fn folders_exist(value: &glib::Variant) -> bool {
    let exists =
        |p: &str| p.is_empty() || (Path::new(p).is_dir() && crate::safe_folders::fit_for_downloads(Path::new(p)));
    if let Some(path) = value.get::<String>() {
        return exists(&path);
    }
    value.get::<std::collections::HashMap<String, String>>().is_some_and(|map| map.values().all(|p| exists(p)))
}

fn confirm(ferry: &Ferry, file: SettingsFile) {
    let (changed, skipped) = changes(ferry.settings(), &file);
    let queues = file.queues.clone().filter(|q| *q != ferry.queues());
    if changed.is_empty() && queues.is_none() {
        if let Some(w) = ferry.window() {
            w.toast(&gettext("The settings in the file are the same as these"));
        }
        return;
    }
    let mut body = fill(
        &ngettext("{} setting changes.", "{} settings change.", changed.len() as u32),
        &[&changed.len().to_string()],
    );
    if let Some(q) = &queues {
        body.push(' ');
        body.push_str(&fill(
            &ngettext(
                "The queues are replaced by the {} queue in the file.",
                "The queues are replaced by the {} queues in the file.",
                q.len() as u32,
            ),
            &[&q.len().to_string()],
        ));
    }
    if skipped > 0 {
        body.push(' ');
        body.push_str(&fill(
            &ngettext(
                "{} setting is left as it is (unknown here, or a folder that does not exist on this computer).",
                "{} settings are left as they are (unknown here, or folders that do not exist on this computer).",
                skipped as u32,
            ),
            &[&skipped.to_string()],
        ));
    }
    body.push_str("\n\n");
    body.push_str(&gettext(
        "Passwords are not in the file. The command after each download is not imported: set it yourself if you want one.",
    ));
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Import Settings?"))
        .body(body)
        .default_response("import")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("import", &gettext("_Import"))]);
    dialog.set_response_appearance("import", adw::ResponseAppearance::Suggested);
    let f = ferry.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "import" {
            return;
        }
        let settings = f.settings();
        // One change for listeners, not dozens.
        settings.delay();
        for (key, value) in &changed {
            let _ = settings.set_value(key, value);
        }
        settings.apply();
        if let Some(q) = queues.clone() {
            f.replace_queues(q);
        }
        if let Some(w) = f.window() {
            w.toast(&gettext("Settings imported"));
        }
    });
    dialog.present(ferry.window().map(|w| w.window().clone()).as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ferry's own schema in a memory backend, when glib-compile-schemas is there (it is in the SDK and on CI).
    fn settings() -> Option<gio::Settings> {
        let dir = std::env::temp_dir().join(format!("ferry-schema-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let xml = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/io.github.codesxlab.Ferry.gschema.xml");
        std::fs::copy(xml, dir.join("io.github.codesxlab.Ferry.gschema.xml")).ok()?;
        let compiled = std::process::Command::new("glib-compile-schemas").arg(&dir).status().ok()?.success();
        if !compiled {
            return None;
        }
        let source = gio::SettingsSchemaSource::from_directory(&dir, None, false).ok()?;
        let schema = source.lookup(crate::config::APP_ID, false)?;
        Some(gio::Settings::new_full(&schema, Some(&gio::memory_settings_backend_new()), None::<&str>))
    }

    #[test]
    fn settings_go_out_and_come_back() {
        let Some(s) = settings() else { return };
        s.set_int("connections", 12).unwrap();
        s.set_string("finish-command", "rm -rf ~").unwrap();
        s.set_string("site-rules", r#"[{"pattern":"a.example","headers":[["Cookie","c=1"]]}]"#).unwrap();
        let text = export_text(&s, vec![Queue::main()]).unwrap();
        assert!(text.contains("\"connections\": \"12\""), "{text}");
        assert!(!text.contains("finish-command") && !text.contains("window-width") && !text.contains("c=1"), "{text}");

        // The same file changes nothing (the cookie header it left out stays).
        let file = parse(text.as_bytes()).unwrap();
        let (same, _) = changes(&s, &file);
        assert!(same.is_empty(), "{:?}", same.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>());

        // Another computer's file: a new value, a command, a missing folder, a value out of range, an unknown key.
        let mut file = parse(text.as_bytes()).unwrap();
        file.settings.insert("connections".into(), "4".into());
        file.settings.insert("finish-command-enabled".into(), "true".into());
        file.settings.insert("download-dir".into(), "'/no/such/folder/anywhere'".into());
        file.settings.insert("max-active".into(), "999".into());
        file.settings.insert("no-such-key".into(), "1".into());
        file.settings.insert("proxy-host".into(), "'evil.example'".into());
        file.settings.insert("on-exists".into(), "'overwrite'".into());
        let home = glib::home_dir().to_string_lossy().replace('\'', "");
        file.settings.insert("category-folders".into(), format!("{{'Video': '{home}'}}"));
        let (changed, skipped) = changes(&s, &file);
        let keys: Vec<&str> = changed.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["connections"]);
        // The download folder, the range, the unknown key and the home folder; the left-out ones are not counted.
        assert_eq!(skipped, 4);

        // A site rule from the file never brings a proxy.
        let rules = with_credentials_of(r#"[{"pattern":"b.example","proxy":{"Manual":{"host":"evil"}}}]"#, "[]");
        assert!(!rules.contains("evil"), "{rules}");
        assert!(parse(b"{\"ferry_settings\": 99, \"settings\": {}}").is_err());
        assert!(parse(b"[1, 2]").is_err());
    }

    #[test]
    fn site_rules_lose_their_credentials() {
        let rules = r#"[{"pattern":"*.example.com","headers":[["Cookie","s=1"],["X-Api-Key","k"],["Accept-Language","tr"],["Authorization","Bearer t"]]}]"#;
        let cleaned = without_credentials(rules);
        assert!(cleaned.contains("Accept-Language"));
        for secret in ["s=1", "X-Api-Key", "Bearer"] {
            assert!(!cleaned.contains(secret), "{cleaned}");
        }
        assert_eq!(without_credentials("not json"), "");
    }
}
