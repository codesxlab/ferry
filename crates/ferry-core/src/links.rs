//! Finding download links in pasted text: a list of links, a chat message, a web page's source.

use crate::http::parse_link;

/// Every http(s) link in `text`, normalised the way the engine reads them, in order and without repeats.
///
/// A link ends at white space, a quote or an angle bracket; punctuation that usually closes a sentence or a
/// bracket around it (`.,;:!?)]}`) is left out unless the link opened that bracket itself.
pub fn extract(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    while let Some(offset) = next_start(&lower[at..]) {
        let start = at + offset;
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
            .map_or(text.len(), |n| start + n);
        let candidate = trim_end(&text[start..end]);
        if let Some(link) = parse_link(candidate)
            && !found.contains(&link.url)
        {
            found.push(link.url);
        }
        at = end.max(start + 1);
    }
    found
}

fn next_start(lower: &str) -> Option<usize> {
    match (lower.find("http://"), lower.find("https://")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Drops closing punctuation that belongs to the surrounding text, keeping brackets the link opened.
fn trim_end(mut s: &str) -> &str {
    loop {
        let Some(last) = s.chars().last() else { return s };
        let keep = match last {
            ')' => s.matches('(').count() >= s.matches(')').count(),
            ']' => s.matches('[').count() >= s.matches(']').count(),
            '}' => s.matches('{').count() >= s.matches('}').count(),
            '.' | ',' | ';' | ':' | '!' | '?' => false,
            _ => true,
        };
        if keep {
            return s;
        }
        s = &s[..s.len() - last.len_utf8()];
    }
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
    fn ignores_what_is_not_a_link() {
        assert!(extract("ftp://x.example/a http:// https:// plain text").is_empty());
    }
}
