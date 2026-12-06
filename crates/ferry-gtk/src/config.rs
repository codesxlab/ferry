pub const APP_ID: &str = "io.github.codesxlab.Ferry";
pub const GETTEXT_PACKAGE: &str = "ferry";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WEBSITE: &str = "https://github.com/codesxlab/ferry";
pub const ISSUES: &str = "https://github.com/codesxlab/ferry/issues";
pub const EXTENSION_HELP: &str = "https://github.com/codesxlab/ferry#browser-extension";

/// User agents for servers that only serve browsers (Preferences > Connections).
pub const FIREFOX_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0";
pub const CHROME_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36";

/// Where the compiled translations live; the Flatpak build sets it to `/app/share/locale`. Inside an AppImage they
/// are under its mount point (`$APPDIR`); on Windows next to the program (`<install dir>\share\locale`, the program
/// being in `<install dir>\bin`).
pub fn locale_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(prefix) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.to_path_buf())) {
        return prefix.join("share").join("locale");
    }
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
