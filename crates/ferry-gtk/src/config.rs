pub const APP_ID: &str = "io.github.codesxlab.Ferry";
pub const GETTEXT_PACKAGE: &str = "ferry";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WEBSITE: &str = "https://github.com/codesxlab/ferry";
pub const ISSUES: &str = "https://github.com/codesxlab/ferry/issues";
pub const EXTENSION_HELP: &str = "https://github.com/codesxlab/ferry#browser-extension";

/// Where the compiled translations live; the Flatpak build sets it to `/app/share/locale`.
pub fn locale_dir() -> &'static str {
    option_env!("FERRY_LOCALEDIR").unwrap_or("/usr/share/locale")
}
