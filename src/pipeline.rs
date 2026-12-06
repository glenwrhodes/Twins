//! The narrowing pipeline. Each stage keeps only groups that still have
//! at least two files, because a file alone in its group can't be a duplicate.

use crate::scan::FileEntry;
use std::collections::HashMap;

/// Files that are still candidates for being copies of each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub size: u64,
    pub files: Vec<FileEntry>,
}

/// Total number of files across all groups.
pub fn file_count(groups: &[Group]) -> usize {
    groups.iter().map(|g| g.files.len()).sum()
}

/// Stage 1: group files by exact size and drop sizes only one file has.
/// Groups come out largest size first; files within a group are sorted by path.
pub fn group_by_size(files: Vec<FileEntry>) -> Vec<Group> {
    let mut by_size: HashMap<u64, Vec<FileEntry>> = HashMap::new();
    for f in files {
        by_size.entry(f.size).or_default().push(f);
    }
    let mut groups: Vec<Group> = by_size
        .into_iter()
        .filter(|(_, files)| files.len() > 1)
        .map(|(size, mut files)| {
            files.sort_by(|a, b| a.path.cmp(&b.path));
            Group { size, files }
        })
        .collect();
    groups.sort_by(|a, b| b.size.cmp(&a.size));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(name: &str, size: u64) -> FileEntry {
        FileEntry { path: PathBuf::from(name), size }
    }

    #[test]
    fn drops_unique_sizes() {
        let groups = group_by_size(vec![
            entry("a", 10),
            entry("b", 20),
            entry("c", 10),
            entry("d", 30),
        ]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].size, 10);
        assert_eq!(file_count(&groups), 2);
    }

    #[test]
    fn largest_first_and_paths_sorted() {
        let groups = group_by_size(vec![
            entry("z", 5),
            entry("y", 500),
            entry("a", 5),
            entry("x", 500),
            entry("m", 5),
        ]);
        let sizes: Vec<u64> = groups.iter().map(|g| g.size).collect();
        assert_eq!(sizes, vec![500, 5]);
        let names: Vec<_> = groups[1].files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(names, vec![PathBuf::from("a"), PathBuf::from("m"), PathBuf::from("z")]);
    }

    #[test]
    fn all_unique_or_empty_gives_no_groups() {
        assert!(group_by_size(vec![entry("a", 1), entry("b", 2)]).is_empty());
        assert!(group_by_size(vec![]).is_empty());
    }
}
