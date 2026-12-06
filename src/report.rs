//! Turning results into text people can read: sizes, counts, and the
//! colour report. Everything is rendered with ANSI styles; the caller writes
//! it through `anstream`, which strips them when colour is off.

use crate::link::{Applied, ApplyReport, LinkPlan, plan_links, total_frees};
use crate::pipeline::{Group, Outcome, StageStats, total_wasted};
use crate::scan::FileEntry;
use anstyle::{AnsiColor, Color, Style};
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

/// Reads a size like `4096`, `64K`, `1.5M` or `2GiB`. Units are binary, like
/// the sizes Twins prints: K, KB and KiB all mean 1024 bytes; M = 1024 K; and
/// so on up to T. Case doesn't matter.
pub fn parse_size(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let (number, unit) = t.split_at(split);
    let value: f64 = number
        .parse()
        .map_err(|_| format!("'{text}' is not a size; try 4096, 64K, 1.5M or 2G"))?;
    let scale: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => 1 << 20,
        "g" | "gb" | "gib" => 1 << 30,
        "t" | "tb" | "tib" => 1 << 40,
        other => return Err(format!("unknown size unit '{other}'; use K, M, G or T")),
    };
    let bytes = value * scale as f64;
    if !bytes.is_finite() || bytes > u64::MAX as f64 {
        return Err(format!("'{text}' is too big"));
    }
    Ok(bytes.round() as u64)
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
const KEEP: Style = AnsiColor::Green.on_default();
const PREVIEW: Style = Style::new()
    .fg_color(Some(Color::Ansi(AnsiColor::Black)))
    .bg_color(Some(Color::Ansi(AnsiColor::Yellow)))
    .bold();
const DONE: Style = Style::new()
    .fg_color(Some(Color::Ansi(AnsiColor::Black)))
    .bg_color(Some(Color::Ansi(AnsiColor::Green)))
    .bold();
const FAILED: Style = Style::new()
    .fg_color(Some(Color::Ansi(AnsiColor::White)))
    .bg_color(Some(Color::Ansi(AnsiColor::Red)))
    .bold();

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
    styled_path_with(path, root, Style::new())
}

