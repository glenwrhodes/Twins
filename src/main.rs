use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;
use twins::pipeline::{file_count, group_by_size};
use twins::report::{group_thousands, human_size};
use twins::scan::scan;

/// Find duplicate files and report the space they waste.
#[derive(Parser)]
#[command(name = "twins", version)]
struct Cli {
    /// Folder to scan
    dir: PathBuf,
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

    let groups = group_by_size(result.files);
    for g in &groups {
        println!();
        println!(
            "{} ({} bytes), {} files",
            human_size(g.size),
            group_thousands(g.size),
            g.files.len()
        );
        for f in &g.files {
            let shown = f.path.strip_prefix(&cli.dir).unwrap_or(&f.path);
            println!("    {}", shown.display());
        }
    }

    println!();
    println!(
        "After size check: {} of {} files still in the running ({} size groups)",
        group_thousands(file_count(&groups) as u64),
        group_thousands(scanned as u64),
        group_thousands(groups.len() as u64)
    );
    ExitCode::SUCCESS
}
