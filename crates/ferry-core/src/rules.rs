//! Site rules: settings that apply to the downloads from one site (its own browser identity, extra request headers,
//! connection count or proxy).
//!
//! A rule's pattern is a host name. `example.com` covers that host and every host under it (`cdn.example.com`);
//! `*.example.com` covers only the hosts under it. When several rules cover a host, the most specific one applies:
//! the longest name; for the same name, the host's own name, then the wildcard, then the plain name.

use crate::engine::Proxy;

/// Settings for the downloads from the hosts a pattern covers. `None` and empty fields leave the general setting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiteRule {
    /// A clean pattern, as [`clean_pattern`] returns it.
    pub pattern: String,
    pub user_agent: Option<String>,
    /// Sent with every request to the site, in place of a header of the same name from elsewhere.
    pub headers: Vec<(String, String)>,
    /// Connections for downloads that have no count of their own.
    pub connections: Option<usize>,
    /// How to reach the site, in place of the general proxy setting.
    pub proxy: Option<Proxy>,
}

/// Headers a rule may not set: they belong to how Ferry fetches the file (byte ranges, the connection, the body).
const RESERVED: [&str; 8] =
    ["host", "range", "if-range", "content-length", "connection", "transfer-encoding", "accept-encoding", "te"];

/// The pattern in its stored form (lower case, no scheme, path, port or trailing dot; a leading `.` reads as `*.`),
/// or `None` when it is not a host name pattern.
pub fn clean_pattern(text: &str) -> Option<String> {
    let mut t = text.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = t.strip_prefix(scheme) {
            t = rest.to_string();
        }
    }
    let t = t.split(['/', '?', '#']).next().unwrap_or_default();
    let t = t.rsplit_once('@').map_or(t, |(_, host)| host);
    let t = match t.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => t,
    };
    let t = t.trim_end_matches('.');
    let (wild, name) = match t.strip_prefix("*.").or_else(|| t.strip_prefix('.')) {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    let labels_ok = !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    labels_ok.then(|| if wild { format!("*.{name}") } else { name.to_string() })
}

/// Whether `pattern` (clean) covers `host` (lower case).
pub fn covers(pattern: &str, host: &str) -> bool {
    let host = host.trim_end_matches('.');
    match pattern.strip_prefix("*.") {
        Some(name) => host.len() > name.len() && host.ends_with(name) && host[..host.len() - name.len()].ends_with('.'),
        None => host == pattern || host.strip_suffix(pattern).is_some_and(|rest| rest.ends_with('.')),
    }
}

/// The rule for `host`: the most specific of those that cover it.
pub fn find<'a>(rules: &'a [SiteRule], host: &str) -> Option<&'a SiteRule> {
    let host = host.to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    // Same length: the host's own name first, then a wildcard (it is meant for the hosts under the name).
    rules.iter().filter(|r| covers(&r.pattern, host)).max_by_key(|r| {
        let name = r.pattern.trim_start_matches("*.");
        (name.len(), r.pattern == host, r.pattern.starts_with("*."))
    })
}

/// The rule for the host of `url`, if any.
pub fn find_for_url<'a>(rules: &'a [SiteRule], url: &str) -> Option<&'a SiteRule> {
    let host = reqwest::Url::parse(url).ok()?.host_str()?.to_string();
    find(rules, &host)
}

/// Whether a rule may set this header.
pub fn header_allowed(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && !header_reserved(name)
}

/// Whether this header belongs to how Ferry fetches a file, so no rule may set it.
pub fn header_reserved(name: &str) -> bool {
    RESERVED.iter().any(|r| name.trim().eq_ignore_ascii_case(r))
}

/// Reads headers written one per line as `Name: value` (blank lines are skipped). On failure, the number of the
/// first bad line (from 1).
pub fn parse_headers(text: &str) -> Result<Vec<(String, String)>, usize> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else { return Err(i + 1) };
        let value = value.trim();
        if !header_allowed(name) || value.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return Err(i + 1);
        }
        out.push((name.trim().to_string(), value.to_string()));
    }
    Ok(out)
}

