use clap::{Parser, ValueEnum};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use twins::json::render_json;
use twins::pipeline::find_duplicates;
use twins::report::{View, plural, render_report};

/// Find duplicate files and report the space they waste.
#[derive(Parser)]
#[command(name = "twins", version)]
struct Cli {
    /// Folder to scan
    dir: PathBuf,

    /// Hashing threads [default: all logical cores]
    #[arg(short = 'j', long, value_parser = clap::value_parser!(u16).range(1..))]
    threads: Option<u16>,

    /// When to use colour. `auto` colours a terminal but not a pipe or file,
    /// and respects NO_COLOR; `always` keeps colour codes even in a file.
    #[arg(long, value_enum, default_value_t = ColorWhen::Auto)]
    color: ColorWhen,

    /// Show only the N groups that waste the most space
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    top: Option<u32>,

    /// Write the report as JSON to stdout, and nothing else
    #[arg(long)]
    json: bool,

    /// Preview hard-link mode: for each group, which file would be kept and
    /// which copies would become hard links to it. Changes nothing on disk.
    #[arg(long)]
    link: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum ColorWhen {
    Auto,
    Always,
    Never,
}

impl From<ColorWhen> for anstream::ColorChoice {
    fn from(c: ColorWhen) -> Self {
        match c {
            ColorWhen::Auto => anstream::ColorChoice::Auto,
            ColorWhen::Always => anstream::ColorChoice::AlwaysAnsi,
            ColorWhen::Never => anstream::ColorChoice::Never,
        }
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

    if out.scan_errors > 0 {
        eprintln!("twins: skipped {} that could not be read", plural(out.scan_errors, "folder entry", "folder entries"));
    }
    if out.unreadable > 0 {
        eprintln!("twins: skipped {} that could not be read", plural(out.unreadable, "file", "files"));
    }

    let view = View { top: cli.top.map(|n| n as usize), link_preview: cli.link };
    // A closed pipe (e.g. `twins dir | head`) is not an error worth reporting.
    if cli.json {
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(render_json(&out, &cli.dir, view).as_bytes());
        let _ = stdout.flush();
    } else {
        let mut stdout = anstream::AutoStream::new(std::io::stdout().lock(), cli.color.into());
        let _ = stdout.write_all(render_report(&out, &cli.dir, view).as_bytes());
        let _ = stdout.flush();
    }
    ExitCode::SUCCESS
}
