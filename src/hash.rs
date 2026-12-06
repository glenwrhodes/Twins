//! BLAKE3 fingerprints of file contents.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// How much the partial hash reads from each end of a file.
pub const EDGE: u64 = 4 * 1024;

pub type Digest = [u8; 32];

/// A file's fingerprint and how many bytes were read from disk to make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hashed {
    pub digest: Digest,
    pub bytes_read: u64,
}

/// Hashes the first and last 4 KiB of a file. A file of 8 KiB or less is
/// hashed whole, so for small files the partial hash is already the full answer.
/// `size` is the size the scan saw; if the file is now shorter, this fails.
pub fn partial_hash(path: &Path, size: u64) -> io::Result<Hashed> {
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
    Ok(Hashed {
        digest: *hasher.finalize().as_bytes(),
        bytes_read: size.min(2 * EDGE),
    })
}

/// Hashes the whole file. Fails if the file is no longer `size` bytes long,
/// so a file that changed since the scan can't be matched by mistake.
pub fn full_hash(path: &Path, size: u64) -> io::Result<Hashed> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    if total != size {
        return Err(io::Error::other("file size changed since the scan"));
    }
    Ok(Hashed {
        digest: *hasher.finalize().as_bytes(),
        bytes_read: total,
    })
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
        partial_hash(&p, data.len() as u64).unwrap().digest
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
    fn full_hash_sees_the_middle() {
        let dir = tempfile::tempdir().unwrap();
        let a = pattern(300_000, 5); // bigger than the read buffer
        let mut b = a.clone();
        b[150_000] ^= 1;
        let write = |name: &str, data: &[u8]| {
            let p = dir.path().join(name);
            fs::write(&p, data).unwrap();
            full_hash(&p, data.len() as u64).unwrap().digest
        };
        let ha = write("a", &a);
        assert_eq!(ha, write("copy", &a));
        assert_ne!(ha, write("b", &b));
    }

    #[test]
    fn full_hash_rejects_changed_size() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        fs::write(&p, b"12345").unwrap();
        assert!(full_hash(&p, 5).is_ok());
        assert!(full_hash(&p, 4).is_err());
        assert!(full_hash(&p, 6).is_err());
    }

    #[test]
    fn reports_bytes_read() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big");
        let small = dir.path().join("small");
        fs::write(&big, pattern(1_000_000, 9)).unwrap();
        fs::write(&small, pattern(5_000, 9)).unwrap();
        assert_eq!(partial_hash(&big, 1_000_000).unwrap().bytes_read, 8192);
        assert_eq!(partial_hash(&small, 5_000).unwrap().bytes_read, 5_000);
        assert_eq!(full_hash(&big, 1_000_000).unwrap().bytes_read, 1_000_000);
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
