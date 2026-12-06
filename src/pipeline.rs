//! The narrowing pipeline. Each stage keeps only groups that still have
//! at least two files, because a file alone in its group can't be a duplicate.

use crate::hash::{EDGE, full_hash, partial_hash};
use crate::scan::{FileEntry, scan_with_min_size};
use file_id::{FileId, get_file_id};
use rayon::prelude::*;
use std::collections::HashMap;
use std::hash::Hash;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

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

/// The groups left after a hashing stage, how many bytes it read from disk,
/// and how many files could not be read.
#[derive(Debug, Default)]
pub struct Refined {
    pub groups: Vec<Group>,
    pub bytes_read: u64,
    pub unreadable: u64,
}

/// Splits each group by `key` and drops sub-groups of one. `key` returns the
/// key and how many bytes it read to compute it. Files whose key can't be
/// computed (e.g. unreadable) are dropped and counted.
///
/// Keys are computed in parallel on the current rayon pool, across all groups
/// at once (most groups hold only two files). The result doesn't depend on
/// the thread count: group order is kept, files keep their order, and
/// sub-groups of the same size are ordered by first path.
pub fn refine<K, F>(groups: Vec<Group>, key: F) -> Refined
where
    K: Eq + Hash + Send,
    F: Fn(&FileEntry) -> io::Result<(K, u64)> + Sync,
{
    let sizes: Vec<u64> = groups.iter().map(|g| g.size).collect();
    let jobs: Vec<(usize, FileEntry)> = groups
        .into_iter()
        .enumerate()
        .flat_map(|(gi, g)| g.files.into_iter().map(move |f| (gi, f)))
        .collect();
    // One file per task: files arrive largest first, so letting rayon batch
    // neighbours would put the biggest files on the same thread, one after another.
    let keyed: Vec<(usize, FileEntry, io::Result<(K, u64)>)> = jobs
        .into_par_iter()
        .with_max_len(1)
        .map(|(gi, f)| {
            let k = key(&f);
            (gi, f, k)
        })
        .collect();

    let mut out = Refined::default();
    let mut by_group: Vec<HashMap<K, Vec<FileEntry>>> = sizes.iter().map(|_| HashMap::new()).collect();
    for (gi, f, k) in keyed {
        match k {
            Ok((k, read)) => {
                out.bytes_read += read;
                by_group[gi].entry(k).or_default().push(f);
            }
            Err(_) => out.unreadable += 1,
        }
    }
    for (by_key, size) in by_group.into_iter().zip(sizes) {
        let mut subs: Vec<Group> = by_key
            .into_values()
            .filter(|files| files.len() > 1)
            .map(|files| Group { size, files })
            .collect();
        subs.sort_by(|a, b| a.files[0].path.cmp(&b.files[0].path));
        out.groups.extend(subs);
    }
    out
}

/// Stage 2: split by a hash of the first and last 4 KiB of each file.
pub fn split_by_partial_hash(groups: Vec<Group>) -> Refined {
    refine(groups, |f| partial_hash(&f.path, f.size).map(|h| (h.digest, h.bytes_read)))
}

/// Stage 3: split by a hash of the whole file. Files no bigger than 8 KiB are
/// not read again: the partial hash already read them whole, so they all get
/// the same placeholder key and their group stays together.
pub fn split_by_full_hash(groups: Vec<Group>) -> Refined {
    refine(groups, |f| {
        if f.size <= 2 * EDGE {
            Ok(([0u8; 32], 0))
        } else {
            full_hash(&f.path, f.size).map(|h| (h.digest, h.bytes_read))
        }
    })
}

/// What one stage of the funnel left and what it cost.
#[derive(Debug, Clone, PartialEq)]
pub struct StageStats {
    pub name: &'static str,
    pub files: usize,
    /// `None` for the scan, which doesn't group anything.
    pub groups: Option<usize>,
    /// File contents read from disk (the scan reads only metadata).
    pub bytes_read: u64,
    pub elapsed: Duration,
}

/// The full result of a run: the funnel and the duplicates it found.
#[derive(Debug)]
pub struct Outcome {
    /// Threads in the rayon pool the hashing ran on.
    pub threads: usize,
    pub scanned_bytes: u64,
    pub scan_errors: u64,
    pub unreadable: u64,
    pub stages: Vec<StageStats>,
    pub duplicates: Vec<Group>,
    /// What the full hash would have read if there were no partial-hash stage:
    /// every size-matched file bigger than 8 KiB, read in full.
    pub full_read_without_partial: u64,
    /// Names that turned out to be hard links to a file already seen.
    pub already_linked: AlreadyLinked,
    /// Files under this many bytes were left out (`--min-size`; 0 = none).
    pub min_size: u64,
    /// How many non-empty files were left out for being under `min_size`.
    pub ignored_small: u64,
}