/// Like `styled_path`, with the file name in `name_style`. (Wrapping the
/// whole path in a style doesn't work: the dimmed folder part resets it.)
fn styled_path_with(path: &Path, root: &Path, name_style: Style) -> String {
    let Ok(rel) = path.strip_prefix(root) else {
        return paint(name_style, path.display());
    };
    let name = rel.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    // Rebuild the folder part from its components so separators are uniform
    // (on Windows a path may mix `/` and `\`).
    let dirs: Vec<String> = rel
        .parent()
        .map(|p| p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let name = paint(name_style, name);
    if dirs.is_empty() {
        name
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
            g.files.iter().flat_map(|f| entry_lines(f, root, Style::new())).collect(),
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

/// What hard-link mode, if any, the report is for.
#[derive(Debug, Clone, Copy, Default)]
pub enum LinkView<'a> {
    #[default]
    Off,
    /// Show what `--link` would do. Nothing has been changed.
    Preview,
    /// Show what `--link --yes` did.
    Applied(&'a ApplyReport),
}

/// What to show, beyond the facts in an `Outcome`.
#[derive(Debug, Clone, Copy, Default)]
pub struct View<'a> {
    /// Only the first N groups get a row; the rest are summed up.
    pub top: Option<usize>,
    pub link: LinkView<'a>,
}

/// "… and 30 more groups, wasting 3.6 MiB"
fn more_line(count: usize, verb: &str, bytes: u64) -> String {
    let noun = if count == 1 { "group" } else { "groups" };
    paint(DIM, format!("… and {} more {noun}, {verb} {}\n", group_thousands(count as u64), human_size(bytes)))
}

/// A file's lines in a table cell: its path, then any other names it already
/// has (existing hard links), marked as the same file.
fn entry_lines(e: &FileEntry, root: &Path, name_style: Style) -> Vec<String> {
    let mut lines = vec![styled_path_with(&e.path, root, name_style)];
    for alias in &e.also {
        lines.push(format!("{}{}{}", paint(DIM, "↳ "), styled_path(alias, root), paint(DIM, " (same file)")));
    }
    lines
}

/// The hard-link plan: per group, the file kept and the copies that become
/// links to it. `total` is what all plans free, shown or not. With `applied`
/// (one result per plan shown), the last column is what was actually freed.
pub fn link_table(plans: &[LinkPlan], total: u64, root: &Path, applied: Option<&[Applied]>) -> String {
    let (replace_header, frees_header) = match applied {
        None => ("Replace with a hard link to it", "Frees"),
        Some(_) => ("Replaced with a hard link to it", "Freed"),
    };
    let mut t = Table::new(
        &[
            ("#", Align::Right),
            ("Size", Align::Right),
            ("Keep", Align::Left),
            (replace_header, Align::Left),
            (frees_header, Align::Right),
        ],
        true,
    );
    for (i, p) in plans.iter().enumerate() {
        let last = match applied.map(|a| &a[i]) {
            Some(a) if !a.failures.is_empty() => {
                paint(BIG, format!("{} ✗", human_size(a.freed)))
            }
            Some(a) => paint(weight_style(weight(a.freed, total)), human_size(a.freed)),
            None => paint(weight_style(weight(p.frees(), total)), human_size(p.frees())),
        };
        t.add_row(vec![
            vec![paint(DIM, i + 1)],
            vec![human_size(p.size)],
            entry_lines(&p.keep, root, KEEP),
            p.replaced_names().map(|r| styled_path(r, root)).collect(),
            vec![last],
        ]);
    }
    t.render()
}

fn banner(style: Style, label: &str, text: &str) -> String {
    format!("{} {}\n", paint(style, format!(" {label} ")), paint(BOLD, text))
}

fn preview_banner(text: &str) -> String {
    banner(PREVIEW, "PREVIEW", text)
}

/// The whole report: scan summary, duplicates (or the hard-link plan), totals, funnel.
pub fn render_report(out: &Outcome, root: &Path, view: View) -> String {
    let scanned = out.stages.first().map_or(0, |s| s.files) as u64;
    let mut s = format!(
        "{} {} ({}) in {}\n",
        paint(BOLD, "Scanned"),
        plural(scanned, "file", "files"),
        human_size(out.scanned_bytes),
        root.display()
    );
    if out.min_size > 1 {
        s += &paint(
            DIM,
            format!(
                "Ignored {} smaller than {} (--min-size)\n",
                plural(out.ignored_small, "file", "files"),
                human_size(out.min_size)
            ),
        );
    }
    s += "\n";
    let shown = view.top.map_or(out.duplicates.len(), |n| n.min(out.duplicates.len()));
    let rest = &out.duplicates[shown..];
    let extra: u64 = out.duplicates.iter().map(|g| g.files.len() as u64 - 1).sum();
    let groups_text = plural(out.duplicates.len() as u64, "group", "groups");

    match view.link {
        _ if out.duplicates.is_empty() => {
            s += &format!("{}\n", paint(GOOD, "No duplicates found. Nothing left to free."));
            match view.link {
                LinkView::Preview => {
                    s += &format!("\n{}", preview_banner("Nothing to link. Nothing on disk has been changed."))
                }
                LinkView::Applied(_) => {
                    s += &format!("\n{}", banner(DONE, "DONE", "Nothing to link. Nothing on disk was changed."))
                }
                LinkView::Off => {}
            }
        }
        LinkView::Preview => {
            let plans = plan_links(&out.duplicates);
            let frees = total_frees(&plans);
            s += &preview_banner("Hard-link mode shows what it would do. Nothing on disk has been changed.");
            s += "\n";
            s += &link_table(&plans[..shown], frees, root, None);
            if !rest.is_empty() {
                s += &more_line(rest.len(), "freeing", total_frees(&plans[shown..]));
            }
            s += &format!(
                "\n{} {} by replacing {} with hard links, in {groups_text}\n",
                paint(BOLD, "Would free:"),
                paint(GOOD, human_size(frees)),
                plural(extra, "copy", "copies"),
            );
            s += &preview_banner("Nothing on disk has been changed. Add --yes to do it.");
        }
        LinkView::Applied(report) => {
            let plans = plan_links(&out.duplicates);
            let failures: Vec<_> = report.failures().collect();
            let linked = report.linked_names() as u64;
            if failures.is_empty() {
                s += &banner(DONE, "DONE", &format!("Replaced {} with hard links.", plural(linked, "copy", "copies")));
            } else {
                s += &banner(
                    FAILED,
                    "PARTLY DONE",
                    &format!(
                        "Replaced {} with hard links; {} could not be replaced and {} unchanged.",
                        plural(linked, "copy", "copies"),
                        failures.len(),
                        if failures.len() == 1 { "is" } else { "are" }
                    ),
                );
            }
            s += "\n";
            s += &link_table(&plans[..shown], total_frees(&plans), root, Some(&report.per_plan[..shown]));
            if !rest.is_empty() {
                let rest_freed = report.per_plan[shown..].iter().map(|a| a.freed).sum();
                s += &more_line(rest.len(), "freed", rest_freed);
            }
            s += &format!(
                "\n{} {} by replacing {} with hard links, in {groups_text}\n",
                paint(BOLD, "Freed:"),
                paint(GOOD, human_size(report.freed())),
                plural(linked, "copy", "copies"),
            );
            if !failures.is_empty() {
                s += &format!("\n{}\n", paint(BIG, "Not replaced (left exactly as they were):"));
                for f in failures {
                    s += &format!("  {} {}\n", styled_path(&f.path, root), paint(MEDIUM, &f.reason));
                }
            }
        }
        LinkView::Off => {
            let wasted = total_wasted(&out.duplicates);
            s += &duplicates_table(&out.duplicates[..shown], wasted, root);
            if !rest.is_empty() {
                s += &more_line(rest.len(), "wasting", total_wasted(rest));
            }
            s += &format!(
                "\n{} {} in {} ({})\n",
                paint(BOLD, "Wasted space:"),
                paint(BIG, human_size(wasted)),
                plural(out.duplicates.len() as u64, "duplicate group", "duplicate groups"),
                plural(extra, "extra copy", "extra copies"),
            );
        }
    }

    let linked = out.already_linked;
    if linked.names > 0 {
        let (who, verb) = if linked.names == 1 { ("name", "shares its") } else { ("names", "share their") };
        s += &paint(
            DIM,
            format!(
                "Already hard-linked: {} {who} {verb} data with another file ({} not counted as waste)\n",
                group_thousands(linked.names as u64),
                human_size(linked.bytes),
            ),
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
    use std::time::Duration;

    fn plain(s: &str) -> String {
        anstream::adapter::strip_str(s).to_string()
    }

    fn group(size: u64, paths: &[&str]) -> Group {
        Group {
            size,
            files: paths.iter().map(|p| FileEntry::new(p, size)).collect(),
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
    fn sizes_are_parsed() {
        assert_eq!(parse_size("4096"), Ok(4096));
        assert_eq!(parse_size("64K"), Ok(64 * 1024));
        assert_eq!(parse_size("64kb"), Ok(64 * 1024));
        assert_eq!(parse_size("1.5M"), Ok(1536 * 1024));
        assert_eq!(parse_size("2 GiB"), Ok(2 << 30));
        assert_eq!(parse_size("1t"), Ok(1 << 40));
        assert_eq!(parse_size("0"), Ok(0));
        assert!(parse_size("").is_err());
        assert!(parse_size("big").is_err());
        assert!(parse_size("10X").unwrap_err().contains("unknown size unit"));
        assert!(parse_size("-5").is_err());
    }

    #[test]
    fn report_mentions_min_size() {
        let mut out = Outcome {
            threads: 1,
            scanned_bytes: 0,
            scan_errors: 0,
            unreadable: 0,
            stages: vec![],
            duplicates: vec![],
            full_read_without_partial: 0,
            already_linked: Default::default(),
            min_size: 0,
            ignored_small: 0,
        };
        assert!(!plain(&render_report(&out, Path::new(""), View::default())).contains("Ignored"));
        out.min_size = 64 * 1024;
        out.ignored_small = 1;
        let text = plain(&render_report(&out, Path::new(""), View::default()));
        assert!(text.contains("Ignored 1 file smaller than 64.0 KiB (--min-size)"), "{text}");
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
            already_linked: Default::default(),
            min_size: 0,
            ignored_small: 0,
        };
        let text = plain(&render_report(&out, Path::new(""), View::default()));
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
            already_linked: Default::default(),
            min_size: 0,
            ignored_small: 0,
        };
        let text = plain(&render_report(&out, Path::new(""), View::default()));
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
            already_linked: Default::default(),
            min_size: 0,
            ignored_small: 0,
        };
        let text = plain(&render_report(&out, Path::new(""), View { top: Some(1), ..View::default() }));
        assert!(text.contains("big1"));
        assert!(!text.contains("mid1") && !text.contains("small1"));
        assert!(text.contains("60.0%"), "share is of all waste, not just the rows shown");
        assert!(text.contains("… and 2 more groups, wasting 400 B"), "{text}");
        assert!(text.contains("Wasted space: 1000 B in 3 duplicate groups"));

        let one_more = plain(&render_report(&out, Path::new(""), View { top: Some(2), ..View::default() }));
        assert!(one_more.contains("… and 1 more group, wasting 100 B"));
        let all = plain(&render_report(&out, Path::new(""), View { top: Some(10), ..View::default() }));
        assert!(!all.contains("more group"));
    }

    #[test]
    fn link_preview_says_nothing_changed_and_shows_the_plan() {
        let out = Outcome {
            threads: 1,
            scanned_bytes: 0,
            scan_errors: 0,
            unreadable: 0,
            stages: vec![],
            duplicates: vec![
                group(600, &["r/backup/big.bin", "r/big.bin"]),
                group(100, &["r/x/s.txt", "r/s.txt", "r/old/x/s.txt"]),
            ],
            full_read_without_partial: 0,
            already_linked: Default::default(),
            min_size: 0,
            ignored_small: 0,
        };
        let view = View { link: LinkView::Preview, ..View::default() };
        let text = plain(&render_report(&out, Path::new("r"), view));
        assert!(text.starts_with("Scanned"));
        assert_eq!(text.matches("PREVIEW").count(), 2, "banner at the top and at the end:\n{text}");
        assert!(text.contains("Nothing on disk has been changed."));
        assert!(text.contains("Keep") && text.contains("Replace with a hard link to it"));
        assert!(text.contains("Would free: 800 B by replacing 3 copies with hard links, in 2 groups"), "{text}");
        assert!(!text.contains("Wasted space"));
        // the kept file's name is green, not cancelled by the dimmed folder part
        let coloured = render_report(&out, Path::new("r"), view);
        assert!(coloured.contains(&paint(KEEP, "big.bin")), "{coloured}");
        // the kept file is on the same line as its group's first replaced copy
        let row = text.lines().find(|l| l.contains("big.bin") && l.contains("backup")).unwrap();
        assert!(row.contains("│ big.bin"), "{row}");

        let top = plain(&render_report(&out, Path::new("r"), View { top: Some(1), link: LinkView::Preview }));
        assert!(top.contains("… and 1 more group, freeing 200 B"), "{top}");
    }
}
