use clap::{Parser, ValueEnum};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use twins::json::render_json;
use twins::pipeline::{Options, find_duplicates_with};
use twins::link::{apply_links, plan_links};
use twins::report::{LinkView, View, parse_size, plural, render_report};

/// Find duplicate files and report the space they waste.
#[derive(Parser)]
#[command(name = "twins", version, after_help = "Copyright © 2026 Tiny Moosh Games Inc.")]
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

    /// Ignore files smaller than this, e.g. 4096, 64K, 1.5M, 2G (binary units)
    #[arg(long, value_name = "SIZE", value_parser = parse_size)]
    min_size: Option<u64>,

    /// Show only the N groups that waste the most space
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    top: Option<u32>,

    /// Write the report as JSON to stdout, and nothing else
    #[arg(long)]
    json: bool,

    /// Hard-link mode: for each group, keep one file and make the other
    /// copies hard links to it. On its own this is a preview and changes
    /// nothing on disk; add --yes to do it.
    #[arg(long)]
    link: bool,

    /// With --link: actually replace the copies with hard links.
    #[arg(long, requires = "link")]
    yes: bool,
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
    let options = Options { min_size: cli.min_size.unwrap_or(0) };
    let out = pool.install(|| find_duplicates_with(&cli.dir, options));

    if out.scan_errors > 0 {
        eprintln!("twins: skipped {} that could not be read", plural(out.scan_errors, "folder entry", "folder entries"));
    }
    if out.unreadable > 0 {
        eprintln!("twins: skipped {} that could not be read", plural(out.unreadable, "file", "files"));
    }

    // With --link --yes, carry out the plan before reporting on it.
    let applied = (cli.link && cli.yes).then(|| apply_links(&plan_links(&out.duplicates)));
    let link = match (&applied, cli.link) {
        (Some(report), _) => LinkView::Applied(report),
        (None, true) => LinkView::Preview,
        (None, false) => LinkView::Off,
    };
    let view = View { top: cli.top.map(|n| n as usize), link };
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
    match &applied {
        Some(report) if report.failures().next().is_some() => ExitCode::FAILURE,
        _ => ExitCode::SUCCESS,
    }
}