/// Headers for one download: the rule's (and its browser identity) replace those of the same name in `own`.
pub fn merge_headers(rule: &SiteRule, own: &[(String, String)]) -> Vec<(String, String)> {
    let mut set: Vec<(String, String)> = rule.headers.clone();
    if let Some(agent) = rule.user_agent.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        set.retain(|(n, _)| !n.eq_ignore_ascii_case("user-agent"));
        set.push(("User-Agent".into(), agent.to_string()));
    }
    let mut merged: Vec<(String, String)> =
        own.iter().filter(|(n, _)| !set.iter().any(|(s, _)| s.eq_ignore_ascii_case(n))).cloned().collect();
    merged.extend(set);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str) -> SiteRule {
        SiteRule { pattern: pattern.into(), ..Default::default() }
    }

    #[test]
    fn cleans_patterns() {
        assert_eq!(clean_pattern(" HTTPS://Files.Example.COM:8443/a/b?x "), Some("files.example.com".into()));
        assert_eq!(clean_pattern("*.example.com"), Some("*.example.com".into()));
        assert_eq!(clean_pattern(".example.com."), Some("*.example.com".into()));
        assert_eq!(clean_pattern("user@host.example"), Some("host.example".into()));
        assert_eq!(clean_pattern("localhost"), Some("localhost".into()));
        for bad in ["", "*.", "exa mple.com", "-a.com", "a..com", "*.*.com", "ex_ample.com"] {
            assert_eq!(clean_pattern(bad), None, "{bad}");
        }
    }

    #[test]
    fn plain_names_cover_their_subdomains_and_wildcards_only_those() {
        assert!(covers("example.com", "example.com"));
        assert!(covers("example.com", "cdn.example.com"));
        assert!(!covers("example.com", "badexample.com"));
        assert!(!covers("example.com", "example.com.evil.net"));
        assert!(covers("*.example.com", "a.b.example.com"));
        assert!(!covers("*.example.com", "example.com"));
        assert!(!covers("*.example.com", "xexample.com"));
    }

    #[test]
    fn the_most_specific_rule_wins() {
        let rules = vec![rule("example.com"), rule("*.cdn.example.com"), rule("cdn.example.com"), rule("other.net")];
        assert_eq!(find(&rules, "EXAMPLE.com").unwrap().pattern, "example.com");
        assert_eq!(find(&rules, "cdn.example.com").unwrap().pattern, "cdn.example.com");
        assert_eq!(find(&rules, "eu.cdn.example.com").unwrap().pattern, "*.cdn.example.com");
        assert!(find(&rules, "example.org").is_none());
        assert_eq!(find_for_url(&rules, "https://a.other.net:8080/x.iso").unwrap().pattern, "other.net");
    }

    #[test]
    fn reads_headers_and_refuses_the_reserved_ones() {
        assert_eq!(
            parse_headers("Referer: https://x.example/\n\n  X-Token :abc  \n"),
            Ok(vec![("Referer".into(), "https://x.example/".into()), ("X-Token".into(), "abc".into())])
        );
        assert_eq!(parse_headers("Referer x"), Err(1));
        assert_eq!(parse_headers("A: 1\nRange: bytes=0-"), Err(2));
        assert_eq!(parse_headers("Bad Name: 1"), Err(1));
        assert_eq!(parse_headers("A: x\u{1}y"), Err(1));
    }

    #[test]
    fn rule_headers_replace_those_of_the_same_name() {
        let r = SiteRule {
            headers: vec![("Referer".into(), "https://site/".into()), ("User-Agent".into(), "old".into())],
            user_agent: Some("Agent/2".into()),
            ..rule("site")
        };
        let own = vec![("referer".into(), "browser".into()), ("Cookie".into(), "c=1".into())];
        let merged = merge_headers(&r, &own);
        assert_eq!(
            merged,
            vec![
                ("Cookie".to_string(), "c=1".to_string()),
                ("Referer".to_string(), "https://site/".to_string()),
                ("User-Agent".to_string(), "Agent/2".to_string()),
            ]
        );
    }
}
