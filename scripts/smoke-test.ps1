<#
.SYNOPSIS
  Checks a packed Twins zip the way a user would meet it: unzipped into a new
  empty folder and run from there, against its own throwaway test files.

.DESCRIPTION
  1. The zip holds exactly twins.exe and README.md.
  2. twins.exe needs no DLLs beyond Windows itself (no VCRUNTIME140.dll etc.),
     checked with dumpbin when Visual Studio is installed.
  3. --version, the report, --json, --min-size, the hard-link preview and
     --link --yes all work, and every test file keeps its content.
  Everything happens under a new folder in %TEMP%, which is removed at the end.

  Usage:  pwsh scripts/smoke-test.ps1 -Zip dist\twins-windows-x64.zip
#>
param([Parameter(Mandatory)][string]$Zip)
$ErrorActionPreference = 'Stop'

function Assert($condition, [string]$message) {
    if (-not $condition) { throw "SMOKE TEST FAILED: $message" }
    Write-Host "  ok  $message"
}

$zipPath = (Resolve-Path -LiteralPath $Zip).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ("twins-smoke-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
$unzipped = Join-Path $root 'unzipped'
$work = Join-Path $root 'work'
New-Item -ItemType Directory -Path $unzipped, $work | Out-Null

try {
    Write-Host "Unzipping into an empty folder: $unzipped"
    Expand-Archive -LiteralPath $zipPath -DestinationPath $unzipped
    $names = @(Get-ChildItem -LiteralPath $unzipped -Recurse | ForEach-Object Name | Sort-Object)
    Assert (($names -join ',') -eq 'README.md,twins.exe') "zip holds exactly twins.exe and README.md (found: $($names -join ', '))"
    $exe = Join-Path $unzipped 'twins.exe'

    # Only Windows' own DLLs. VCRUNTIME*/MSVCP*/api-ms-win-crt-* would mean the
    # Visual C++ runtime must be installed separately.
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $dumpbin = if (Test-Path $vswhere) {
        & $vswhere -latest -products * -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
    }
    if ($dumpbin) {
        $dlls = @(& $dumpbin /nologo /dependents $exe | Select-String '^\s+\S+\.dll\s*$' | ForEach-Object { $_.Line.Trim() })
        $runtime = @($dlls | Where-Object { $_ -match '^(vcruntime|msvcp|api-ms-win-crt-)' })
        Assert ($dlls.Count -gt 0 -and $runtime.Count -eq 0) "needs only Windows DLLs: $($dlls -join ', ')"
    } else {
        Write-Host "  --  dumpbin not found; skipped the DLL check"
    }

    # Run from an empty folder of its own, not from the repo.
    Push-Location $work
    try {
        $version = & $exe --version
        Assert ($LASTEXITCODE -eq 0 -and $version -match '^twins \d+\.\d+\.\d+') "--version prints '$version'"

        # Throwaway test files: two copies, a same-size impostor, a small pair.
        New-Item -ItemType Directory -Path 'data\backup' | Out-Null
        $rng = [Random]::new(7)
        $bytes = [byte[]]::new(300000); $rng.NextBytes($bytes)
        $other = [byte[]]::new(300000); $rng.NextBytes($other)
        [IO.File]::WriteAllBytes("$work\data\photo.jpg", $bytes)
        [IO.File]::WriteAllBytes("$work\data\backup\photo.jpg", $bytes)
        [IO.File]::WriteAllBytes("$work\data\other.jpg", $other)
        [IO.File]::WriteAllBytes("$work\data\a.txt", [byte[]](1..100))
        [IO.File]::WriteAllBytes("$work\data\backup\a.txt", [byte[]](1..100))
        $hashes = Get-ChildItem data -Recurse -File | ForEach-Object { "$($_.FullName)=$((Get-FileHash $_.FullName).Hash)" }

        $report = (& $exe data --color never) -join "`n"
        Assert ($LASTEXITCODE -eq 0 -and $report -match 'Wasted space: 293\.1 KiB in 2 duplicate groups') "report finds both duplicate pairs"

        $json = (& $exe data --json) | ConvertFrom-Json
        Assert ($json.totals.duplicate_groups -eq 2 -and $json.totals.wasted_bytes -eq 300100) "--json reads back: 2 groups, 300,100 bytes"

        $small = (& $exe data --json --min-size 1K) | ConvertFrom-Json
        Assert ($small.totals.duplicate_groups -eq 1 -and $small.ignored_small_files -eq 2) "--min-size 1K ignores the small pair"

        $preview = (& $exe data --link --color never) -join "`n"
        $links = (fsutil hardlink list "$work\data\photo.jpg" | Measure-Object).Count
        Assert ($LASTEXITCODE -eq 0 -and $preview -match 'Nothing on disk has been changed' -and $links -eq 1) "--link previews and changes nothing"

        & $exe data --link --yes --color never | Out-Null
        Assert ($LASTEXITCODE -eq 0) "--link --yes succeeds"
        $links = (fsutil hardlink list "$work\data\photo.jpg" | Measure-Object).Count
        Assert ($links -eq 2) "the copy is now a hard link to the kept photo"

        $again = (& $exe data --color never) -join "`n"
        Assert ($again -match 'No duplicates found' -and $again -match 'Already hard-linked: 2 names') "a second run finds nothing left to free"

        $after = Get-ChildItem data -Recurse -File | ForEach-Object { "$($_.FullName)=$((Get-FileHash $_.FullName).Hash)" }
        Assert (($hashes -join "`n") -eq ($after -join "`n")) "every test file still has its content"
    } finally {
        Pop-Location
    }
    Write-Host "Smoke test passed."
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
