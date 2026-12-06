use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;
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
    println!(
        "{} files, {} in {}",
        group_thousands(result.files.len() as u64),
        human_size(result.total_size()),
        cli.dir.display()
    );
    if result.errors > 0 {
        eprintln!("twins: {} entries could not be read", result.errors);
    }
    ExitCode::SUCCESS
}
