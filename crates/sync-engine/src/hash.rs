//! Content hashing for integrity verification and duplicate detection
//! (plan §9, §18).
//!
//! The Rust engine uses BLAKE3, as named in the plan. The Python reference
//! prototype uses BLAKE2b-256 because BLAKE3 is not in the Python standard
//! library; the algorithm name is recorded in every manifest
//! (`hash_algorithm`) so the two are never silently compared. See the
//! migration note in `crates/README.md`.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::error::Result;

/// Hash algorithm name recorded in manifests and checkpoints.
pub const HASH_ALGORITHM: &str = "blake3";

const READ_CHUNK: usize = 1024 * 1024;

/// Return the lowercase hex BLAKE3 hash of `data`.
pub fn hash_bytes(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

/// Return the lowercase hex BLAKE3 hash of the file at `path`, read in
/// chunks so large files are never loaded into memory whole.
pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; READ_CHUNK];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_bytes_is_deterministic_hex() {
        let first = hash_bytes(b"syncflow");
        let second = hash_bytes(b"syncflow");
        assert_eq!(first, second);
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, hash_bytes(b"syncfloW"));
        assert_ne!(hash_bytes(b""), hash_bytes(b"\0"));
    }
}
