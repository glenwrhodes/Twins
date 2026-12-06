//! The `--json` report: the same facts as the table, for other tools.
//! Sizes are in bytes, times in milliseconds, paths as found by the scan.

use crate::link::{LinkPlan, plan_links, total_frees};
use crate::pipeline::{Group, Outcome, total_wasted};
use crate::report::View;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
struct Report {
    twins_version: &'static str,
    root: String,
    threads: usize,
    scanned: Scanned,
    totals: Totals,
    /// Biggest waste first. With `--top`, only the first N.
    groups: Vec<JsonGroup>,
    /// Groups left out by `--top` (zero without it).
    omitted: Omitted,
    stages: Vec<Stage>,
    full_read_without_partial_bytes: u64,
    skipped: Skipped,
    /// Only with `--link`.
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<LinkSummary>,
}

#[derive(Serialize)]
struct LinkSummary {
    /// "preview": nothing on disk was changed.
    mode: &'static str,
    applied: bool,
    frees_bytes: u64,
    replaced_files: usize,
}

#[derive(Serialize)]
struct JsonLink {
    keep: String,
    replace: Vec<String>,
    frees_bytes: u64,
}

#[derive(Serialize)]
struct Scanned {
    files: usize,
    bytes: u64,
}

#[derive(Serialize)]
struct Totals {
    duplicate_groups: usize,
    duplicate_files: usize,
    extra_copies: usize,
    wasted_bytes: u64,
}

#[derive(Serialize)]
struct JsonGroup {
    size_bytes: u64,
    copies: usize,
    wasted_bytes: u64,
    files: Vec<String>,
    /// Only with `--link`: which file is kept and which become links to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<JsonLink>,
}

#[derive(Serialize)]
struct Omitted {
    groups: usize,
    wasted_bytes: u64,
}

#[derive(Serialize)]
struct Stage {
    name: &'static str,
    files: usize,
    /// `null` for the scan, which doesn't group anything.
    groups: Option<usize>,
    bytes_read: u64,
    elapsed_ms: f64,
}

#[derive(Serialize)]
struct Skipped {
    folder_entries: u64,
    unreadable_files: u64,
}

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn json_group(g: &Group, plan: Option<&LinkPlan>) -> JsonGroup {
    JsonGroup {
        size_bytes: g.size,
        copies: g.files.len(),
        wasted_bytes: g.wasted(),
        files: g.files.iter().map(|f| path_text(&f.path)).collect(),
        link: plan.map(|p| JsonLink {
            keep: path_text(&p.keep),
            replace: p.replace.iter().map(|r| path_text(r)).collect(),
            frees_bytes: p.frees(),
        }),
    }
}

/// Renders the outcome as pretty-printed JSON (no colour, no other text).
pub fn render_json(out: &Outcome, root: &Path, view: View) -> String {
    let plans = view.link_preview.then(|| plan_links(&out.duplicates));
    let shown = view.top.map_or(out.duplicates.len(), |n| n.min(out.duplicates.len()));
    let rest = &out.duplicates[shown..];
    let report = Report {
        twins_version: env!("CARGO_PKG_VERSION"),
        root: root.to_string_lossy().into_owned(),
        threads: out.threads,
        scanned: Scanned {
            files: out.stages.first().map_or(0, |s| s.files),
            bytes: out.scanned_bytes,
        },
        totals: Totals {
            duplicate_groups: out.duplicates.len(),
            duplicate_files: out.duplicates.iter().map(|g| g.files.len()).sum(),
            extra_copies: out.duplicates.iter().map(|g| g.files.len() - 1).sum(),
            wasted_bytes: total_wasted(&out.duplicates),
        },
        groups: out.duplicates[..shown]
            .iter()
            .enumerate()
            .map(|(i, g)| json_group(g, plans.as_ref().map(|p| &p[i])))
            .collect(),
        omitted: Omitted {
            groups: rest.len(),
            wasted_bytes: total_wasted(rest),
        },
        stages: out
            .stages
            .iter()
            .map(|s| Stage {
                name: s.name,
                files: s.files,
                groups: s.groups,
                bytes_read: s.bytes_read,
                elapsed_ms: (s.elapsed.as_secs_f64() * 1_000_000.0).round() / 1000.0,
            })
            .collect(),
        full_read_without_partial_bytes: out.full_read_without_partial,
        skipped: Skipped {
            folder_entries: out.scan_errors,
            unreadable_files: out.unreadable,
        },
        link: plans.as_ref().map(|p| LinkSummary {
            mode: "preview",
            applied: false,
            frees_bytes: total_frees(p),
            replaced_files: p.iter().map(|lp| lp.replace.len()).sum(),
        }),
    };
    let json = serde_json::to_string_pretty(&report).expect("the report is always serialisable");
    ascii_only(&json) + "\n"
}

