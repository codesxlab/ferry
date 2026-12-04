//! Sorting finished files into folders by type.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Archive,
    Audio,
    Video,
    Document,
    Image,
    Program,
    Other,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Archive,
        Category::Audio,
        Category::Video,
        Category::Document,
        Category::Image,
        Category::Program,
        Category::Other,
    ];
}

/// The category of a file name, from its extension.
pub fn category_for(name: &str) -> Category {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().filter(|e| *e != lower).unwrap_or("");
    match ext {
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "lz" | "lzma" | "cab" => Category::Archive,
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma" | "aiff" => Category::Audio,
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg" | "ts" => Category::Video,
        "pdf" | "epub" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp" | "txt" | "md"
        | "rtf" | "csv" => Category::Document,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "avif" | "heic" | "bmp" | "tif" | "tiff" => Category::Image,
        "iso" | "img" | "deb" | "rpm" | "appimage" | "flatpak" | "flatpakref" | "snap" | "run" | "sh" | "exe"
        | "msi" | "dmg" | "apk" => Category::Program,
        _ => Category::Other,
    }
}

/// Where downloads go: one default folder and optional folders per category.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DestDirs {
    pub default: PathBuf,
    #[serde(default)]
    pub by_category: HashMap<Category, PathBuf>,
}

impl DestDirs {
    pub fn new(default: PathBuf) -> Self {
        Self { default, by_category: HashMap::new() }
    }

    pub fn dir_for(&self, name: &str) -> PathBuf {
        self.by_category.get(&category_for(name)).cloned().unwrap_or_else(|| self.default.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_by_extension() {
        assert_eq!(category_for("ubuntu-24.04.iso"), Category::Program);
        assert_eq!(category_for("song.FLAC"), Category::Audio);
        assert_eq!(category_for("backup.tar.gz"), Category::Archive);
        assert_eq!(category_for("README"), Category::Other);
        assert_eq!(category_for("paper.pdf"), Category::Document);
    }

    #[test]
    fn dest_dirs_fall_back_to_default() {
        let mut dirs = DestDirs::new("/home/u/Downloads".into());
        dirs.by_category.insert(Category::Video, "/home/u/Videos".into());
        assert_eq!(dirs.dir_for("a.mkv"), PathBuf::from("/home/u/Videos"));
        assert_eq!(dirs.dir_for("a.zip"), PathBuf::from("/home/u/Downloads"));
    }
}
