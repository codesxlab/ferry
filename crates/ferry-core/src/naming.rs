//! File names: from `Content-Disposition`, from the URL, made safe, and made unique in the target folder.

use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;
use reqwest::Url;

/// Used when neither the server nor the URL gives a usable name.
pub const FALLBACK_NAME: &str = "download";

const MAX_NAME_BYTES: usize = 200;
const MULTI_EXTENSIONS: [&str; 5] = [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tar.lz"];

/// Reads the file name from a `Content-Disposition` header. `filename*` (RFC 5987) wins over `filename`.
pub fn from_content_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for part in split_params(header) {
        let Some((key, value)) = part.split_once('=') else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "filename*" => {
                // charset'language'percent-encoded
                let mut pieces = value.splitn(3, '\'');
                let (Some(charset), Some(_lang), Some(encoded)) = (pieces.next(), pieces.next(), pieces.next()) else {
                    continue;
                };
                let bytes: Vec<u8> = percent_decode_str(encoded.trim_matches('"')).collect();
                extended = if charset.eq_ignore_ascii_case("utf-8") {
                    String::from_utf8(bytes).ok()
                } else {
                    // ISO-8859-1: every byte is one code point.
                    Some(bytes.iter().map(|&b| b as char).collect())
                };
            }
            "filename" => plain = Some(unquote(value)),
            _ => {}
        }
    }
    extended.or(plain).filter(|n| !n.trim().is_empty())
}

/// The last non-empty path segment of the URL, percent-decoded.
pub fn from_url(url: &Url) -> Option<String> {
    let segment = url.path_segments()?.rev().find(|s| !s.is_empty())?;
    let decoded = percent_decode_str(segment).decode_utf8_lossy().into_owned();
    (!decoded.trim().is_empty()).then_some(decoded)
}

/// Makes a name safe as a single file name: no path separators, no control characters, no leading dots or trailing
/// spaces/dots, at most 200 bytes with the extension kept. On Windows also none of the characters it forbids and
/// no device name ([`windows_safe`]).
pub fn sanitize(name: &str) -> String {
    sanitize_for(name, cfg!(windows))
}

fn sanitize_for(name: &str, windows: bool) -> String {
    let cleaned: String =
        name.chars()
            .filter(|c| !is_invisible_format(*c))
            .map(|c| {
                if c == '/' || c == '\\' || c.is_control() || (windows && is_forbidden_on_windows(c)) { '_' } else { c }
            })
            .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    if cleaned.is_empty() {
        return FALLBACK_NAME.to_string();
    }
    let cleaned = if windows { windows_safe(cleaned) } else { cleaned };
    if cleaned.len() <= MAX_NAME_BYTES {
        return cleaned;
    }
    let (stem, ext) = split_extension(&cleaned);
    let budget = MAX_NAME_BYTES.saturating_sub(ext.len());
    let mut cut = budget.min(stem.len());
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{}", &stem[..cut], ext)
}

/// Characters Windows does not allow in a file name. A `:` would even write into a hidden stream of the file named
/// before it (`notes.txt:payload`).
fn is_forbidden_on_windows(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')
}

/// Windows opens a device instead of a file for CON, PRN, AUX, NUL, COM0–9 and LPT0–9 (also ¹²³), whatever the
/// extension (`nul.txt`, `CON.tar.gz`): such a name gets a `_` in front.
fn windows_safe(name: String) -> String {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            let mut chars = n.chars();
            matches!((chars.next(), chars.next()), (Some('0'..='9' | '\u{B9}' | '\u{B2}' | '\u{B3}'), None))
        })
    };
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        format!("_{name}")
    } else {
        name
    }
}

/// Invisible formatting characters (Unicode category Cf), above all the bidi controls that can make
/// `photo\u{202E}gpj.exe` look like `photoexe.jpg`.
fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

/// `dir/name`, or `dir/name (1).ext`, `dir/name (2).ext`, … if the name, its partial file or its resume file exists.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let taken = |p: &Path| p.exists() || with_suffix(p, ".part").exists() || with_suffix(p, ".ferry").exists();
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = split_extension(name);
    (1..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !taken(p)).expect("an unused name exists")
}

/// Appends a suffix to the full file name (`a.iso` -> `a.iso.part`).
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Splits `archive.tar.gz` into `("archive", ".tar.gz")` and `notes.txt` into `("notes", ".txt")`.
pub fn split_extension(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    if let Some(ext) = MULTI_EXTENSIONS.iter().find(|e| lower.ends_with(*e) && lower.len() > e.len()) {
        let at = name.len() - ext.len();
        return (&name[..at], &name[at..]);
    }
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= 10 => (&name[..at], &name[at..]),
        _ => (name, ""),
    }
}

