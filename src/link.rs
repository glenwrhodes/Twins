//! Hard-link mode: for each duplicate group, keep one file and replace the
//! other copies with hard links to it, so the data is stored once.
//!
//! `plan_links` only plans and never touches the disk. `apply_links` carries
//! a plan out, one copy at a time, and never deletes a copy before its
//! replacement link exists:
//!
//! 1. Check the kept file and the copy still have the size and modified time
//!    the scan saw, and are on the same drive.
//! 2. Make a hard link to the kept file beside the copy, under a temporary name.
//! 3. Rename that link over the copy (an atomic replace).
//!
//! If any step fails, the temporary link is removed and the copy is left as
//! it was.

use crate::pipeline::Group;
use crate::scan::FileEntry;
use file_id::{FileId, get_file_id};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What hard-link mode does with one duplicate group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkPlan {
    pub size: u64,
    /// The file that stays as it is.
    pub keep: FileEntry,
    /// Copies that become hard links to `keep`, each with all its names.
    pub replace: Vec<FileEntry>,
}

impl LinkPlan {
    /// Space freed once every copy in `replace` shares `keep`'s data.
    pub fn frees(&self) -> u64 {
        self.size * self.replace.len() as u64
    }

    /// Every name that gets replaced by a link (copies and their other names).
    pub fn replaced_names(&self) -> impl Iterator<Item = &PathBuf> {
        self.replace.iter().flat_map(FileEntry::names)
    }
}

/// Which file of a group to keep: the one with the shortest path, then the
/// first alphabetically. Hard links share one copy of the data, so the choice
/// only decides whose timestamps and permissions all the names end up with;
/// the shortest path is usually the original (`photo.jpg`, not
/// `backup\old\photo (1).jpg`).
fn keeper(group: &Group) -> usize {
    (0..group.files.len())
        .min_by(|&a, &b| {
            let (pa, pb) = (&group.files[a].path, &group.files[b].path);
            pa.as_os_str().len().cmp(&pb.as_os_str().len()).then_with(|| pa.cmp(pb))
        })
        .expect("a duplicate group has at least two files")
}

/// One plan per group, in the same order as `groups`.
pub fn plan_links(groups: &[Group]) -> Vec<LinkPlan> {
    groups
        .iter()
        .map(|g| {
            let k = keeper(g);
            LinkPlan {
                size: g.size,
                keep: g.files[k].clone(),
                replace: g
                    .files
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != k)
                    .map(|(_, f)| f.clone())
                    .collect(),
            }
        })
        .collect()
}

/// Total space the plans would free.
pub fn total_frees(plans: &[LinkPlan]) -> u64 {
    plans.iter().map(LinkPlan::frees).sum()
}

// --- Applying ---------------------------------------------------------------

/// A name that could not be replaced, and why. The file at `path` is unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub path: PathBuf,
    pub reason: String,
}

/// What happened when one plan was carried out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// Space actually freed: the size, once for each copy whose every name
    /// now links to the kept file.
    pub freed: u64,
    /// Names replaced by a link.
    pub linked_names: usize,
    pub failures: Vec<Failure>,
}

/// The result of `apply_links`, one entry per plan, in plan order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub per_plan: Vec<Applied>,
}

impl ApplyReport {
    pub fn freed(&self) -> u64 {
        self.per_plan.iter().map(|a| a.freed).sum()
    }
    pub fn linked_names(&self) -> usize {
        self.per_plan.iter().map(|a| a.linked_names).sum()
    }
    pub fn failures(&self) -> impl Iterator<Item = &Failure> {
        self.per_plan.iter().flat_map(|a| &a.failures)
    }
}

/// Carries out the plans. Runs one file at a time; see the module docs for
/// the steps and the safety checks.
pub fn apply_links(plans: &[LinkPlan]) -> ApplyReport {
    ApplyReport { per_plan: plans.iter().map(apply_plan).collect() }
}

