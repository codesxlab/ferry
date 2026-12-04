pub const APP_ID: &str = "io.github.codesxlab.Ferry";
pub const GETTEXT_PACKAGE: &str = "ferry";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WEBSITE: &str = "https://github.com/codesxlab/ferry";
pub const ISSUES: &str = "https://github.com/codesxlab/ferry/issues";
pub const EXTENSION_HELP: &str = "https://github.com/codesxlab/ferry#browser-extension";

/// Where the compiled translations live; the Flatpak build sets it to `/app/share/locale`. Inside an AppImage they
/// are under its mount point (`$APPDIR`).
pub fn locale_dir() -> std::path::PathBuf {
    match std::env::var_os("APPDIR") {
        Some(appdir) => std::path::Path::new(&appdir).join("usr/share/locale"),
        None => option_env!("FERRY_LOCALEDIR").unwrap_or("/usr/share/locale").into(),
    }
}

/// The program a browser or a new process should start: the AppImage file itself when running from one (its mount
/// point disappears when Ferry quits), else this executable.
pub fn launcher() -> std::io::Result<std::path::PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(appimage) => Ok(appimage.into()),
        None => std::env::current_exe(),
    }
}