fn unquote(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        v[1..v.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        v.to_string()
    }
}

/// Splits header parameters on `;`, ignoring `;` inside quotes.
fn split_params(header: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut start = 0;
    for (i, c) in header.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => {
                parts.push(&header[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&header[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_names_lose_what_windows_forbids() {
        assert_eq!(sanitize_for("a:b?c*.txt", true), "a_b_c_.txt");
        assert_eq!(sanitize_for(r#"<"x">|y.iso"#, true), "__x___y.iso");
        assert_eq!(sanitize_for("nul.txt", true), "_nul.txt");
        assert_eq!(sanitize_for("CON.tar.gz", true), "_CON.tar.gz");
        assert_eq!(sanitize_for("com1", true), "_com1");
        assert_eq!(sanitize_for("LPT\u{B9}.log", true), "_LPT\u{B9}.log");
        // Only the exact device names: these are ordinary files.
        assert_eq!(sanitize_for("console.txt", true), "console.txt");
        assert_eq!(sanitize_for("com10.txt", true), "com10.txt");
        // Linux allows all of it and keeps the name.
        assert_eq!(sanitize_for("Movie: Part 2?.mkv", false), "Movie: Part 2?.mkv");
        assert_eq!(sanitize_for("nul.txt", false), "nul.txt");
    }

    #[test]
    fn content_disposition_plain_and_quoted() {
        assert_eq!(from_content_disposition("attachment; filename=report.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(
            from_content_disposition(r#"attachment; filename="my report; final.pdf""#).as_deref(),
            Some("my report; final.pdf")
        );
    }

    #[test]
    fn content_disposition_extended_wins() {
        let h = r#"attachment; filename="fallback.txt"; filename*=UTF-8''%C3%B6zet%20d%C3%BCz.txt"#;
        assert_eq!(from_content_disposition(h).as_deref(), Some("özet düz.txt"));
    }

    #[test]
    fn content_disposition_without_name() {
        assert_eq!(from_content_disposition("inline"), None);
        assert_eq!(from_content_disposition("attachment; filename=\"\""), None);
    }

    #[test]
    fn url_names() {
        let u = Url::parse("https://example.com/files/ubuntu%2024.04.iso?x=1").unwrap();
        assert_eq!(from_url(&u).as_deref(), Some("ubuntu 24.04.iso"));
        let u = Url::parse("https://example.com/dir/").unwrap();
        assert_eq!(from_url(&u).as_deref(), Some("dir"));
        let u = Url::parse("https://example.com/").unwrap();
        assert_eq!(from_url(&u), None);
    }

    #[test]
    fn sanitize_removes_paths_and_control_characters() {
        assert_eq!(sanitize("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(sanitize("a\u{0}b\nc.txt"), "a_b_c.txt");
        assert_eq!(sanitize("  .hidden.  "), "hidden");
        assert_eq!(sanitize("..."), FALLBACK_NAME);
    }

    #[test]
    fn sanitize_drops_bidi_and_invisible_characters() {
        assert_eq!(sanitize("photo\u{202E}gpj.exe"), "photogpj.exe");
        assert_eq!(sanitize("a\u{200B}b\u{FEFF}.txt"), "ab.txt");
    }

    #[test]
    fn sanitize_keeps_the_extension_when_shortening() {
        let long = format!("{}.tar.gz", "ä".repeat(300));
        let s = sanitize(&long);
        assert!(s.len() <= MAX_NAME_BYTES);
        assert!(s.ends_with(".tar.gz"));
    }

    #[test]
    fn split_extension_cases() {
        assert_eq!(split_extension("a.tar.gz"), ("a", ".tar.gz"));
        assert_eq!(split_extension("notes.txt"), ("notes", ".txt"));
        assert_eq!(split_extension(".bashrc"), (".bashrc", ""));
        assert_eq!(split_extension("README"), ("README", ""));
    }

    #[test]
    fn unique_path_numbers_taken_names() {
        let dir = std::env::temp_dir().join(format!("ferry-naming-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file.tar.gz"), b"x").unwrap();
        std::fs::write(dir.join("file (1).tar.gz.part"), b"x").unwrap();
        assert_eq!(unique_path(&dir, "file.tar.gz"), dir.join("file (2).tar.gz"));
        assert_eq!(unique_path(&dir, "other.bin"), dir.join("other.bin"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
