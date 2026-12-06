use clap::Parser;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use twins::pipeline::{Group, StageStats, find_duplicates, total_wasted};
use twins::report::{group_thousands, human_duration, human_size};

/// Find duplicate files and report the space they waste.
#[derive(Parser)]
#[command(name = "twins", version)]
struct Cli {
    /// Folder to scan
    dir: PathBuf,

    /// Hashing threads [default: all logical cores]
    #[arg(short = 'j', long, value_parser = clap::value_parser!(u16).range(1..))]
    threads: Option<u16>,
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

fn print_funnel(stages: &[StageStats]) {
    println!(
        "{:<18}{:>8}{:>8}{:>16}{:>12}",
        "Stage", "Files", "Groups", "Content read", "Time"
    );
    for s in stages {
        let groups = s.groups.map_or("-".to_string(), |g| group_thousands(g as u64));
        println!(
            "{:<18}{:>8}{:>8}{:>16}{:>12}",
            s.name,
            group_thousands(s.files as u64),
            groups,
            human_size(s.bytes_read),
            human_duration(s.elapsed)
        );
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if !cli.dir.is_dir() {
        eprintln!("twins: not a folder: {}", cli.dir.display());
        return ExitCode::from(2);
    }

    let mut pool = rayon::ThreadPoolBuilder::new();
    if let Some(n) = cli.threads {
        pool = pool.num_threads(n as usize);
    }
    let pool = match pool.build() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("twins: could not start hashing threads: {e}");
            return ExitCode::FAILURE;
        }
    };
    let out = pool.install(|| find_duplicates(&cli.dir));
    let scanned = out.stages[0].files;
    println!(
        "{} files, {} in {}",
        group_thousands(scanned as u64),
        human_size(out.scanned_bytes),
        cli.dir.display()
    );
    if out.scan_errors > 0 {
        eprintln!("twins: {} entries could not be read", out.scan_errors);
    }
    if out.unreadable > 0 {
        eprintln!("twins: {} files could not be read and were skipped", out.unreadable);
    }

    print_groups(&out.duplicates, &cli.dir);

    println!();
    println!("Hashed on {} thread{}", out.threads, if out.threads == 1 { "" } else { "s" });
    print_funnel(&out.stages);
    let full_read = out.stages[3].bytes_read;
    println!();
    println!(
        "Without the partial hash, the full hash would have read {}; it read {}.",
        human_size(out.full_read_without_partial),
        human_size(full_read)
    );
    println!(
        "Wasted space: {} ({} bytes) in {} duplicate groups",
        human_size(total_wasted(&out.duplicates)),
        group_thousands(total_wasted(&out.duplicates)),
        group_thousands(out.duplicates.len() as u64)
    );
    ExitCode::SUCCESS
}
