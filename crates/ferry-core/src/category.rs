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

/// The lower-case extension of a file name, without the dot ("" when there is none).
fn extension(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    lower.rsplit('.').next().filter(|e| *e != lower).unwrap_or("").to_string()
}

/// The category of a file name, from its extension (the built-in table).
pub fn category_for(name: &str) -> Category {
    builtin(&extension(name))
}

/// The built-in extensions of each category (`Other` has none: it takes the rest).
const TABLE: [(Category, &[&str]); 6] = [
    (Category::Archive, &["zip", "7z", "rar", "tar", "gz", "tgz", "xz", "bz2", "zst", "lz", "lzma", "cab"]),
    (Category::Audio, &["mp3", "flac", "ogg", "opus", "wav", "m4a", "aac", "wma", "aiff"]),
    (Category::Video, &["mp4", "mkv", "webm", "avi", "mov", "m4v", "wmv", "flv", "mpg", "mpeg", "ts"]),
    (
        Category::Document,
        &["pdf", "epub", "doc", "docx", "odt", "xls", "xlsx", "ods", "ppt", "pptx", "odp", "txt", "md", "rtf", "csv"],
    ),
    (Category::Image, &["jpg", "jpeg", "png", "gif", "webp", "svg", "avif", "heic", "bmp", "tif", "tiff"]),
    (
        Category::Program,
        &[
            "iso",
            "img",
            "deb",
            "rpm",
            "appimage",
            "flatpak",
            "flatpakref",
            "snap",
            "run",
            "sh",
            "exe",
            "msi",
            "dmg",
            "apk",
        ],
    ),
];

/// The built-in extensions of a category, for showing them as an example.
pub fn builtin_extensions(category: Category) -> &'static [&'static str] {
    TABLE.iter().find(|(c, _)| *c == category).map(|(_, e)| *e).unwrap_or(&[])
}

fn builtin(ext: &str) -> Category {
    TABLE.iter().find(|(_, list)| list.contains(&ext)).map(|(c, _)| *c).unwrap_or(Category::Other)
}

/// Extensions the user assigned to categories; they win over the built-in table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rules {
    pub extensions: HashMap<Category, Vec<String>>,
}

impl Rules {
    pub fn category_for(&self, name: &str) -> Category {
        let ext = extension(name);
        if !ext.is_empty() {
            for category in Category::ALL {
                let listed = self.extensions.get(&category).is_some_and(|list| {
                    list.iter().any(|e| e.trim().trim_start_matches('.').eq_ignore_ascii_case(&ext))
                });
                if listed {
                    return category;
                }
            }
        }
        builtin(&ext)
    }

    /// Parses a comma or space separated list such as ".iso, img deb" into clean extensions.
    pub fn parse_list(text: &str) -> Vec<String> {
        text.split([',', ' ', ';'])
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .collect()
    }
}

/// Where downloads go: one default folder and optional folders per category.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DestDirs {
    pub default: PathBuf,
    #[serde(default)]
    pub by_category: HashMap<Category, PathBuf>,
    #[serde(default)]
    pub rules: Rules,
}

impl DestDirs {
    pub fn new(default: PathBuf) -> Self {
        Self { default, by_category: HashMap::new(), rules: Rules::default() }
    }

    pub fn dir_for(&self, name: &str) -> PathBuf {
        self.by_category.get(&self.rules.category_for(name)).cloned().unwrap_or_else(|| self.default.clone())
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
    fn user_rules_win_over_the_builtin_table() {
        let mut rules = Rules::default();
        rules.extensions.insert(Category::Archive, Rules::parse_list(".ISO, img"));
        assert_eq!(rules.category_for("disk.iso"), Category::Archive);
        assert_eq!(rules.category_for("disk.IMG"), Category::Archive);
        assert_eq!(rules.category_for("song.mp3"), Category::Audio);
        assert_eq!(Rules::parse_list(" .tar.gz, bad/ext ; mkv"), vec!["mkv".to_string()]);
    }

    #[test]
    fn dest_dirs_fall_back_to_default() {
        let mut dirs = DestDirs::new("/home/u/Downloads".into());
        dirs.by_category.insert(Category::Video, "/home/u/Videos".into());
        assert_eq!(dirs.dir_for("a.mkv"), PathBuf::from("/home/u/Videos"));
        assert_eq!(dirs.dir_for("a.zip"), PathBuf::from("/home/u/Downloads"));
    }
}
