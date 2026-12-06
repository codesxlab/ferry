//! The resume file kept next to a partial download (`name.ext.ferry`).

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::naming::with_suffix;
use crate::segments::Segment;

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeState {
    pub version: u32,
    pub url: String,
    pub size: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub segments: Vec<Segment>,
    /// What mirrors wrote, in this and earlier sessions: compared with the main link when the file is complete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirror_spans: Vec<MirrorSpan>,
}

/// Bytes a mirror wrote into the partial file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorSpan {
    pub start: u64,
    pub end: u64,
    /// The mirror as the user gave it.
    pub mirror: String,
}

impl ResumeState {
    pub fn new(
        url: String,
        size: u64,
        etag: Option<String>,
        last_modified: Option<String>,
        segments: Vec<Segment>,
    ) -> Self {
        Self { version: VERSION, url, size, etag, last_modified, segments, mirror_spans: Vec::new() }
    }

    /// Whether the remote file is still the one this state was saved for.
    pub fn matches(&self, size: Option<u64>, etag: Option<&str>, last_modified: Option<&str>) -> bool {
        if self.version != VERSION || size != Some(self.size) {
            return false;
        }
        match (self.etag.as_deref(), etag) {
            (Some(a), Some(b)) => a == b,
            _ => match (self.last_modified.as_deref(), last_modified) {
                (Some(a), Some(b)) => a == b,
                // Neither validator on both sides: the size is all we can compare.
                _ => self.etag.is_none() && etag.is_none(),
            },
        }
    }

    /// Segments are consistent: inside the file, positions within their range.
    pub fn is_valid(&self) -> bool {
        !self.segments.is_empty()
            && self.segments.iter().all(|s| s.start <= s.pos && s.pos <= s.end && s.end <= self.size)
            && self.mirror_spans.iter().all(|m| m.start < m.end && m.end <= self.size)
    }
}

/// `name.ext` -> `name.ext.part` (the data) and `name.ext.ferry` (this state).
pub fn part_path(target: &Path) -> PathBuf {
    with_suffix(target, ".part")
}

pub fn state_path(target: &Path) -> PathBuf {
    with_suffix(target, ".ferry")
}

pub fn load(path: &Path) -> Option<ResumeState> {
    let bytes = std::fs::read(path).ok()?;
    let state: ResumeState = serde_json::from_slice(&bytes).ok()?;
    state.is_valid().then_some(state)
}

/// Writes atomically: a temporary file, synced, then renamed over the old state.
pub fn save(path: &Path, state: &ResumeState) -> std::io::Result<()> {
    let tmp = with_suffix(path, ".tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(state).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ResumeState {
        ResumeState::new("http://x/a".into(), 100, Some("\"v1\"".into()), None, vec![Segment::new(0, 100)])
    }

    #[test]
    fn matches_on_etag_then_last_modified_then_size() {
        let s = sample();
        assert!(s.matches(Some(100), Some("\"v1\""), None));
        assert!(!s.matches(Some(100), Some("\"v2\""), None));
        assert!(!s.matches(Some(99), Some("\"v1\""), None));
        let mut lm = sample();
        lm.etag = None;
        lm.last_modified = Some("Mon".into());
        assert!(lm.matches(Some(100), None, Some("Mon")));
        assert!(!lm.matches(Some(100), None, Some("Tue")));
        let mut bare = sample();
        bare.etag = None;
        assert!(bare.matches(Some(100), None, None));
        // The server now sends an ETag we never saw: cannot prove it is the same file.
        assert!(!bare.matches(Some(100), Some("\"x\""), None));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("ferry-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.iso.ferry");
        save(&p, &sample()).unwrap();
        assert_eq!(load(&p), Some(sample()));
        std::fs::write(&p, b"{broken").unwrap();
        assert_eq!(load(&p), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_inconsistent_segments() {
        let mut s = sample();
        s.segments = vec![Segment { start: 0, end: 200, pos: 0 }];
        assert!(!s.is_valid());
    }
}
