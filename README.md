# Twins

Twins finds duplicate files and tells you how much space they waste. It
hashes smartly, so it reads as little of your disk as it can, and it can turn
the extra copies into hard links to get the space back.

**[Download for Windows (twins-windows-x64.zip)](https://github.com/glenwrhodes/Twins/releases/latest/download/twins-windows-x64.zip)**:
unzip it and run `twins.exe` from a terminal. Nothing to install; it runs on
any Windows 10 or 11 PC.

```
> twins D:\Media --top 3
Scanned 346 files (1.2 GiB) in D:\Media

╭───┬───────────┬────────┬───────────┬───────┬──────────────────────────────────────╮
│ # │      Size │ Copies │    Wasted │ Share │ Files                                │
├───┼───────────┼────────┼───────────┼───────┼──────────────────────────────────────┤
│ 1 │ 150.0 MiB │      2 │ 150.0 MiB │ 49.0% │ archives\photos-2019-2022.zip        │
│   │           │        │           │       │ backup\archives\photos-2019-2022.zip │
├───┼───────────┼────────┼───────────┼───────┼──────────────────────────────────────┤
│ 2 │  96.0 MiB │      2 │  96.0 MiB │ 31.4% │ archives\game-build-1.4.zip          │
│   │           │        │           │       │ backup\archives\game-build-1.4.zip   │
├───┼───────────┼────────┼───────────┼───────┼──────────────────────────────────────┤
│ 3 │  40.0 MiB │      2 │  40.0 MiB │ 13.1% │ backup\videos\holiday-2024.mp4       │
│   │           │        │           │       │ videos\holiday-2024.mp4              │
╰───┴───────────┴────────┴───────────┴───────┴──────────────────────────────────────╯
… and 32 more groups, wasting 20.1 MiB

Wasted space: 306.1 MiB in 35 duplicate groups (36 extra copies)

╭───────────────────┬───────┬────────┬──────────────┬─────────╮
│ Stage             │ Files │ Groups │ Content read │    Time │
├───────────────────┼───────┼────────┼──────────────┼─────────┤
│ Scan              │   346 │      - │          0 B │ 1.42 ms │
│ Same size         │    96 │     39 │          0 B │ 1.25 ms │
│ Same partial hash │    73 │     36 │    688.6 KiB │   22 ms │
│ Same full hash    │    71 │     35 │    616.0 MiB │   86 ms │
╰───────────────────┴───────┴────────┴──────────────┴─────────╯
Hashed on 20 threads · partial hash saved 512.3 MiB of reading (full hash read 616.0 MiB instead of 1.1 GiB)
```

In a terminal the table is in colour: the groups that waste the most stand out
in red.

## How it finds duplicates: the funnel

Each stage only looks at files the stage before couldn't rule out, and the
table at the end shows how many files survived each one and what it cost.

1. **Same size.** Files of different sizes can't be copies. This needs no
   reading at all. Names that are already hard links to the same file are
   merged here, so they are never counted as waste.
2. **Same partial hash.** A BLAKE3 hash of just the first and last 4 KiB of
   each file. Most same-size strangers differ there, so they drop out after
   reading 8 KiB instead of the whole file.
3. **Same full hash.** A BLAKE3 hash of the whole file, only for what's left.
   Files of 8 KiB or less were already read whole in step 2 and are not read
   again.

Hashing runs on all cores. What is left after the last stage are true
duplicates, sorted by how much space they waste.

## Options

| Option | What it does |
| --- | --- |
| `twins <DIR>` | Scan a folder and its subfolders. Symlinks aren't followed; empty files are ignored. |
| `--top N` | Show only the N groups that waste the most; the rest are summed up in one line. |
| `--min-size SIZE` | Ignore files smaller than SIZE, e.g. `4096`, `64K`, `1.5M`, `2G` (K = 1024 bytes). |
| `--json` | Write the report as JSON to stdout and nothing else, for other tools. Sizes are in bytes. |
| `--color auto\|always\|never` | Colour in a terminal (`auto`, the default; respects `NO_COLOR`), always (e.g. to capture to a file), or never. |
| `-j, --threads N` | Hashing threads. Default: all logical cores. Try `1` on a spinning hard drive. |
| `--link` | Hard-link mode **preview**: for each group, which file is kept and which copies would become hard links to it. Changes nothing. |
| `--link --yes` | Do it: replace the copies with hard links and free the space. |

Exit codes: 0 on success, 1 if `--link --yes` couldn't replace some copies,
2 for a bad folder or option.

## Hard-link mode

`twins <DIR> --link` shows the plan. `twins <DIR> --link --yes` carries it out:
for each group it keeps one file (the shortest path) and replaces every other
copy with a hard link to it, so the data is stored once. Each copy is replaced
safely: Twins checks it still has the size and modified time it saw when
scanning and is on the same drive, makes the new link beside it under a
temporary name, then renames that over the copy. If anything fails, the copy is
left exactly as it was and listed in the report.

> **Warning: hard-linked files share their contents.** After linking, the
> names in a group are one file. Editing it under any name changes it under
> every name; there is no separate backup copy any more. Only link copies you
> mean to keep identical (archives, photos, installers), not files you edit.
> The names also share timestamps and permissions, taken from the kept file.

Hard links only work within one drive, on file systems that support them
(NTFS on Windows; ext4, XFS, Btrfs and most other Linux file systems). Twins refuses to link
across drives.

## Building from source

With [Rust](https://rustup.rs) installed:

```
cargo build --release
cargo test
```

The exe is `target/release/twins.exe` (`twins` on Linux; CI builds and tests on
both).
`scripts/make-demo.ps1 [-Big]` builds a sample folder in `%TEMP%\twins-demo`
to try it on, the same files every time. `scripts/package-windows.ps1` and
`scripts/smoke-test.ps1` pack the Windows zip and check it, as CI does on every
push to `main`.

---

Copyright © 2026 Tiny Moosh Games Inc.
