//! Human-readable sizes, speeds and durations, translated.

use gettextrs::gettext;
use gtk::glib;

/// Fills `{}` placeholders in a translated string, in order.
pub fn fill(template: &str, values: &[&str]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    for value in values {
        match rest.find("{}") {
            Some(at) => {
                out.push_str(&rest[..at]);
                out.push_str(value);
                rest = &rest[at + 2..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

pub fn size(bytes: u64) -> String {
    glib::format_size(bytes).to_string()
}

pub fn speed(bytes_per_second: u64) -> String {
    // Translators: a download speed, for example "8.2 MB/s"
    fill(&gettext("{}/s"), &[&size(bytes_per_second)])
}

/// "35 s", "4 min", "1 h 5 min".
pub fn duration(seconds: u64) -> String {
    if seconds < 60 {
        // Translators: seconds, keep it short
        fill(&gettext("{} s"), &[&seconds.to_string()])
    } else if seconds < 3600 {
        // Translators: minutes, keep it short
        fill(&gettext("{} min"), &[&seconds.div_ceil(60).to_string()])
    } else {
        let minutes = seconds.div_ceil(60);
        // Translators: hours and minutes, keep it short
        fill(&gettext("{} h {} min"), &[&(minutes / 60).to_string(), &(minutes % 60).to_string()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_in_order() {
        assert_eq!(fill("{} of {}", &["1", "2"]), "1 of 2");
        assert_eq!(fill("no placeholder", &["x"]), "no placeholder");
        assert_eq!(fill("{} and {}", &["only"]), "only and {}");
    }
}
