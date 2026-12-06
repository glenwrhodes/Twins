//! BLAKE3 fingerprints of file contents.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// How much the partial hash reads from each end of a file.
pub const EDGE: u64 = 4 * 1024;

pub type Digest = [u8; 32];

/// Hashes the first and last 4 KiB of a file. A file of 8 KiB or less is
/// hashed whole, so for small files the partial hash is already the full answer.
/// `size` is the size the scan saw; if the file is now shorter, this fails.
pub fn partial_hash(path: &Path, size: u64) -> io::Result<Digest> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    if size <= 2 * EDGE {
        let mut buf = vec![0u8; size as usize];
        file.read_exact(&mut buf)?;
        hasher.update(&buf);
    } else {
        let mut buf = [0u8; EDGE as usize];
        file.read_exact(&mut buf)?;
        hasher.update(&buf);
        file.seek(SeekFrom::Start(size - EDGE))?;
        file.read_exact(&mut buf)?;
        hasher.update(&buf);
    }
    Ok(*hasher.finalize().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn pattern(len: usize, seed: u8) -> Vec<u8> {
        (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    fn hash_of(dir: &Path, name: &str, data: &[u8]) -> Digest {
        let p = dir.join(name);
        fs::write(&p, data).unwrap();
        partial_hash(&p, data.len() as u64).unwrap()
    }

    #[test]
    fn same_edges_different_middle_look_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let a = pattern(100_000, 1);
        let mut b = a.clone();
        b[50_000] ^= 0xFF;
        assert_eq!(hash_of(dir.path(), "a", &a), hash_of(dir.path(), "b", &b));
    }

    #[test]
    fn different_start_or_end_differ() {
        let dir = tempfile::tempdir().unwrap();
        let a = pattern(100_000, 1);
        let mut head = a.clone();
        head[10] ^= 1;
        let mut tail = a.clone();
        tail[99_990] ^= 1;
        let ha = hash_of(dir.path(), "a", &a);
        assert_ne!(ha, hash_of(dir.path(), "head", &head));
        assert_ne!(ha, hash_of(dir.path(), "tail", &tail));
    }

    #[test]
    fn small_files_are_hashed_whole() {
        let dir = tempfile::tempdir().unwrap();
        let a = pattern(8 * 1024, 3);
        let mut b = a.clone();
        b[4_500] ^= 1; // middle of an 8 KiB file
        assert_ne!(hash_of(dir.path(), "a", &a), hash_of(dir.path(), "b", &b));
    }

    #[test]
    fn file_shorter_than_expected_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("short");
        fs::write(&p, b"abc").unwrap();
        assert!(partial_hash(&p, 3).is_ok());
        assert!(partial_hash(&p, 10).is_err());
    }
}
