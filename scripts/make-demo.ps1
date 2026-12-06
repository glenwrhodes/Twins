<#
.SYNOPSIS
  Builds %TEMP%\twins-demo: a folder of sample files for trying out Twins.

.DESCRIPTION
  The same files, byte for byte, every run (fixed random seed, fixed timestamps).
  Any existing twins-demo folder is deleted first. The folder contains:
    - a few hundred unique files of mixed sizes, plus three large "videos"/an ISO
    - exact copies spread across other subfolders (backup\, downloads\, ...)
    - files that share a size but differ in content (tiles, forms)
    - one pair identical in the first and last 4 KiB that differs in the middle

  -Big adds about 1 GB more, so timings mean something:
    - eight 64 MiB "footage" clips of exactly the same size but different
      content (the partial hash rules them out after reading 8 KiB of each)
    - a 150 MiB archive and a 96 MiB game build, each with a copy in backup\
  The normal files are identical with or without -Big.

  Usage:  pwsh scripts/make-demo.ps1 [-Big]   (or powershell -File scripts\make-demo.ps1 [-Big])
#>
param([switch]$Big)
$ErrorActionPreference = 'Stop'

$root = Join-Path ([IO.Path]::GetTempPath()) 'twins-demo'
$script:rng = [Random]::new(20261206)
$stamp = [datetime]::new(2026, 1, 15, 9, 30, 0)

if (Test-Path -LiteralPath $root) {
    Remove-Item -LiteralPath $root -Recurse -Force
}
New-Item -ItemType Directory -Path $root | Out-Null

function New-Bytes([int]$n) {
    $b = [byte[]]::new($n)
    $script:rng.NextBytes($b)
    return , $b
}

function Write-DemoFile([string]$rel, [byte[]]$bytes) {
    $path = Join-Path $root $rel
    $dir = Split-Path -Parent $path
    if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    [IO.File]::WriteAllBytes($path, $bytes)
    [IO.File]::SetLastWriteTime($path, $stamp)
    return $rel
}

function Copy-DemoFile([string]$fromRel, [string]$toRel) {
    $to = Join-Path $root $toRel
    $dir = Split-Path -Parent $to
    if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    [IO.File]::Copy((Join-Path $root $fromRel), $to)
    [IO.File]::SetLastWriteTime($to, $stamp)
}

function Get-Size([int]$min, [int]$max) { return $script:rng.Next($min, $max + 1) }

# --- Unique files of mixed sizes -------------------------------------------
$photos = @()
for ($i = 1; $i -le 60; $i++) {
    $year = 2023 + ($i % 2)
    $photos += Write-DemoFile ("photos\$year\IMG_{0:D4}.jpg" -f (1000 + $i)) (New-Bytes (Get-Size 40000 300000))
}

$songs = @()
for ($i = 1; $i -le 20; $i++) {
    $songs += Write-DemoFile ("music\track-{0:D2}.mp3" -f $i) (New-Bytes (Get-Size 200000 900000))
}

$docs = @()
$docTypes = @('txt', 'pdf', 'docx', 'md')
for ($i = 1; $i -le 80; $i++) {
    $ext = $docTypes[$i % $docTypes.Count]
    $docs += Write-DemoFile ("docs\note-{0:D3}.$ext" -f $i) (New-Bytes (Get-Size 1000 60000))
}

$sources = @()
for ($i = 1; $i -le 100; $i++) {
    $sources += Write-DemoFile ("projects\game\src\module_{0:D3}.rs" -f $i) (New-Bytes (Get-Size 200 8000))
}

for ($i = 1; $i -le 20; $i++) {
    Write-DemoFile ("downloads\file-{0:D2}.zip" -f $i) (New-Bytes (Get-Size 10000 2000000)) | Out-Null
}

# A few large ones
$holiday = Write-DemoFile 'videos\holiday-2024.mp4' (New-Bytes (40 * 1024 * 1024))
Write-DemoFile 'videos\drone-flight.mp4' (New-Bytes (24 * 1024 * 1024)) | Out-Null
$iso = Write-DemoFile 'downloads\linux-installer.iso' (New-Bytes (16 * 1024 * 1024))

# --- Same size, different content ------------------------------------------
for ($i = 0; $i -lt 12; $i++) {
    Write-DemoFile ("projects\game\assets\tile_{0:D3}.png" -f $i) (New-Bytes 16384) | Out-Null
}
Write-DemoFile 'docs\forms\form-a.pdf' (New-Bytes 50000) | Out-Null
Write-DemoFile 'docs\forms\form-b.pdf' (New-Bytes 50000) | Out-Null
Write-DemoFile 'docs\forms\form-c.pdf' (New-Bytes 50000) | Out-Null

# --- Same first and last 4 KiB, different middle ---------------------------
$contract = New-Bytes (2 * 1024 * 1024)
Write-DemoFile 'docs\contracts\contract-final.pdf' $contract | Out-Null
$signed = [byte[]]$contract.Clone()
$middle = [int]($signed.Length / 2)
for ($i = 0; $i -lt 1024; $i++) { $signed[$middle + $i] = [byte](255 - $signed[$middle + $i]) }
Write-DemoFile 'backup\docs\contract-final-signed.pdf' $signed | Out-Null

# --- Exact copies in other subfolders --------------------------------------
foreach ($p in $photos[0..11]) { Copy-DemoFile $p ("backup\" + $p) }
Copy-DemoFile $photos[6] 'downloads\IMG_1007 (1).jpg'          # a third copy
Copy-DemoFile $holiday 'backup\videos\holiday-2024.mp4'
Copy-DemoFile $iso 'downloads\linux-installer (1).iso'
foreach ($d in $docs[0..4]) { Copy-DemoFile $d ($d -replace '^docs\\', 'docs\old\') }
foreach ($s in $songs[0..3]) { Copy-DemoFile $s ($s -replace '^music\\', 'music\favourites\') }
foreach ($s in $sources[0..9]) { Copy-DemoFile $s ($s -replace '^projects\\game\\', 'projects\game-backup\') }

# --- Optional: about 1 GB more (generated last, so the files above don't change) ---
if ($Big) {
    for ($i = 1; $i -le 8; $i++) {
        Write-DemoFile ("footage\clip_A{0:D3}.mov" -f $i) (New-Bytes (64 * 1024 * 1024)) | Out-Null
    }
    $archive = Write-DemoFile 'archives\photos-2019-2022.zip' (New-Bytes (150 * 1024 * 1024))
    $build = Write-DemoFile 'archives\game-build-1.4.zip' (New-Bytes (96 * 1024 * 1024))
    Copy-DemoFile $archive ('backup\' + $archive)
    Copy-DemoFile $build ('backup\' + $build)
}

# --- Summary ----------------------------------------------------------------
$files = Get-ChildItem -LiteralPath $root -Recurse -File
$total = ($files | Measure-Object -Property Length -Sum).Sum
"Built {0}: {1} files, {2:N1} MiB" -f $root, $files.Count, ($total / 1MB)
