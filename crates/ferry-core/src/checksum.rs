//! Checking a finished file against the checksum its publisher lists (SHA-256 or SHA-512).

use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use tokio_util::sync::CancellationToken;

use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HashAlgo {
    Sha256,
    Sha512,
}

impl HashAlgo {
    fn hex_len(self) -> usize {
        match self {
            HashAlgo::Sha256 => 64,
            HashAlgo::Sha512 => 128,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            HashAlgo::Sha256 => "SHA-256",
            HashAlgo::Sha512 => "SHA-512",
        }
    }
}

/// The expected digest of a file, as lower-case hex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checksum {
    pub algo: HashAlgo,
    pub hex: String,
}

impl Checksum {
    /// Reads a checksum the way publishers write it: bare hex (the length tells SHA-256 from SHA-512),
    /// `sha256:…`, `SHA-512 …`, or a line of a `SHA256SUMS` file (`<hex>  <name>`).
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (prefix, rest) = match text.split_once([':', ' ', '=']) {
            Some((p, r)) if algo_named(p).is_some() => (algo_named(p), r.trim()),
            _ => (None, text),
        };
        // A SUMS line: the digest comes first, the file name after it.
        let hex = rest.split_whitespace().next()?.trim_start_matches('*').to_ascii_lowercase();
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let algo = match (prefix, hex.len()) {
            (Some(a), n) if n == a.hex_len() => a,
            (None, 64) => HashAlgo::Sha256,
            (None, 128) => HashAlgo::Sha512,
            _ => return None,
        };
        Some(Self { algo, hex })
    }
}

impl std::fmt::Display for Checksum {
    /// `sha256:<hex>`, a form [`Checksum::parse`] reads back.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self.algo {
            HashAlgo::Sha256 => "sha256",
            HashAlgo::Sha512 => "sha512",
        };
        write!(f, "{name}:{}", self.hex)
    }
}

/// The digest of a file as lower-case hex. Blocks while it reads the whole file: call it off the UI thread.
pub fn compute(path: &Path, algo: HashAlgo) -> std::io::Result<String> {
    hash_file(path, algo, &CancellationToken::new()).map_err(|e| match e {
        Error::Io(e) => e,
        other => std::io::Error::other(other.to_string()),
    })
}

fn algo_named(name: &str) -> Option<HashAlgo> {
    match name.trim().to_ascii_lowercase().replace('-', "").as_str() {
        "sha256" => Some(HashAlgo::Sha256),
        "sha512" => Some(HashAlgo::Sha512),
        _ => None,
    }
}

/// Hashes the file and compares it with `expected`. Runs on a blocking thread; `cancel` stops it between chunks.
pub(crate) async fn verify(path: &Path, expected: &Checksum, cancel: &CancellationToken) -> Result<()> {
    let path = path.to_path_buf();
    let algo = expected.algo;
    let token = cancel.clone();
    let actual = tokio::task::spawn_blocking(move || hash_file(&path, algo, &token))
        .await
        .map_err(|e| Error::Other(format!("checksum task failed: {e}")))??;
    if actual == expected.hex {
        Ok(())
    } else {
        Err(Error::ChecksumMismatch { algo: algo.name(), expected: expected.hex.clone(), actual })
    }
}

fn hash_file(path: &Path, algo: HashAlgo, cancel: &CancellationToken) -> Result<String> {
    match algo {
        HashAlgo::Sha256 => digest::<Sha256>(path, cancel),
        HashAlgo::Sha512 => digest::<Sha512>(path, cancel),
    }
}

fn digest<D: Digest>(path: &Path, cancel: &CancellationToken) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = D::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Stopped);
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn the_written_form_reads_back_and_files_hash() {
        let c = Checksum::parse(EMPTY_SHA256).unwrap();
        assert_eq!(c.to_string(), format!("sha256:{EMPTY_SHA256}"));
        assert_eq!(Checksum::parse(&c.to_string()), Some(c));
        let path = std::env::temp_dir().join(format!("ferry-compute-{}", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        assert_eq!(compute(&path, HashAlgo::Sha256).unwrap(), EMPTY_SHA256);
        std::fs::remove_file(&path).unwrap();
        assert!(compute(&path, HashAlgo::Sha256).is_err());
    }

    #[test]
    fn reads_the_usual_forms() {
        let bare = Checksum::parse(&EMPTY_SHA256.to_uppercase()).unwrap();
        assert_eq!(bare, Checksum { algo: HashAlgo::Sha256, hex: EMPTY_SHA256.into() });
        assert_eq!(Checksum::parse(&format!("sha256:{EMPTY_SHA256}")), Some(bare.clone()));
        assert_eq!(Checksum::parse(&format!("SHA-256 {EMPTY_SHA256}")), Some(bare.clone()));
        assert_eq!(Checksum::parse(&format!("{EMPTY_SHA256}  debian-13.iso")), Some(bare.clone()));
        assert_eq!(Checksum::parse(&format!("{EMPTY_SHA256} *debian-13.iso")), Some(bare));
        let long = "a".repeat(128);
        assert_eq!(Checksum::parse(&long).unwrap().algo, HashAlgo::Sha512);
    }

    #[test]
    fn rejects_what_is_not_a_digest() {
        assert!(Checksum::parse("").is_none());
        assert!(Checksum::parse("abc").is_none());
        assert!(Checksum::parse(&"g".repeat(64)).is_none());
        // The named algorithm and the length must agree.
        assert!(Checksum::parse(&format!("sha512:{EMPTY_SHA256}")).is_none());
    }

    #[test]
    fn hashes_a_file() {
        let dir = std::env::temp_dir().join(format!("ferry-sum-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("empty");
        std::fs::write(&p, b"").unwrap();
        assert_eq!(hash_file(&p, HashAlgo::Sha256, &CancellationToken::new()).unwrap(), EMPTY_SHA256);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
