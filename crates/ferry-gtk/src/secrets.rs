//! Passwords in the system keyring: the Secret Service on the desktop, the Secret portal inside Flatpak, the Credential
//! Manager on Windows.
//! Nothing secret is written to the settings or the download list.

#[cfg(target_os = "linux")]
use std::collections::HashMap;

use crate::config::APP_ID;

pub const PROXY: &str = "proxy";
pub const SITE: &str = "site";
/// The password of an ftp(s) link, by `user@host:port`.
pub const FTP: &str = "ftp";

#[cfg(target_os = "linux")]
fn attributes<'a>(kind: &'a str, key: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([("application", APP_ID), ("kind", kind), ("key", key)])
}

#[cfg(target_os = "linux")]
async fn keyring() -> Result<oo7::Keyring, String> {
    let keyring = oo7::Keyring::new().await.map_err(|e| e.to_string())?;
    keyring.unlock().await.map_err(|e| e.to_string())?;
    Ok(keyring)
}

/// Saves (or replaces) a password. `label` is what keyring tools such as Passwords and Keys show.
#[cfg(target_os = "linux")]
pub async fn store(kind: &str, key: &str, label: &str, password: &str) -> Result<(), String> {
    keyring().await?.create_item(label, &attributes(kind, key), password, true).await.map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
pub async fn load(kind: &str, key: &str) -> Option<String> {
    let items = keyring().await.ok()?.search_items(&attributes(kind, key)).await.ok()?;
    let secret = items.first()?.secret().await.ok()?;
    String::from_utf8(secret.as_bytes().to_vec()).ok()
}

#[cfg(target_os = "linux")]
pub async fn delete(kind: &str, key: &str) {
    if let Ok(k) = keyring().await {
        let _ = k.delete(&attributes(kind, key)).await;
    }
}

/// The Windows Credential Manager: one generic credential per password, named `<app id>/<kind>/<key>`.
#[cfg(windows)]
mod credentials {
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn target(kind: &str, key: &str) -> Vec<u16> {
        wide(&format!("{}/{kind}/{key}", super::APP_ID))
    }

    pub fn store(kind: &str, key: &str, label: &str, password: &str) -> Result<(), String> {
        let mut target = target(kind, key);
        let mut comment = wide(label);
        let mut blob = password.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: comment.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: every pointer in `credential` points into a buffer that lives until the call returns.
        if unsafe { CredWriteW(&credential, 0) } != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
    }

    pub fn load(kind: &str, key: &str) -> Option<String> {
        let target = target(kind, key);
        let mut found: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated; on success `found` points to a credential Windows allocated, read
        // within its stated size and freed once.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 || found.is_null() {
                return None;
            }
            let c = &*found;
            let bytes = if c.CredentialBlob.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
            };
            CredFree(found.cast());
            String::from_utf8(bytes).ok()
        }
    }

    pub fn delete(kind: &str, key: &str) {
        let target = target(kind, key);
        // SAFETY: `target` is NUL-terminated.
        unsafe {
            CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
}

/// Saves (or replaces) a password. `label` is what the Credential Manager shows.
#[cfg(windows)]
pub async fn store(kind: &str, key: &str, label: &str, password: &str) -> Result<(), String> {
    credentials::store(kind, key, label, password)
}

#[cfg(windows)]
pub async fn load(kind: &str, key: &str) -> Option<String> {
    credentials::load(kind, key)
}

#[cfg(windows)]
pub async fn delete(kind: &str, key: &str) {
    credentials::delete(kind, key)
}
