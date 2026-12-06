//! The command a user can have run after each finished download.
//!
//! The command is the user's own setting and never contains data from elsewhere. It is split into a program and its
//! arguments the way a shell splits words (quotes and backslashes), but no shell runs it: a file name with `$(…)` or
//! `;` in it stays one argument. The placeholders `{file}`, `{folder}` and `{name}` are replaced only when they are a
//! whole argument, so a file name can never become part of a script given to `sh -c`; a script takes the file as an
//! argument instead (`sh -c 'gzip "$1"' sh {file}`). Without a placeholder the file's path is added at the end.
//! A value that would start with `-` gets `./` in front, so a file name from a server can never pass as an option
//! (the command runs in the file's folder, so `./name` is the same file).

use std::path::Path;

/// Why a command line cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    Empty,
    /// A quote opened and never closed.
    Unclosed,
    /// A placeholder inside a longer argument, such as `--out={file}`.
    Embedded(String),
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandError::Empty => write!(f, "the command is empty"),
            CommandError::Unclosed => write!(f, "a quote is not closed"),
            CommandError::Embedded(arg) => write!(f, "a placeholder must be a whole argument: {arg}"),
        }
    }
}

const PLACEHOLDERS: [&str; 3] = ["{file}", "{folder}", "{name}"];

/// Splits a command line into words: white space separates them, '…' keeps everything literal, "…" keeps
/// white space, and a backslash takes the next character as it is (outside single quotes).
pub fn split(line: &str) -> Result<Vec<String>, CommandError> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err(CommandError::Unclosed),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => word.push(c),
                            Some(c) => {
                                word.push('\\');
                                word.push(c);
                            }
                            None => return Err(CommandError::Unclosed),
                        },
                        Some(c) => word.push(c),
                        None => return Err(CommandError::Unclosed),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(c) = chars.next() {
                    word.push(c);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    if words.is_empty() { Err(CommandError::Empty) } else { Ok(words) }
}

/// Checks a command line as the user types it.
pub fn check(line: &str) -> Result<(), CommandError> {
    let words = split(line)?;
    for w in &words {
        if !PLACEHOLDERS.contains(&w.as_str()) && PLACEHOLDERS.iter().any(|p| w.contains(p)) {
            return Err(CommandError::Embedded(w.clone()));
        }
    }
    Ok(())
}

/// The program and arguments to run for the finished `file`.
pub fn argv(line: &str, file: &Path) -> Result<Vec<String>, CommandError> {
    check(line)?;
    let words = split(line)?;
    let text = |p: &Path| not_an_option(p.to_string_lossy().into_owned());
    let folder = file.parent().map(text).unwrap_or_default();
    let name = not_an_option(file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let mut used = false;
    let mut out: Vec<String> = words
        .into_iter()
        .map(|w| match w.as_str() {
            "{file}" => {
                used = true;
                text(file)
            }
            "{folder}" => {
                used = true;
                folder.clone()
            }
            "{name}" => {
                used = true;
                name.clone()
            }
            _ => w,
        })
        .collect();
    if !used {
        out.push(text(file));
    }
    Ok(out)
}

/// `-name` → `./-name`: never read as an option by the program.
fn not_an_option(value: String) -> String {
    if value.starts_with('-') { format!("./{value}") } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        split(line).unwrap()
    }

    #[test]
    fn splits_like_a_shell_without_running_one() {
        assert_eq!(words("clamscan --quiet"), ["clamscan", "--quiet"]);
        assert_eq!(
            words(r#"notify-send "Download done" 'it is $HOME'"#),
            ["notify-send", "Download done", "it is $HOME"]
        );
        assert_eq!(words(r#"a\ b "c\"d" e\\f"#), ["a b", "c\"d", "e\\f"]);
        assert_eq!(words(r#"x "" y"#), ["x", "", "y"]);
        assert_eq!(split("  "), Err(CommandError::Empty));
        assert_eq!(split("say 'hello"), Err(CommandError::Unclosed));
    }

    #[test]
    fn placeholders_become_whole_arguments() {
        let file = Path::new("/home/u/Downloads/My film; $(rm -rf ~).mkv");
        assert_eq!(
            argv("mv {file} /media/films", file).unwrap(),
            ["mv", "/home/u/Downloads/My film; $(rm -rf ~).mkv", "/media/films"]
        );
        assert_eq!(argv("echo {name} {folder}", file).unwrap()[1..], ["My film; $(rm -rf ~).mkv", "/home/u/Downloads"]);
        // No placeholder: the path goes last.
        assert_eq!(argv("clamscan", file).unwrap(), ["clamscan", "/home/u/Downloads/My film; $(rm -rf ~).mkv"]);
    }

    #[test]
    fn a_file_name_never_passes_as_an_option() {
        let file = Path::new("--delete-everything.txt");
        assert_eq!(argv("tool {name}", file).unwrap(), ["tool", "./--delete-everything.txt"]);
        assert_eq!(argv("tool {file}", file).unwrap(), ["tool", "./--delete-everything.txt"]);
        let absolute = Path::new("/d/-rf");
        assert_eq!(argv("rm {name}", absolute).unwrap(), ["rm", "./-rf"]);
        assert_eq!(argv("rm {file}", absolute).unwrap(), ["rm", "/d/-rf"]);
    }

    #[test]
    fn a_file_name_never_lands_inside_a_script() {
        assert_eq!(check(r#"sh -c "gzip {file}""#), Err(CommandError::Embedded("gzip {file}".into())));
        assert!(check("--out={file}").is_err());
        // The safe form: the script gets the file as an argument.
        assert_eq!(
            argv(r#"sh -c 'gzip "$1"' sh {file}"#, Path::new("/d/a b.txt")).unwrap(),
            ["sh", "-c", r#"gzip "$1""#, "sh", "/d/a b.txt"]
        );
    }
}
