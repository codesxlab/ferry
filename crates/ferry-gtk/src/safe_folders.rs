//! Which folders a file may be put in without the user choosing it: inside the download folders, and never where
//! files configure or start programs. Used for downloads added over D-Bus (command line, MCP) and for folders in an
//! imported settings file.

use std::path::{Component, Path, PathBuf};

use gtk::glib;

/// Whether `dir` is the download folder, a per-type folder or a folder inside one, links followed. The home folder
/// or the top of the file system never count as such a folder (a download folder set to either would let anything
/// through), and the folders where files configure or start programs always need the user's yes.
pub fn inside_download_folders(dirs: &ferry_core::DestDirs, dir: &Path) -> bool {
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
pub fn sensitive_folders() -> Vec<PathBuf> {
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
pub fn resolve(path: &Path) -> Option<PathBuf> {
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

/// Whether `dir` may be a download folder from a file that came from elsewhere: not the home folder, not the top of
/// the file system and nothing under a sensitive folder (links followed).
pub fn fit_for_downloads(dir: &Path) -> bool {
    let Some(target) = resolve(dir) else { return false };
    let home = resolve(&glib::home_dir());
    target.parent().is_some()
        && Some(&target) != home.as_ref()
        && !sensitive_folders().iter().filter_map(|p| resolve(p)).any(|s| target.starts_with(s))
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
