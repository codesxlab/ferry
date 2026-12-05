//! The language Ferry speaks: the system's, or one chosen in the preferences. It is set before gettext starts, so a
//! new choice takes effect at the next start (the preferences offer a restart).

use gtk::gio;
use gtk::prelude::*;

use crate::config::APP_ID;

/// Every language Ferry is translated into, by its own name. English is the source language.
pub const LANGUAGES: [(&str, &str); 22] = [
    ("en", "English"),
    ("ar", "العربية"),
    ("cs", "Čeština"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fa", "فارسی"),
    ("fr", "Français"),
    ("hi", "हिन्दी"),
    ("hu", "Magyar"),
    ("id", "Bahasa Indonesia"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("pt_BR", "Português (Brasil)"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("tr", "Türkçe"),
    ("uk", "Українська"),
    ("vi", "Tiếng Việt"),
    ("zh_CN", "简体中文"),
];

/// Uses the saved language, if one was chosen, for this run. Call before gettext is set up and before any thread
/// starts.
pub fn apply_saved() {
    let Some(source) = gio::SettingsSchemaSource::default() else { return };
    if source.lookup(APP_ID, true).is_none() {
        return;
    }
    let code = gio::Settings::new(APP_ID).string("language");
    if !LANGUAGES.iter().any(|(c, _)| *c == code.as_str()) {
        return;
    }
    // SAFETY: called at start-up, before any other thread exists.
    unsafe {
        std::env::set_var("LANGUAGE", code.as_str());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_translation_is_listed() {
        let linguas = include_str!("../../../po/LINGUAS");
        for code in linguas.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            assert!(LANGUAGES.iter().any(|(c, _)| *c == code), "{code} is missing from LANGUAGES");
        }
        assert_eq!(LANGUAGES.len(), linguas.lines().filter(|l| !l.trim().is_empty()).count() + 1);
    }
}
