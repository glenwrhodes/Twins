use clap::Parser;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use twins::pipeline::{
    Group, file_count, group_by_size, split_by_full_hash, split_by_partial_hash, total_wasted,
};
use twins::report::{group_thousands, human_size};
use twins::scan::scan;

/// Find duplicate files and report the space they waste.
#[derive(Parser)]
#[command(name = "twins", version)]
struct Cli {
    /// Folder to scan
    dir: PathBuf,
}

fn print_groups(groups: &[Group], root: &Path) {
    for g in groups {
        println!();
        println!(
            "{} ({} bytes), {} copies, wasting {}",
            human_size(g.size),
            group_thousands(g.size),
            g.files.len(),
            human_size(g.wasted())
        );
        for f in &g.files {
            let shown = f.path.strip_prefix(root).unwrap_or(&f.path);
            println!("    {}", shown.display());
        }
    }
}

fn funnel_line(label: &str, groups: &[Group], scanned: usize) {
    println!(
        "{label:<20}{:>5} of {} files still in the running ({} groups)",
        group_thousands(file_count(groups) as u64),
        group_thousands(scanned as u64),
        group_thousands(groups.len() as u64)
    );
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if !cli.dir.is_dir() {
        eprintln!("twins: not a folder: {}", cli.dir.display());
        return ExitCode::from(2);
    }

    let result = scan(&cli.dir);
    let scanned = result.files.len();
    println!(
        "{} files, {} in {}",
        group_thousands(scanned as u64),
        human_size(result.total_size()),
        cli.dir.display()
    );
    if result.errors > 0 {
        eprintln!("twins: {} entries could not be read", result.errors);
    }

    let by_size = group_by_size(result.files);
    let partial = split_by_partial_hash(by_size.clone());
    let full = split_by_full_hash(partial.groups.clone());
    let unreadable = partial.unreadable + full.unreadable;
    if unreadable > 0 {
        eprintln!("twins: {unreadable} files could not be read and were skipped");
    }

    print_groups(&full.groups, &cli.dir);

    println!();
    funnel_line("After size check:", &by_size, scanned);
    funnel_line("After partial hash:", &partial.groups, scanned);
    funnel_line("After full hash:", &full.groups, scanned);
    println!();
    println!(
        "Wasted space: {} ({} bytes) in {} duplicate groups",
        human_size(total_wasted(&full.groups)),
        group_thousands(total_wasted(&full.groups)),
        group_thousands(full.groups.len() as u64)
    );
    ExitCode::SUCCESS
}
