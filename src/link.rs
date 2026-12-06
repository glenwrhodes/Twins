//! Hard-link mode: for each duplicate group, keep one file and replace the
//! other copies with hard links to it, so the data is stored once.
//!
//! This module only *plans*. Nothing here touches the disk.

use crate::pipeline::Group;
use std::path::PathBuf;

/// What hard-link mode would do with one duplicate group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkPlan {
    pub size: u64,
    /// The file that stays as it is.
    pub keep: PathBuf,
    /// Copies that would become hard links to `keep`.
    pub replace: Vec<PathBuf>,
}

impl LinkPlan {
    /// Space freed once every copy in `replace` shares `keep`'s data.
    pub fn frees(&self) -> u64 {
        self.size * self.replace.len() as u64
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
                keep: g.files[k].path.clone(),
                replace: g
                    .files
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != k)
                    .map(|(_, f)| f.path.clone())
                    .collect(),
            }
        })
        .collect()
}

/// Total space the plans would free.
pub fn total_frees(plans: &[LinkPlan]) -> u64 {
    plans.iter().map(LinkPlan::frees).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::FileEntry;

    fn group(size: u64, paths: &[&str]) -> Group {
        Group {
            size,
            files: paths.iter().map(|p| FileEntry { path: PathBuf::from(p), size }).collect(),
        }
    }

    #[test]
    fn keeps_the_shortest_path() {
        let plans = plan_links(&[group(
            10,
            &["d/backup/photos/IMG_1.jpg", "d/downloads/IMG_1 (1).jpg", "d/photos/IMG_1.jpg"],
        )]);
        assert_eq!(plans[0].keep, PathBuf::from("d/photos/IMG_1.jpg"));
        assert_eq!(
            plans[0].replace,
            vec![PathBuf::from("d/backup/photos/IMG_1.jpg"), PathBuf::from("d/downloads/IMG_1 (1).jpg")]
        );
        assert_eq!(plans[0].frees(), 20);
    }

    #[test]
    fn ties_go_to_the_first_alphabetically() {
        let plans = plan_links(&[group(5, &["d/b.txt", "d/a.txt"])]);
        assert_eq!(plans[0].keep, PathBuf::from("d/a.txt"));
        assert_eq!(plans[0].replace, vec![PathBuf::from("d/b.txt")]);
    }

    #[test]
    fn one_plan_per_group_in_order_and_totals() {
        let groups = vec![group(100, &["x/aa", "x/a"]), group(7, &["y/1", "y/22", "y/333"])];
        let plans = plan_links(&groups);
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].size, 100);
        assert_eq!(plans[1].keep, PathBuf::from("y/1"));
        // Every file is either kept or replaced, never both, never lost.
        for (p, g) in plans.iter().zip(&groups) {
            assert_eq!(p.replace.len() + 1, g.files.len());
            assert!(!p.replace.contains(&p.keep));
        }
        assert_eq!(total_frees(&plans), 100 + 14);
    }
}
