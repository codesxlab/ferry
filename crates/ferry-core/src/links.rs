//! Finding download links in pasted text: a list of links, a chat message, a web page's source.

use crate::http::parse_link;

/// Text longer than this is cut: enough for any page of links, small enough to stay instant.
pub const MAX_TEXT: usize = 1 << 20;

/// Every http(s) link in `text`, normalised the way the engine reads them, in order and without repeats.
///
/// A link ends at white space, a quote or an angle bracket; punctuation that usually closes a sentence or a
/// bracket around it (`.,;:!?)]}`) is left out unless the link opened that bracket itself. Only the first
/// [`MAX_TEXT`] bytes are read, in one pass.
pub fn extract(text: &str) -> Vec<String> {
    let mut cut = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let text = &text[..cut];
    let bytes = text.as_bytes();
    let mut found: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut at = 0;
    while at < bytes.len() {
        // The next "http://" or "https://", in any case, found in a single forward scan.
        let Some(offset) = bytes[at..].windows(4).position(|w| w.eq_ignore_ascii_case(b"http")) else { break };
        let start = at + offset;
        let rest = &bytes[start..];
        let prefixed = rest.len() >= 7 && rest[..7].eq_ignore_ascii_case(b"http://")
            || rest.len() >= 8 && rest[..8].eq_ignore_ascii_case(b"https://");
        if !prefixed {
            at = start + 4;
            continue;
        }
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
            .map_or(text.len(), |n| start + n);
        let candidate = trim_end(&text[start..end]);
        if let Some(link) = parse_link(candidate)
            && seen.insert(link.url.clone())
        {
            found.push(link.url);
        }
        at = end.max(start + 4);
    }
    found
}

/// Drops closing punctuation that belongs to the surrounding text, keeping brackets the link opened. The bracket
/// counts are taken once and updated as characters are dropped.
fn trim_end(s: &str) -> &str {
    let count = |c: char| s.chars().filter(|x| *x == c).count();
    let (open_round, open_square, open_curly) = (count('('), count('['), count('{'));
    let (mut close_round, mut close_square, mut close_curly) = (count(')'), count(']'), count('}'));
    let mut end = s.len();
    for (i, c) in s.char_indices().rev() {
        let keep = match c {
            ')' => open_round >= close_round,
            ']' => open_square >= close_square,
            '}' => open_curly >= close_curly,
            '.' | ',' | ';' | ':' | '!' | '?' => false,
            _ => true,
        };
        if keep {
            break;
        }
        match c {
            ')' => close_round -= 1,
            ']' => close_square -= 1,
            '}' => close_curly -= 1,
            _ => {}
        }
        end = i;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links_in_prose_and_lists() {
        let text = "Get it here: https://cdn.example.com/a.iso. Mirror (http://m.example.org/a.iso), and\n\
                    https://cdn.example.com/a.iso again; also HTTPS://Files.example.net/b.zip!";
        assert_eq!(
            extract(text),
            vec!["https://cdn.example.com/a.iso", "http://m.example.org/a.iso", "https://files.example.net/b.zip",]
        );
    }

    #[test]
    fn keeps_brackets_that_belong_to_the_link() {
        assert_eq!(
            extract("see https://en.example.org/wiki/Foo_(bar) now"),
            vec!["https://en.example.org/wiki/Foo_(bar)"]
        );
    }

    #[test]
    fn reads_html_attributes() {
        let html = r#"<a href="https://x.example/one.mp4">1</a><a href='https://x.example/two.mp4'>2</a>"#;
        assert_eq!(extract(html), vec!["https://x.example/one.mp4", "https://x.example/two.mp4"]);
    }

    #[test]
    fn huge_text_stays_fast() {
        let text = "http:/ ".repeat(300_000) + "https://late.example/x.iso";
        let started = std::time::Instant::now();
        let _ = extract(&text);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn ignores_what_is_not_a_link() {
        assert!(extract("ftp://x.example/a http:// https:// plain text").is_empty());
    }
}
