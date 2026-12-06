//! Turning results into text people can read: sizes, counts, and the
//! colour report. Everything is rendered with ANSI styles; the caller writes
//! it through `anstream`, which strips them when colour is off.

use crate::pipeline::{Group, Outcome, StageStats, total_wasted};
use anstyle::{AnsiColor, Style};
use std::path::{MAIN_SEPARATOR, Path};
use unicode_width::UnicodeWidthStr;

// --- Plain formatting -------------------------------------------------------

/// Formats a byte count with binary units: `512 B`, `1.5 KiB`, `58.3 MiB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Formats a count with thousands separators: `1234567` -> `1,234,567`.
pub fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A count with its noun: `1 group`, `35 groups`, `1,204 files`.
pub fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", group_thousands(n), if n == 1 { one } else { many })
}

/// Formats a duration for people: `0.42 ms`, `318 ms`, `2.41 s`.
pub fn human_duration(d: std::time::Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 10.0 {
        format!("{ms:.2} ms")
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

// --- Styles -----------------------------------------------------------------

const BORDER: Style = AnsiColor::BrightBlack.on_default();
const DIM: Style = AnsiColor::BrightBlack.on_default();
const HEADER: Style = AnsiColor::Cyan.on_default().bold();
const BOLD: Style = Style::new().bold();
const BIG: Style = AnsiColor::BrightRed.on_default().bold();
const MEDIUM: Style = AnsiColor::Yellow.on_default();
const GOOD: Style = AnsiColor::Green.on_default().bold();

fn paint(style: Style, text: impl std::fmt::Display) -> String {
    format!("{style}{text}{style:#}")
}

/// How much of the total waste one group accounts for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// 10% or more of all wasted space.
    Big,
    /// 1% to 10%.
    Medium,
    Small,
}

pub fn weight(wasted: u64, total: u64) -> Weight {
    if total == 0 {
        return Weight::Small;
    }
    let share = wasted as f64 / total as f64;
    if share >= 0.10 {
        Weight::Big
    } else if share >= 0.01 {
        Weight::Medium
    } else {
        Weight::Small
    }
}

/// A group's share of all wasted space: `49.0%`, or `<0.1%` for slivers.
pub fn share_text(wasted: u64, total: u64) -> String {
    let pct = if total == 0 { 0.0 } else { wasted as f64 * 100.0 / total as f64 };
    if pct > 0.0 && pct < 0.05 {
        "<0.1%".to_string()
    } else {
        format!("{pct:.1}%")
    }
}

fn weight_style(w: Weight) -> Style {
    match w {
        Weight::Big => BIG,
        Weight::Medium => MEDIUM,
        Weight::Small => Style::new(),
    }
}

// --- Table ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// A table of styled text. Each cell can hold several lines.
pub struct Table {
    headers: Vec<&'static str>,
    aligns: Vec<Align>,
    rows: Vec<Vec<Vec<String>>>,
    /// Draw a rule between rows (useful when rows span several lines).
    row_rules: bool,
}

/// Width on screen, ignoring colour codes.
fn visible_width(s: &str) -> usize {
    anstream::adapter::strip_str(s).to_string().width()
}

fn pad(s: &str, width: usize, align: Align) -> String {
    let gap = " ".repeat(width.saturating_sub(visible_width(s)));
    match align {
        Align::Left => format!("{s}{gap}"),
        Align::Right => format!("{gap}{s}"),
    }
}

impl Table {
    pub fn new(columns: &[(&'static str, Align)], row_rules: bool) -> Self {
        Table {
            headers: columns.iter().map(|c| c.0).collect(),
            aligns: columns.iter().map(|c| c.1).collect(),
            rows: Vec::new(),
            row_rules,
        }
    }

    pub fn add_row(&mut self, cells: Vec<Vec<String>>) {
        assert_eq!(cells.len(), self.headers.len(), "row has the wrong number of cells");
        self.rows.push(cells);
    }

    pub fn render(&self) -> String {
        let cols = self.headers.len();
        let mut widths: Vec<usize> = self.headers.iter().map(|h| h.width()).collect();
        for row in &self.rows {
            for (c, cell) in row.iter().enumerate() {
                for line in cell {
                    widths[c] = widths[c].max(visible_width(line));
                }
            }
        }

        let rule = |left: &str, mid: &str, right: &str| {
            let parts: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
            paint(BORDER, format!("{left}{}{right}", parts.join(mid))) + "\n"
        };
        let bar = paint(BORDER, "│");
        let line = |cells: Vec<String>| {
            let mut s = bar.clone();
            for (c, text) in cells.iter().enumerate() {
                s += &format!(" {} {bar}", pad(text, widths[c], self.aligns[c]));
            }
            s + "\n"
        };

        let mut out = rule("╭", "┬", "╮");
        out += &line(self.headers.iter().map(|h| paint(HEADER, h)).collect());
        out += &rule("├", "┼", "┤");
        for (r, row) in self.rows.iter().enumerate() {
            if r > 0 && self.row_rules {
                out += &rule("├", "┼", "┤");
            }
            let height = row.iter().map(Vec::len).max().unwrap_or(1).max(1);
            for i in 0..height {
                out += &line((0..cols).map(|c| row[c].get(i).cloned().unwrap_or_default()).collect());
            }
        }
        out + &rule("╰", "┴", "╯")
    }
}

// --- The report -------------------------------------------------------------

/// A path relative to the scanned folder, with the folder part dimmed so the
/// file name stands out.
fn styled_path(path: &Path, root: &Path) -> String {
    let Ok(rel) = path.strip_prefix(root) else {
        return path.display().to_string();
    };
    let name = rel.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    // Rebuild the folder part from its components so separators are uniform
    // (on Windows a path may mix `/` and `\`).
    let dirs: Vec<String> = rel
        .parent()
        .map(|p| p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    if dirs.is_empty() {
        name.into_owned()
    } else {
        let sep = MAIN_SEPARATOR.to_string();
        paint(DIM, format!("{}{sep}", dirs.join(&sep))) + &name
    }
}

/// One row per duplicate group, in the order given (biggest waste first).
/// `total` is all wasted space, which may cover more groups than are shown;
/// shares and colours are measured against it.
pub fn duplicates_table(groups: &[Group], total: u64, root: &Path) -> String {
    let mut t = Table::new(
        &[
            ("#", Align::Right),
            ("Size", Align::Right),
            ("Copies", Align::Right),
            ("Wasted", Align::Right),
            ("Share", Align::Right),
            ("Files", Align::Left),
        ],
        true,
    );
    for (i, g) in groups.iter().enumerate() {
        let style = weight_style(weight(g.wasted(), total));
        let share = share_text(g.wasted(), total);
        t.add_row(vec![
            vec![paint(DIM, i + 1)],
            vec![human_size(g.size)],
            vec![g.files.len().to_string()],
            vec![paint(style, human_size(g.wasted()))],
            vec![paint(style, share)],
            g.files.iter().map(|f| styled_path(&f.path, root)).collect(),
        ]);
    }
    t.render()
}

/// The funnel: what each stage left, what it read and how long it took.
pub fn funnel_table(stages: &[StageStats]) -> String {
    let mut t = Table::new(
        &[
            ("Stage", Align::Left),
            ("Files", Align::Right),
            ("Groups", Align::Right),
            ("Content read", Align::Right),
            ("Time", Align::Right),
        ],
        false,
    );
    for s in stages {
        t.add_row(vec![
            vec![s.name.to_string()],
            vec![group_thousands(s.files as u64)],
            vec![s.groups.map_or(paint(DIM, "-"), |g| group_thousands(g as u64))],
            vec![if s.bytes_read == 0 { paint(DIM, "0 B") } else { human_size(s.bytes_read) }],
            vec![human_duration(s.elapsed)],
        ]);
    }
    t.render()
}

/// The whole report: scan summary, duplicates, total waste, funnel.
/// With `top`, only the first `top` groups get a row; the rest are summed up.
pub fn render_report(out: &Outcome, root: &Path, top: Option<usize>) -> String {
    let scanned = out.stages.first().map_or(0, |s| s.files) as u64;
    let mut s = format!(
        "{} {} ({}) in {}\n\n",
        paint(BOLD, "Scanned"),
        plural(scanned, "file", "files"),
        human_size(out.scanned_bytes),
        root.display()
    );

    let wasted = total_wasted(&out.duplicates);
    if out.duplicates.is_empty() {
        s += &format!("{}\n", paint(GOOD, "No duplicates found."));
    } else {
        let extra: u64 = out.duplicates.iter().map(|g| g.files.len() as u64 - 1).sum();
        let shown = top.map_or(out.duplicates.len(), |n| n.min(out.duplicates.len()));
        s += &duplicates_table(&out.duplicates[..shown], wasted, root);
        let rest = &out.duplicates[shown..];
        if !rest.is_empty() {
            s += &paint(
                DIM,
                format!(
                    "… and {} more {}, wasting {}
",
                    group_thousands(rest.len() as u64),
                    if rest.len() == 1 { "group" } else { "groups" },
                    human_size(total_wasted(rest))
                ),
            );
        }
        s += &format!(
            "\n{} {} in {} ({})\n",
            paint(BOLD, "Wasted space:"),
            paint(BIG, human_size(wasted)),
            plural(out.duplicates.len() as u64, "duplicate group", "duplicate groups"),
            plural(extra, "extra copy", "extra copies"),
        );
    }

    s += "\n";
    s += &funnel_table(&out.stages);
    let full_read = out.stages.last().map_or(0, |st| st.bytes_read);
    let saved = out.full_read_without_partial.saturating_sub(full_read);
    s += &paint(DIM, format!("Hashed on {}", plural(out.threads as u64, "thread", "threads")));
    // Only worth saying when some file was big enough to need a full read.
    if out.full_read_without_partial > 0 {
        s += &format!(
            " · partial hash saved {} of reading (full hash read {} instead of {})",
            paint(GOOD, human_size(saved)),
            human_size(full_read),
            human_size(out.full_read_without_partial),
        );
    }
    s + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::FileEntry;
    use std::path::PathBuf;
    use std::time::Duration;

    fn plain(s: &str) -> String {
        anstream::adapter::strip_str(s).to_string()
    }

    fn group(size: u64, paths: &[&str]) -> Group {
        Group {
            size,
            files: paths.iter().map(|p| FileEntry { path: PathBuf::from(p), size }).collect(),
        }
    }

    #[test]
    fn durations() {
        assert_eq!(human_duration(Duration::from_micros(420)), "0.42 ms");
        assert_eq!(human_duration(Duration::from_millis(318)), "318 ms");
        assert_eq!(human_duration(Duration::from_millis(2410)), "2.41 s");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KiB");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(human_size(3 * 1024u64.pow(3)), "3.0 GiB");
    }

    #[test]
    fn thousands() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1000), "1,000");
        assert_eq!(group_thousands(1234567), "1,234,567");
    }

    #[test]
    fn plurals() {
        assert_eq!(plural(0, "group", "groups"), "0 groups");
        assert_eq!(plural(1, "group", "groups"), "1 group");
        assert_eq!(plural(2, "extra copy", "extra copies"), "2 extra copies");
        assert_eq!(plural(1500, "file", "files"), "1,500 files");
    }

    #[test]
    fn shares() {
        assert_eq!(share_text(49, 100), "49.0%");
        assert_eq!(share_text(1, 1000), "0.1%");
        assert_eq!(share_text(1, 100_000), "<0.1%");
        assert_eq!(share_text(0, 100), "0.0%");
        assert_eq!(share_text(0, 0), "0.0%");
    }

    #[test]
    fn weights() {
        assert_eq!(weight(10, 100), Weight::Big);
        assert_eq!(weight(9, 100), Weight::Medium);
        assert_eq!(weight(1, 100), Weight::Medium);
        assert_eq!(weight(9, 1000), Weight::Small);
        assert_eq!(weight(0, 0), Weight::Small);
    }

    #[test]
    fn table_lines_line_up() {
        let groups = vec![
            group(150, &["root/a/big.bin", "root/backup/a/big.bin", "root/x.bin"]),
            group(5, &["root/ünïcode/naïve.txt", "root/n.txt"]),
        ];
        let text = plain(&duplicates_table(&groups, total_wasted(&groups), Path::new("root")));
        let widths: Vec<usize> = text.lines().map(|l| l.width()).collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "ragged table:\n{text}");
        // a row per group, numbered, with every path shown relative to the root
        assert!(text.contains("│ 1 │"));
        assert!(text.contains("│ 2 │"));
        let sep = MAIN_SEPARATOR;
        assert!(text.contains(&format!("backup{sep}a{sep}big.bin")));
        assert!(text.contains("naïve.txt"));
        assert!(text.contains("300 B")); // 2 extra copies of 150 bytes
        assert!(text.contains("98.4%")); // 300 of 305 bytes wasted
    }

    #[test]
    fn big_wins_are_coloured() {
        let groups = vec![group(1000, &["a", "b"]), group(1, &["c", "d"])];
        let text = duplicates_table(&groups, total_wasted(&groups), Path::new(""));
        assert!(text.contains(&paint(BIG, "1000 B")));
        assert!(plain(&text).contains("1 B"));
        assert!(!text.contains(&paint(BIG, "1 B")));
        assert!(!text.contains(&paint(MEDIUM, "1 B")));
    }

    #[test]
    fn report_with_one_group_says_one() {
        let out = Outcome {
            threads: 1,
            scanned_bytes: 300,
            scan_errors: 0,
            unreadable: 0,
            stages: vec![StageStats {
                name: "Scan",
                files: 3,
                groups: None,
                bytes_read: 0,
                elapsed: Duration::ZERO,
            }],
            duplicates: vec![group(100, &["a", "b"])],
            full_read_without_partial: 0,
        };
        let text = plain(&render_report(&out, Path::new(""), None));
        assert!(text.contains("in 1 duplicate group (1 extra copy)"), "{text}");
        assert!(text.contains("Hashed on 1 thread\n"), "{text}");
        assert!(!text.contains("partial hash saved"), "nothing was big enough to read in full");
        assert!(!text.contains("1 groups"));
    }

    #[test]
    fn report_without_duplicates() {
        let out = Outcome {
            threads: 4,
            scanned_bytes: 10,
            scan_errors: 0,
            unreadable: 0,
            stages: vec![],
            duplicates: vec![],
            full_read_without_partial: 0,
        };
        let text = plain(&render_report(&out, Path::new(""), None));
        assert!(text.contains("No duplicates found."));
        assert!(!text.contains("Wasted space"));
    }

    #[test]
    fn top_shows_the_biggest_and_sums_the_rest() {
        let out = Outcome {
            threads: 2,
            scanned_bytes: 0,
            scan_errors: 0,
            unreadable: 0,
            stages: vec![],
            duplicates: vec![
                group(600, &["big1", "big2"]),
                group(300, &["mid1", "mid2"]),
                group(100, &["small1", "small2"]),
            ],
            full_read_without_partial: 0,
        };
        let text = plain(&render_report(&out, Path::new(""), Some(1)));
        assert!(text.contains("big1"));
        assert!(!text.contains("mid1") && !text.contains("small1"));
        assert!(text.contains("60.0%"), "share is of all waste, not just the rows shown");
        assert!(text.contains("… and 2 more groups, wasting 400 B"), "{text}");
        assert!(text.contains("Wasted space: 1000 B in 3 duplicate groups"));

        let one_more = plain(&render_report(&out, Path::new(""), Some(2)));
        assert!(one_more.contains("… and 1 more group, wasting 100 B"));
        let all = plain(&render_report(&out, Path::new(""), Some(10)));
        assert!(!all.contains("more group"));
    }
}