/// Escapes every non-ASCII character as `\uXXXX`. Outside strings, JSON from
/// serde is plain ASCII, so this only touches string contents, where an escape
/// means exactly the same thing. Pure ASCII survives any console code page,
/// so a name like `café` can't be garbled on its way through a Windows pipe.
fn ascii_only(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::StageStats;
    use crate::scan::FileEntry;
    use serde_json::Value;
    use std::path::PathBuf;
    use std::time::Duration;

    fn group(size: u64, paths: &[&str]) -> Group {
        Group {
            size,
            files: paths.iter().map(|p| FileEntry { path: PathBuf::from(p), size }).collect(),
        }
    }

    fn outcome() -> Outcome {
        Outcome {
            threads: 4,
            scanned_bytes: 5_000,
            scan_errors: 1,
            unreadable: 0,
            stages: vec![
                StageStats { name: "Scan", files: 9, groups: None, bytes_read: 0, elapsed: Duration::from_micros(1500) },
                StageStats { name: "Same full hash", files: 7, groups: Some(3), bytes_read: 4_200, elapsed: Duration::from_millis(2) },
            ],
            duplicates: vec![
                group(600, &["dir/a", "dir/b", "dir/café"]),
                group(300, &["dir/c", "dir/d"]),
                group(100, &["dir/e", "dir/f"]),
            ],
            full_read_without_partial: 9_000,
        }
    }

    #[test]
    fn reads_back_with_everything() {
        let v: Value = serde_json::from_str(&render_json(&outcome(), Path::new("dir"), View::default())).unwrap();
        assert_eq!(v["root"], "dir");
        assert_eq!(v["threads"], 4);
        assert_eq!(v["scanned"]["files"], 9);
        assert_eq!(v["totals"]["duplicate_groups"], 3);
        assert_eq!(v["totals"]["duplicate_files"], 7);
        assert_eq!(v["totals"]["extra_copies"], 4);
        assert_eq!(v["totals"]["wasted_bytes"], 1200 + 300 + 100);
        assert_eq!(v["groups"].as_array().unwrap().len(), 3);
        assert_eq!(v["groups"][0]["copies"], 3);
        assert_eq!(v["groups"][0]["wasted_bytes"], 1200);
        assert_eq!(v["groups"][0]["files"][2], "dir/café");
        assert_eq!(v["omitted"]["groups"], 0);
        assert_eq!(v["stages"][0]["groups"], Value::Null);
        assert_eq!(v["stages"][0]["elapsed_ms"], 1.5);
        assert_eq!(v["stages"][1]["bytes_read"], 4200);
        assert_eq!(v["full_read_without_partial_bytes"], 9000);
        assert_eq!(v["skipped"]["folder_entries"], 1);
    }

    #[test]
    fn top_keeps_totals_and_counts_the_rest() {
        let v: Value = serde_json::from_str(&render_json(&outcome(), Path::new("dir"), View { top: Some(1), ..View::default() })).unwrap();
        assert_eq!(v["groups"].as_array().unwrap().len(), 1);
        assert_eq!(v["totals"]["duplicate_groups"], 3);
        assert_eq!(v["totals"]["wasted_bytes"], 1600);
        assert_eq!(v["omitted"]["groups"], 2);
        assert_eq!(v["omitted"]["wasted_bytes"], 400);
    }

    #[test]
    fn output_is_pure_ascii_and_reads_back_the_same() {
        let text = render_json(&outcome(), Path::new("dir"), View::default());
        assert!(text.is_ascii());
        assert!(text.contains(r"caf\u00e9"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["groups"][0]["files"][2], "dir/café");
        // Characters outside the BMP become surrogate pairs.
        assert_eq!(ascii_only("\"😀\""), r#""\ud83d\ude00""#);
        assert_eq!(serde_json::from_str::<String>(&ascii_only("\"日本😀\"")).unwrap(), "日本😀");
    }

    #[test]
    fn no_colour_codes() {
        assert!(!render_json(&outcome(), Path::new("dir"), View::default()).contains('\x1b'));
    }

    #[test]
    fn link_fields_only_with_link() {
        let plain: Value = serde_json::from_str(&render_json(&outcome(), Path::new("dir"), View::default())).unwrap();
        assert!(plain.get("link").is_none());
        assert!(plain["groups"][0].get("link").is_none());

        let view = View { link_preview: true, top: Some(2) };
        let v: Value = serde_json::from_str(&render_json(&outcome(), Path::new("dir"), view)).unwrap();
        assert_eq!(v["link"]["mode"], "preview");
        assert_eq!(v["link"]["applied"], false);
        assert_eq!(v["link"]["frees_bytes"], 1600); // all groups, not just the 2 shown
        assert_eq!(v["link"]["replaced_files"], 4);
        assert_eq!(v["groups"][0]["link"]["keep"], "dir/a");
        assert_eq!(v["groups"][0]["link"]["replace"][1], "dir/café");
        assert_eq!(v["groups"][0]["link"]["frees_bytes"], 1200);
        assert_eq!(v["groups"].as_array().unwrap().len(), 2);
    }
}