/// Settings for a run.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Leave out files smaller than this many bytes.
    pub min_size: u64,
}

/// Extra names that already share their data with another file. They take
/// no extra space, so they are not duplicates and not waste.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AlreadyLinked {
    /// Names beyond the first for each file (a file with 3 names counts 2).
    pub names: usize,
    /// Space those names would take if each were a separate copy.
    pub bytes: u64,
}

/// Merges names that are the same file on disk (hard links) into one entry,
/// then drops groups left with fewer than two distinct files. Identities are
/// read in parallel. A file whose identity can't be read is treated as
/// distinct; if it really is unreadable, hashing will drop it later.
pub fn merge_hard_links(groups: Vec<Group>) -> (Vec<Group>, AlreadyLinked) {
    let ids: Vec<Vec<Option<FileId>>> = groups
        .par_iter()
        .map(|g| g.files.par_iter().map(|f| get_file_id(&f.path).ok()).collect())
        .collect();
    let mut linked = AlreadyLinked::default();
    let mut out = Vec::with_capacity(groups.len());
    for (group, ids) in groups.into_iter().zip(ids) {
        let mut files: Vec<FileEntry> = Vec::with_capacity(group.files.len());
        let mut seen: HashMap<FileId, usize> = HashMap::new();
        for (f, id) in group.files.into_iter().zip(ids) {
            match id {
                // Another name for a file we already have: files are sorted
                // by path, so the first name seen stays the main one.
                Some(id) if seen.contains_key(&id) => {
                    files[seen[&id]].also.push(f.path);
                    linked.names += 1;
                    linked.bytes += group.size;
                }
                Some(id) => {
                    seen.insert(id, files.len());
                    files.push(f);
                }
                None => files.push(f),
            }
        }
        if files.len() > 1 {
            out.push(Group { size: group.size, files });
        }
    }
    (out, linked)
}

/// Runs the whole pipeline on `root`: scan, size (merging existing hard
/// links), partial hash, full hash.
/// Hashing runs on the current rayon pool; use `ThreadPool::install` to choose one.
pub fn find_duplicates(root: &Path) -> Outcome {
    find_duplicates_with(root, Options::default())
}

/// `find_duplicates` with options, such as a minimum file size.
pub fn find_duplicates_with(root: &Path, options: Options) -> Outcome {
    let t = Instant::now();
    let scan = scan_with_min_size(root, options.min_size);
    let scan_stage = StageStats {
        name: "Scan",
        files: scan.files.len(),
        groups: None,
        bytes_read: 0,
        elapsed: t.elapsed(),
    };
    let scanned_bytes = scan.total_size();

    // Same size, then names that are already the same file merged into one.
    let t = Instant::now();
    let (by_size, already_linked) = merge_hard_links(group_by_size(scan.files));
    let size_stage = stage("Same size", &by_size, 0, t);
    let full_read_without_partial = by_size
        .iter()
        .filter(|g| g.size > 2 * EDGE)
        .map(|g| g.size * g.files.len() as u64)
        .sum();

    let t = Instant::now();
    let partial = split_by_partial_hash(by_size);
    let partial_stage = stage("Same partial hash", &partial.groups, partial.bytes_read, t);

    let t = Instant::now();
    let mut full = split_by_full_hash(partial.groups);
    let full_stage = stage("Same full hash", &full.groups, full.bytes_read, t);
    sort_by_wasted(&mut full.groups);

    Outcome {
        threads: rayon::current_num_threads(),
        scanned_bytes,
        scan_errors: scan.errors,
        unreadable: partial.unreadable + full.unreadable,
        stages: vec![scan_stage, size_stage, partial_stage, full_stage],
        duplicates: full.groups,
        full_read_without_partial,
        already_linked,
        min_size: options.min_size,
        ignored_small: scan.ignored_small,
    }
}

/// Biggest wins first: most wasted space, then bigger files, then by path.
pub fn sort_by_wasted(groups: &mut [Group]) {
    groups.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then(b.size.cmp(&a.size))
            .then_with(|| a.files[0].path.cmp(&b.files[0].path))
    });
}

fn stage(name: &'static str, groups: &[Group], bytes_read: u64, started: Instant) -> StageStats {
    StageStats {
        name,
        files: file_count(groups),
        groups: Some(groups.len()),
        bytes_read,
        elapsed: started.elapsed(),
    }
}

impl Group {
    /// Space taken by the extra copies: every file beyond the first.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64 - 1)
    }
}