fn apply_plan(plan: &LinkPlan) -> Applied {
    let mut done = Applied::default();
    let mut failures = Vec::new();

    let keep_id = match unchanged(&plan.keep).and_then(|()| identity(&plan.keep.path)) {
        Ok(id) => id,
        Err(why) => {
            failures.push(failure(&plan.keep.path, format!("kept file {why}; group skipped")));
            done.failures = failures;
            return done;
        }
    };

    for copy in &plan.replace {
        let copy_id = match unchanged(copy).and_then(|()| identity(&copy.path)) {
            Ok(id) => id,
            Err(why) => {
                failures.push(failure(&copy.path, why));
                continue;
            }
        };
        if volume(&copy_id) != volume(&keep_id) {
            failures.push(failure(
                &copy.path,
                "is on a different drive from the kept file, and hard links can't cross drives".into(),
            ));
            continue;
        }
        if copy_id == keep_id {
            continue; // already the same file: nothing to do
        }
        let mut all_linked = true;
        for name in copy.names() {
            // Every other name must still be this same file, or we'd be
            // replacing something the scan didn't compare.
            if name != &copy.path && identity(name).ok() != Some(copy_id) {
                failures.push(failure(name, format!("is no longer the same file as {}", copy.path.display())));
                all_linked = false;
                continue;
            }
            match replace_with_link(&plan.keep.path, name) {
                Ok(()) => done.linked_names += 1,
                Err(e) => {
                    failures.push(failure(name, format!("could not be replaced: {e}")));
                    all_linked = false;
                }
            }
        }
        if all_linked {
            done.freed += plan.size;
        }
    }
    done.failures = failures;
    done
}

fn failure(path: &Path, reason: String) -> Failure {
    Failure { path: path.to_path_buf(), reason }
}

fn identity(path: &Path) -> Result<FileId, String> {
    get_file_id(path).map_err(|e| format!("can't be identified: {e}"))
}

/// The drive (volume or device) part of a file identity.
fn volume(id: &FileId) -> u64 {
    match *id {
        FileId::Inode { device_id, .. } => device_id,
        FileId::LowRes { volume_serial_number, .. } => volume_serial_number as u64,
        FileId::HighRes { volume_serial_number, .. } => volume_serial_number,
    }
}

/// Is the file still the one the scan saw (same size, same modified time)?
fn unchanged(entry: &FileEntry) -> Result<(), String> {
    let meta = fs::symlink_metadata(&entry.path).map_err(|e| format!("can't be read now: {e}"))?;
    if !meta.is_file() {
        return Err("is no longer a regular file".into());
    }
    if meta.len() != entry.size {
        return Err("changed size since the scan".into());
    }
    if meta.modified().ok() != entry.modified {
        return Err("was modified since the scan".into());
    }
    Ok(())
}

