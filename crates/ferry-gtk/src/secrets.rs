//! Passwords in the system keyring: the Secret Service on the desktop, the Secret portal inside Flatpak.
//! Nothing secret is written to the settings or the download list.

use std::collections::HashMap;

use crate::config::APP_ID;

pub const PROXY: &str = "proxy";
pub const SITE: &str = "site";
/// The password of an ftp(s) link, by `user@host:port`.
pub const FTP: &str = "ftp";

fn attributes<'a>(kind: &'a str, key: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([("application", APP_ID), ("kind", kind), ("key", key)])
}

async fn keyring() -> Result<oo7::Keyring, String> {
    let keyring = oo7::Keyring::new().await.map_err(|e| e.to_string())?;
    keyring.unlock().await.map_err(|e| e.to_string())?;
    Ok(keyring)
}

/// Saves (or replaces) a password. `label` is what keyring tools such as Passwords and Keys show.
pub async fn store(kind: &str, key: &str, label: &str, password: &str) -> Result<(), String> {
    keyring().await?.create_item(label, &attributes(kind, key), password, true).await.map_err(|e| e.to_string())
}

pub async fn load(kind: &str, key: &str) -> Option<String> {
    let items = keyring().await.ok()?.search_items(&attributes(kind, key)).await.ok()?;
    let secret = items.first()?.secret().await.ok()?;
    String::from_utf8(secret.as_bytes().to_vec()).ok()
}

pub async fn delete(kind: &str, key: &str) {
    if let Ok(k) = keyring().await {
        let _ = k.delete(&attributes(kind, key)).await;
    }
}