/// Total space wasted across all duplicate groups.
pub fn total_wasted(groups: &[Group]) -> u64 {
    groups.iter().map(Group::wasted).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(name: &str, size: u64) -> FileEntry {
        FileEntry::new(name, size)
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

    #[test]
    fn refine_splits_drops_singles_and_counts_errors() {
        // Key = first letter of the name; "!" names fail to "read".
        let groups = group_by_size(vec![
            entry("a1", 9),
            entry("a2", 9),
            entry("b1", 9),
            entry("!x", 9),
            entry("c1", 9),
            entry("c2", 9),
        ]);
        let r = refine(groups, |f| {
            let name = f.path.to_string_lossy().into_owned();
            if name.starts_with('!') {
                Err(io::Error::other("unreadable"))
            } else {
                Ok((name.chars().next().unwrap(), 10))
            }
        });
        assert_eq!(r.unreadable, 1);
        assert_eq!(r.bytes_read, 50);
        assert_eq!(r.groups.len(), 2);
        assert_eq!(r.groups[0].files[0].path, PathBuf::from("a1"));
        assert_eq!(r.groups[1].files[0].path, PathBuf::from("c1"));
        assert!(r.groups.iter().all(|g| g.size == 9));
    }

    #[test]
    fn partial_hash_stage_on_real_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        let base: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        let mut middle = base.clone();
        middle[10_000] ^= 0xFF;
        let mut start = base.clone();
        start[0] ^= 0xFF;
        std::fs::write(p("orig"), &base).unwrap();
        std::fs::write(p("copy"), &base).unwrap();
        std::fs::write(p("middle"), &middle).unwrap();
        std::fs::write(p("start"), &start).unwrap();

        let files = crate::scan::scan(dir.path()).files;
        let r = split_by_partial_hash(group_by_size(files));
        assert_eq!(r.groups.len(), 1);
        let names: Vec<_> = r.groups[0].files.iter().map(|f| f.path.file_name().unwrap().to_owned()).collect();
        // "start" drops out; "middle" still looks like a twin until the full hash.
        assert_eq!(names, vec!["copy", "middle", "orig"]);

        let full = split_by_full_hash(r.groups);
        assert_eq!(full.groups.len(), 1);
        let names: Vec<_> = full.groups[0].files.iter().map(|f| f.path.file_name().unwrap().to_owned()).collect();
        assert_eq!(names, vec!["copy", "orig"]);
        assert_eq!(full.groups[0].wasted(), 20_000);
    }

    #[test]
    fn full_hash_skips_small_groups() {
        // These paths don't exist: if the stage tried to read them, they'd be dropped.
        let small = Group { size: 2 * EDGE, files: vec![entry("nope1", 2 * EDGE), entry("nope2", 2 * EDGE)] };
        let r = split_by_full_hash(vec![small.clone()]);
        assert_eq!(r.groups, vec![small]);
        assert_eq!(r.unreadable, 0);

        let big = Group { size: 2 * EDGE + 1, files: vec![entry("nope3", 2 * EDGE + 1), entry("nope4", 2 * EDGE + 1)] };
        let r = split_by_full_hash(vec![big]);
        assert!(r.groups.is_empty());
        assert_eq!(r.unreadable, 2);
    }

    #[test]
    fn wasted_counts_every_extra_copy() {
        let g = Group { size: 100, files: vec![entry("a", 100), entry("b", 100), entry("c", 100)] };
        assert_eq!(g.wasted(), 200);
        let h = Group { size: 7, files: vec![entry("x", 7), entry("y", 7)] };
        assert_eq!(total_wasted(&[g, h]), 207);
        assert_eq!(total_wasted(&[]), 0);
    }

    #[test]
    fn funnel_counts_files_and_bytes_per_stage() {
        let dir = tempfile::tempdir().unwrap();
        let w = |n: &str, d: &[u8]| std::fs::write(dir.path().join(n), d).unwrap();
        let big: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        let mut other = big.clone();
        other[0] ^= 0xFF; // same size, differs at the start
        w("big1", &big);
        w("big2", &big);
        w("big3", &other);
        w("small1", &[1u8; 100]);
        w("small2", &[1u8; 100]);
        w("lonely", &[2u8; 50]);

        let o = find_duplicates(dir.path());
        let s = &o.stages;
        assert_eq!(s.iter().map(|s| s.name).collect::<Vec<_>>(),
                   vec!["Scan", "Same size", "Same partial hash", "Same full hash"]);
        assert_eq!(s.iter().map(|s| s.files).collect::<Vec<_>>(), vec![6, 5, 4, 4]);
        assert_eq!(s.iter().map(|s| s.groups).collect::<Vec<_>>(),
                   vec![None, Some(2), Some(2), Some(2)]);
        assert_eq!(s[0].bytes_read, 0);
        assert_eq!(s[1].bytes_read, 0);
        assert_eq!(s[2].bytes_read, 3 * 8192 + 2 * 100); // edges of big files, small files whole
        assert_eq!(s[3].bytes_read, 2 * 20_000);         // only the two real twins, small ones skipped
        assert_eq!(o.full_read_without_partial, 3 * 20_000);
        assert_eq!(o.scanned_bytes, 3 * 20_000 + 200 + 50);
        assert_eq!(total_wasted(&o.duplicates), 20_000 + 100);
    }

    #[test]
    fn same_result_on_one_thread_and_many() {
        let dir = tempfile::tempdir().unwrap();
        // 40 groups of mixed sizes: copies, same-edge fakes and small files.
        for i in 0..40u32 {
            let len = 1_000 + (i as usize) * 3_000;
            let data: Vec<u8> = (0..len).map(|j| ((j as u32 * 7 + i) % 253) as u8).collect();
            let mut fake = data.clone();
            fake[len / 2] ^= 0xFF;
            std::fs::create_dir_all(dir.path().join(format!("d{}", i % 5))).unwrap();
            std::fs::write(dir.path().join(format!("a{i}")), &data).unwrap();
            std::fs::write(dir.path().join(format!("d{}/b{i}", i % 5)), &data).unwrap();
            std::fs::write(dir.path().join(format!("c{i}")), &fake).unwrap();
        }
        let run = |threads| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| find_duplicates(dir.path()))
        };
        let one = run(1);
        let many = run(8);
        assert_eq!(one.threads, 1);
        assert_eq!(many.threads, 8);
        assert!(!one.duplicates.is_empty());
        assert_eq!(one.duplicates, many.duplicates);
        let counts = |o: &Outcome| o.stages.iter().map(|s| (s.files, s.groups, s.bytes_read)).collect::<Vec<_>>();
        assert_eq!(counts(&one), counts(&many));
    }

    #[test]
    fn sorts_by_wasted_space_biggest_first() {
        let g = |size: u64, n: usize, name: &str| Group {
            size,
            files: (0..n).map(|i| entry(&format!("{name}{i}"), size)).collect(),
        };
        // wasted: 100, 300 (3 copies of 150), 200, and a 200 tie broken by size
        let mut groups = vec![g(100, 2, "a"), g(150, 3, "b"), g(200, 2, "c"), g(50, 5, "d")];
        sort_by_wasted(&mut groups);
        let order: Vec<u64> = groups.iter().map(|g| g.wasted()).collect();
        assert_eq!(order, vec![300, 200, 200, 100]);
        assert_eq!(groups[1].size, 200); // same waste, bigger file first
        assert_eq!(groups[2].size, 50);
    }

    #[test]
    fn existing_hard_links_are_not_waste() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        let data = vec![42u8; 20_000];
        std::fs::write(p("a"), &data).unwrap();
        std::fs::hard_link(p("a"), p("a-link")).unwrap(); // same file, second name
        std::fs::write(p("copy"), &data).unwrap(); // a real second copy
        std::fs::write(p("solo"), vec![1u8; 500]).unwrap();
        std::fs::hard_link(p("solo"), p("solo-link")).unwrap(); // linked, no copy

        let o = find_duplicates(dir.path());
        assert_eq!(o.duplicates.len(), 1);
        let g = &o.duplicates[0];
        assert_eq!(g.files.len(), 2, "a and a-link are one file");
        assert_eq!(g.wasted(), 20_000);
        assert_eq!(g.files[0].path, p("a"));
        assert_eq!(g.files[0].also, vec![p("a-link")]);
        assert_eq!(o.already_linked, AlreadyLinked { names: 2, bytes: 20_000 + 500 });
        // the linked file was hashed once, not twice
        assert_eq!(o.stages[3].bytes_read, 2 * 20_000);
    }

    #[test]
    fn min_size_ignores_small_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let w = |n: &str, d: &[u8]| std::fs::write(dir.path().join(n), d).unwrap();
        w("small1", &[1u8; 100]);
        w("small2", &[1u8; 100]);
        w("big1", &[2u8; 10_000]);
        w("big2", &[2u8; 10_000]);

        assert_eq!(find_duplicates(dir.path()).duplicates.len(), 2);
        let o = find_duplicates_with(dir.path(), Options { min_size: 1024 });
        assert_eq!(o.duplicates.len(), 1);
        assert_eq!(o.duplicates[0].size, 10_000);
        assert_eq!(o.ignored_small, 2);
        assert_eq!(o.min_size, 1024);
        assert_eq!(o.stages[0].files, 2, "the scan stage counts only files it kept");
    }
}