/// Replaces `target` with a hard link to `keep`. A temporary link is made
/// beside `target` first and then renamed over it, so `target` is never
/// missing: it is either the old file or the new link.
fn replace_with_link(keep: &Path, target: &Path) -> io::Result<()> {
    let dir = target.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut n = 0;
    let tmp = loop {
        let tmp = dir.join(format!(".twins-{}-{n}.tmp", std::process::id()));
        match fs::hard_link(keep, &tmp) {
            Ok(()) => break tmp,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(e),
        }
    };
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp); // only a second name for `keep`
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::find_duplicates;

    fn group(size: u64, paths: &[&str]) -> Group {
        Group {
            size,
            files: paths.iter().map(|p| FileEntry::new(p, size)).collect(),
        }
    }

    fn paths(entries: &[FileEntry]) -> Vec<PathBuf> {
        entries.iter().map(|f| f.path.clone()).collect()
    }

    #[test]
    fn keeps_the_shortest_path() {
        let plans = plan_links(&[group(
            10,
            &["d/backup/photos/IMG_1.jpg", "d/downloads/IMG_1 (1).jpg", "d/photos/IMG_1.jpg"],
        )]);
        assert_eq!(plans[0].keep.path, PathBuf::from("d/photos/IMG_1.jpg"));
        assert_eq!(
            paths(&plans[0].replace),
            vec![PathBuf::from("d/backup/photos/IMG_1.jpg"), PathBuf::from("d/downloads/IMG_1 (1).jpg")]
        );
        assert_eq!(plans[0].frees(), 20);
    }

    #[test]
    fn ties_go_to_the_first_alphabetically() {
        let plans = plan_links(&[group(5, &["d/b.txt", "d/a.txt"])]);
        assert_eq!(plans[0].keep.path, PathBuf::from("d/a.txt"));
        assert_eq!(paths(&plans[0].replace), vec![PathBuf::from("d/b.txt")]);
    }

    #[test]
    fn one_plan_per_group_in_order_and_totals() {
        let groups = vec![group(100, &["x/aa", "x/a"]), group(7, &["y/1", "y/22", "y/333"])];
        let plans = plan_links(&groups);
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].size, 100);
        assert_eq!(plans[1].keep.path, PathBuf::from("y/1"));
        // Every file is either kept or replaced, never both, never lost.
        for (p, g) in plans.iter().zip(&groups) {
            assert_eq!(p.replace.len() + 1, g.files.len());
            assert!(!p.replace.contains(&p.keep));
        }
        assert_eq!(total_frees(&plans), 100 + 14);
    }

    // --- applying, on throwaway folders --------------------------------------

    fn same_file(a: &Path, b: &Path) -> bool {
        get_file_id(a).unwrap() == get_file_id(b).unwrap()
    }

    fn leftover_temp_files(dir: &Path) -> Vec<PathBuf> {
        walkdir::WalkDir::new(dir)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".twins-"))
            .map(|e| e.into_path())
            .collect()
    }

    #[test]
    fn links_copies_frees_space_and_keeps_content() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        std::fs::create_dir(p("sub")).unwrap();
        let data: Vec<u8> = (0..50_000u32).map(|i| (i % 241) as u8).collect();
        for name in ["a.bin", "sub/a.bin", "sub/a (1).bin"] {
            std::fs::write(p(name), &data).unwrap();
        }

        let before = find_duplicates(dir.path());
        let plans = plan_links(&before.duplicates);
        let report = apply_links(&plans);

        assert_eq!(report.failures().count(), 0, "{:?}", report);
        assert_eq!(report.freed(), 2 * 50_000);
        assert_eq!(report.linked_names(), 2);
        assert!(same_file(&p("a.bin"), &p("sub/a.bin")));
        assert!(same_file(&p("a.bin"), &p("sub/a (1).bin")));
        for name in ["a.bin", "sub/a.bin", "sub/a (1).bin"] {
            assert_eq!(std::fs::read(p(name)).unwrap(), data, "{name} lost its content");
        }
        assert!(leftover_temp_files(dir.path()).is_empty());

        // A second run finds nothing left to free.
        let after = find_duplicates(dir.path());
        assert!(after.duplicates.is_empty());
        assert_eq!(after.already_linked.names, 2);
        assert_eq!(after.already_linked.bytes, 2 * 50_000);
    }

    #[test]
    fn a_copy_with_several_names_has_every_name_relinked() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        std::fs::write(p("a"), vec![7u8; 30_000]).unwrap();
        std::fs::write(p("copy"), vec![7u8; 30_000]).unwrap();
        std::fs::hard_link(p("copy"), p("copy-link")).unwrap();

        let plans = plan_links(&find_duplicates(dir.path()).duplicates);
        assert_eq!(plans[0].replaced_names().count(), 2);
        let report = apply_links(&plans);
        assert_eq!(report.failures().count(), 0);
        assert_eq!(report.freed(), 30_000, "freed once: copy and copy-link were one file");
        assert_eq!(report.linked_names(), 2);
        assert!(same_file(&p("a"), &p("copy")) && same_file(&p("a"), &p("copy-link")));
    }

    #[test]
    fn skips_a_copy_modified_since_the_scan() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        std::fs::write(p("a"), vec![3u8; 10_000]).unwrap();
        std::fs::write(p("b"), vec![3u8; 10_000]).unwrap();
        let plans = plan_links(&find_duplicates(dir.path()).duplicates);

        // Someone touches the copy between the scan and the linking.
        let f = std::fs::File::options().write(true).open(p("b")).unwrap();
        f.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        drop(f);

        let report = apply_links(&plans);
        let failures: Vec<_> = report.failures().collect();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].path, p("b"));
        assert!(failures[0].reason.contains("modified since the scan"), "{}", failures[0].reason);
        assert_eq!(report.freed(), 0);
        assert!(!same_file(&p("a"), &p("b")), "the changed copy must be left alone");
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_copy_is_left_intact_with_no_temp_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        std::fs::write(p("a"), vec![9u8; 10_000]).unwrap();
        std::fs::write(p("b"), vec![9u8; 10_000]).unwrap();
        let plans = plan_links(&find_duplicates(dir.path()).duplicates);

        // Another program has `b` open and won't share it: the rename must fail.
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(p("b")).unwrap();
        let report = apply_links(&plans);
        drop(lock);

        let failures: Vec<_> = report.failures().collect();
        assert_eq!(failures.len(), 1, "{report:?}");
        assert!(failures[0].reason.contains("could not be replaced"), "{}", failures[0].reason);
        assert_eq!(std::fs::read(p("b")).unwrap(), vec![9u8; 10_000]);
        assert!(!same_file(&p("a"), &p("b")));
        assert!(leftover_temp_files(dir.path()).is_empty(), "temporary link was not cleaned up");
    }
}
