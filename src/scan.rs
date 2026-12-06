//! Walks a folder tree and records every regular file with its size.

use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

/// One file found by the scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    /// Last-modified time when scanned, so hard-link mode can tell if the
    /// file changed in the meantime.
    pub modified: Option<SystemTime>,
    /// Other names for this same file (existing hard links), found after
    /// the size check. They share its data, so they aren't extra copies.
    pub also: Vec<PathBuf>,
}

impl FileEntry {
    pub fn new(path: impl Into<PathBuf>, size: u64) -> Self {
        FileEntry { path: path.into(), size, modified: None, also: Vec::new() }
    }

    /// This file's path followed by its other names.
    pub fn names(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.path).chain(&self.also)
    }
}

/// Everything the scan found, plus how many entries it could not read.
#[derive(Debug, Default)]
pub struct ScanResult {
    pub files: Vec<FileEntry>,
    pub errors: u64,
    /// Non-empty files left out because they were under the minimum size.
    pub ignored_small: u64,
}

impl ScanResult {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// Walks `root` recursively. Symlinks are not followed and not counted.
/// Empty files are skipped: they hold no data, so they can't waste space.
pub fn scan(root: &Path) -> ScanResult {
    scan_with_min_size(root, 0)
}

/// Like `scan`, but files smaller than `min_size` bytes are left out too
/// (and counted in `ignored_small`).
pub fn scan_with_min_size(root: &Path, min_size: u64) -> ScanResult {
    let mut result = ScanResult::default();
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => {
                result.errors += 1;
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        match entry.metadata() {
            Ok(meta) if meta.len() > 0 && meta.len() < min_size => result.ignored_small += 1,
            Ok(meta) if meta.len() > 0 => result.files.push(FileEntry {
                modified: meta.modified().ok(),
                size: meta.len(),
                path: entry.into_path(),
                also: Vec::new(),
            }),
            Ok(_) => {}
            Err(_) => result.errors += 1,
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn counts_nested_files_and_sizes() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("one.txt"), b"hello").unwrap();
        fs::write(dir.path().join("a/two.bin"), vec![7u8; 1000]).unwrap();
        fs::write(dir.path().join("a/b/three.bin"), vec![1u8; 24]).unwrap();

        let r = scan(dir.path());
        assert_eq!(r.files.len(), 3);
        assert_eq!(r.total_size(), 5 + 1000 + 24);
        assert_eq!(r.errors, 0);
    }

    #[test]
    fn skips_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("empty"), b"").unwrap();
        fs::write(dir.path().join("full"), b"x").unwrap();

        let r = scan(dir.path());
        assert_eq!(r.files.len(), 1);
        assert_eq!(r.files[0].size, 1);
    }

    #[test]
    fn empty_folder_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let r = scan(dir.path());
        assert!(r.files.is_empty());
        assert_eq!(r.total_size(), 0);
    }

    #[test]
    fn min_size_leaves_small_files_out_and_counts_them() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("empty"), b"").unwrap();
        fs::write(dir.path().join("small"), [1u8; 99]).unwrap();
        fs::write(dir.path().join("exact"), [1u8; 100]).unwrap();
        fs::write(dir.path().join("big"), [1u8; 5000]).unwrap();

        let r = scan_with_min_size(dir.path(), 100);
        let mut sizes: Vec<u64> = r.files.iter().map(|f| f.size).collect();
        sizes.sort();
        assert_eq!(sizes, vec![100, 5000], "100 bytes is not under a 100-byte minimum");
        assert_eq!(r.ignored_small, 1, "the empty file is skipped, not counted as small");
        assert_eq!(scan(dir.path()).files.len(), 3);
    }
}
